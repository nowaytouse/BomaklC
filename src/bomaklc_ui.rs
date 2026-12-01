//! GPUI review workspace. Browser data is imported into a disposable copy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::health::review::{Decision, ReviewDocument};
use crate::native_preferences::{
    DnsStrategy, LanguageChoice, NativePreferences, NetworkRoute, PreferencesStore, ProxyHost,
    ScanScheduling, ThemeChoice,
};
use crate::native_scan::{self, ScanHandle};
use crate::native_sources::{self, BrowserImport};
mod browser_marks;
mod copy;

struct Assets;
impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(browser_marks::asset_bytes(path).map(std::borrow::Cow::Borrowed))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(Vec::new())
    }
}
use gpui::{
    div, img, prelude::*, px, rgb, uniform_list, AnimationExt, App, Bounds, Context, Image,
    ImageFormat, Window, WindowBounds, WindowOptions,
};

struct Workspace {
    doc: Option<ReviewDocument>,
    directory: Option<tempfile::TempDir>,
    decisions: BTreeMap<usize, Decision>,
    last_exported: BTreeMap<usize, Decision>,
    selected: BTreeSet<usize>,
    undo: Vec<BTreeMap<usize, Decision>>,
    prefs: NativePreferences,
    message: String,
    busy: bool,
    prompting: bool,
    scan: Option<ScanHandle>,
    source_details: Vec<native_sources::SourceRow>,
    logo: Arc<Image>,
    focus: gpui::FocusHandle,
    cursor: usize,
    settings: bool,
    preferences_writable: bool,
    scroll: gpui::UniformListScrollHandle,
    controls: BTreeMap<&'static str, gpui::FocusHandle>,
    import_cancellation: Option<crate::sync::cancellation::Cancellation>,
}

impl Workspace {
    fn new(
        input: Option<PathBuf>,
        db: Option<PathBuf>,
        source: Option<PathBuf>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let load = PreferencesStore::local().map(|store| store.load());
        let (prefs, mut message, preferences_writable) = match load {
            Ok(load) => (
                load.preferences,
                load.error
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                load.error.is_none(),
            ),
            Err(error) => (NativePreferences::default(), error.to_string(), false),
        };
        let doc = input.and_then(|path| {
            match ReviewDocument::load(&path, db.as_deref(), source.as_deref()) {
                Ok(doc) => Some(doc),
                Err(error) => {
                    message = format!("{error:#}");
                    None
                }
            }
        });
        let sources = doc
            .as_ref()
            .and_then(|d| d.coverage.as_ref())
            .map(native_sources::rows_from_report)
            .unwrap_or_default();
        let mut workspace = Self {
            doc: None,
            directory: None,
            decisions: BTreeMap::new(),
            last_exported: BTreeMap::new(),
            selected: BTreeSet::new(),
            undo: Vec::new(),
            prefs,
            message,
            busy: false,
            prompting: false,
            scan: None,
            source_details: Vec::new(),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/branding/bookmark-bsync-cat-card-3d.png").to_vec(),
            )),
            focus: cx.focus_handle().tab_stop(true),
            cursor: 0,
            settings: false,
            preferences_writable,
            scroll: gpui::UniformListScrollHandle::new(),
            controls: [
                "import",
                "cancel",
                "open",
                "sample",
                "previous",
                "settings",
                "theme",
                "language",
                "classic",
                "check",
                "refresh",
                "keep",
                "select-dead",
                "remove",
                "undo",
                "export",
                "route",
                "host",
                "dns",
                "fallback",
                "schedule",
                "port-minus",
                "port-plus",
                "timeout-minus",
                "timeout-plus",
            ]
            .into_iter()
            .map(|id| (id, cx.focus_handle().tab_stop(true)))
            .collect(),
            import_cancellation: None,
        };
        if let Some(doc) = doc {
            let error = workspace.message.clone();
            workspace.accept(doc, None, sources);
            if !error.is_empty() {
                workspace.message = format!("{error} · {}", workspace.message);
            }
        }
        workspace
    }

    fn can_replace(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if let Some(scan) = &self.scan {
            match scan.status() {
                Ok(status) if status.exit_code.is_some() => {}
                _ => {
                    self.message =
                        "Check still running; refresh its status before replacing this review."
                            .into();
                    cx.notify();
                    return false;
                }
            }
        }
        true
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.prompting {
            return;
        }
        if !self.busy && self.decisions == self.last_exported {
            window.remove_window();
            return;
        }
        let detail = copy::tr(self.prefs.language, "关闭可能中断正在进行的任务，并丢弃尚未导出的决定。确定关闭？", "Closing may interrupt an active task and discard decisions not yet exported. Close anyway?");
        self.prompting = true;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            copy::tr(self.prefs.language, "关闭窗口？", "Close window?"),
            Some(detail),
            &["Cancel", "Close"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if confirmed {
                    window.remove_window();
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn request_replace(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.prompting || self.busy || !self.can_replace(cx) {
            return;
        }
        if self.decisions == self.last_exported {
            self.replace_action(id, window, cx);
            return;
        }
        self.prompting = true;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            copy::tr(
                self.prefs.language,
                "放弃审阅决定？",
                "Discard review decisions?",
            ),
            Some(copy::tr(
                self.prefs.language,
                "打开其他书签将丢弃尚未导出的决定。",
                "Opening another collection discards decisions not yet exported.",
            )),
            &["Cancel", "Discard"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if confirmed {
                    this.replace_action(id, window, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn replace_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        match id {
            "open" => self.open_html(window, cx),
            "import" => self.import_browsers(window, cx),
            "sample" => self.sample(window, cx),
            "previous" => self.open_previous(cx),
            _ => {}
        }
    }

    fn accept(
        &mut self,
        doc: ReviewDocument,
        directory: Option<tempfile::TempDir>,
        sources: Vec<native_sources::SourceRow>,
    ) {
        let duplicates = duplicate_decisions(&doc);
        self.message = if self.prefs.language.prefers_chinese() {
            format!(
                "已导入 {} 条书签，已标记 {} 条精确重复项。可撤销；未确定的链接默认保留。",
                doc.items.len(),
                duplicates.len()
            )
        } else {
            format!("{} bookmarks loaded · {} exact duplicates marked. Undo is available; uncertain links are kept.", doc.items.len(), duplicates.len())
        };
        self.doc = Some(doc);
        self.directory = directory;
        self.source_details = sources;
        self.decisions = duplicates;
        self.last_exported.clear();
        self.selected.clear();
        self.undo.clear();
        if !self.decisions.is_empty() {
            self.undo.push(BTreeMap::new());
        }
        self.scan = None;
        self.cursor = 0;
    }

    fn open_html(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.prompting = true;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open bookmark HTML".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            this.load_html(path, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.message = format!("File picker failed: {error:#}"),
                    Err(error) => {
                        this.message = format!("File picker closed unexpectedly: {error}")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_html(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        self.busy = true;
        self.message = "Reading bookmarks…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { ReviewDocument::load(&path, None, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(doc) => this.accept(doc, None, Vec::new()),
                    Err(error) => this.message = format!("Import failed: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_browsers(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.busy = true;
        self.message = "Reading browser profiles and reading lists…".into();
        let cancellation = crate::sync::cancellation::Cancellation::default();
        self.import_cancellation = Some(cancellation.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker_cancellation = cancellation.clone();
            let result = cx
                .background_spawn(async move {
                    native_sources::collect_browser_copy_cancellable(&worker_cancellation)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.import_cancellation = None;
                if cancellation.is_cancelled() {
                    this.message = "Browser import cancelled; current review is unchanged.".into();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(BrowserImport {
                        document,
                        directory,
                        sources,
                    }) => {
                        this.accept(document, Some(directory), sources);
                    }
                    Err(error) => this.message = format!("Browser import failed: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sample(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        let result = (|| -> anyhow::Result<_> {
            let dir = tempfile::Builder::new()
                .prefix("bookmark-cleaner-demo-")
                .tempdir()?;
            let path = dir.path().join("sample.html");
            std::fs::write(
                &path,
                include_bytes!("../tests/fixtures/native-grouped-review.html"),
            )?;
            let doc = ReviewDocument::load(&path, None, None)?;
            Ok((doc, dir))
        })();
        match result {
            Ok((doc, dir)) => self.accept(doc, Some(dir), Vec::new()),
            Err(error) => self.message = format!("Sample failed: {error:#}"),
        }
        cx.notify();
    }

    fn check(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        if self.busy {
            return;
        }
        if let Some(scan) = &self.scan {
            match scan.status() {
                Ok(status) if status.exit_code.is_some() => {}
                Ok(_) => {
                    self.message = "A check is already running; refresh its status.".into();
                    cx.notify();
                    return;
                }
                Err(error) => {
                    self.message = format!("Cannot determine current check status: {error:#}");
                    cx.notify();
                    return;
                }
            }
        }
        let Some(doc) = &self.doc else {
            return;
        };
        let input = doc.input_path.clone();
        let hash = doc.input_hash.clone();
        let coverage = doc.coverage.clone();
        let network = self.prefs.network;
        self.busy = true;
        self.message = "Starting check…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    native_scan::begin(&input, &hash, coverage.as_ref(), network)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(handle) => {
                        this.scan = Some(handle);
                        this.message = "Check started. Use Refresh check to see progress.".into();
                    }
                    Err(error) => this.message = format!("Check failed: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_previous(&mut self, cx: &mut Context<'_, Self>) {
        self.prompting = true;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a previous check folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(directory) = paths.into_iter().next() {
                            this.load_previous(directory, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.message = format!("Folder picker failed: {error:#}"),
                    Err(error) => {
                        this.message = format!("Folder picker closed unexpectedly: {error}")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_previous(&mut self, directory: PathBuf, cx: &mut Context<'_, Self>) {
        let handle = ScanHandle { directory };
        let result = (|| -> anyhow::Result<_> {
            let status = handle.status()?;
            let completed = status.exit_code == Some(0) && status.state == "completed";
            if completed {
                handle.verify_complete()?;
            }
            let report = handle.report();
            let doc = ReviewDocument::load(
                &handle.input(),
                completed.then(|| handle.db()).as_deref(),
                report.is_file().then_some(report.as_path()),
            )?;
            Ok(doc)
        })();
        match result {
            Ok(doc) => {
                let sources = doc
                    .coverage
                    .as_ref()
                    .map(native_sources::rows_from_report)
                    .unwrap_or_default();
                self.accept(doc, None, sources);
                self.scan = Some(handle);
                self.message = "Previous check opened. Refresh to see its status.".into();
            }
            Err(error) => self.message = format!("Could not open previous check: {error:#}"),
        }
        cx.notify();
    }

    fn refresh(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(handle) = self.scan.clone() else {
            return;
        };
        match handle.status() {
            Ok(status) if status.state == "completed" && status.exit_code == Some(0) => {
                match handle.verify_complete().and_then(|()| {
                    let original = self
                        .doc
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Original review is no longer open"))?;
                    let mut updated =
                        ReviewDocument::load(&original.input_path, Some(&handle.db()), None)?;
                    anyhow::ensure!(
                        updated.input_hash == original.input_hash
                            && updated.items.len() == original.items.len()
                            && updated
                                .items
                                .iter()
                                .zip(&original.items)
                                .all(|(a, b)| a.id == b.id && a.url == b.url),
                        "Review input changed during checking"
                    );
                    updated.coverage = original.coverage.clone();
                    Ok(updated)
                }) {
                    Ok(doc) => {
                        self.doc = Some(doc);
                        self.message = "Check complete and verified".into();
                    }
                    Err(error) => self.message = format!("Check could not be verified: {error:#}"),
                }
            }
            Ok(status) => {
                self.message = copy::progress(
                    self.prefs.language,
                    &status.state,
                    &status.phase,
                    status.completed.unwrap_or(0),
                    status.total,
                )
            }
            Err(error) => self.message = format!("Check status failed: {error:#}"),
        }
        cx.notify();
    }

    fn toggle_row(
        &mut self,
        index: usize,
        id: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.prompting || self.busy {
            return;
        }
        self.cursor = index;
        window.focus(&self.focus, cx);
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        cx.notify();
    }

    fn decide(&mut self, decision: Decision, cx: &mut Context<'_, Self>) {
        if self.selected.is_empty() {
            return;
        }
        self.undo.push(self.decisions.clone());
        for id in &self.selected {
            self.decisions.insert(*id, decision);
        }
        self.message = format!("Updated {} selected bookmarks", self.selected.len());
        cx.notify();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.doc.is_none() || self.busy || self.prompting {
            return;
        }
        let removed = self
            .decisions
            .values()
            .filter(|d| **d == Decision::Remove)
            .count();
        let prompt = if self.prefs.language.prefers_chinese() {
            format!("从新 HTML 中移除 {removed} 条书签？原文件不变，并会保存一份审阅记录。")
        } else {
            format!("Remove {removed} bookmarks from the new HTML? Your original stays unchanged. An audit file is also saved.")
        };
        self.prompting = true;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            copy::text(self.prefs.language, "Export reviewed copy?"),
            Some(&prompt),
            &["Cancel", "Export"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, window, cx| {
                if confirmed {
                    this.export_picker(window, cx);
                } else {
                    this.prompting = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn export_picker(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let directory = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let picker = cx.prompt_for_new_path(&directory, Some("reviewed-bookmarks.html"));
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(path))) => this.export_to(path, cx),
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.message = format!("Save picker failed: {error:#}"),
                    Err(error) => {
                        this.message = format!("Save picker closed unexpectedly: {error}")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_to(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        let Some(doc) = &self.doc else {
            return;
        };
        self.message = match doc.export_copy(&self.decisions, &path, true) {
            Ok(audit) => {
                self.last_exported.clone_from(&self.decisions);
                if self.prefs.language.prefers_chinese() {
                    format!(
                        "已导出 {} 条书签，移除 {} 条；审阅记录与 HTML 保存在同一目录。",
                        audit.retained_count, audit.removed_count
                    )
                } else {
                    format!(
                        "Exported {} bookmarks; {} removed. The audit is next to the HTML.",
                        audit.retained_count, audit.removed_count
                    )
                }
            }
            Err(error) => format!("Export failed: {error:#}"),
        };
        cx.notify();
    }

    fn theme(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.prefs.theme = match self.prefs.theme {
            ThemeChoice::System => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
            ThemeChoice::Dark => ThemeChoice::System,
        };
        self.save_preferences(cx);
    }

    fn save_preferences(&mut self, cx: &mut Context<'_, Self>) {
        self.message = if !self.preferences_writable {
            "Settings were not saved because the existing settings could not be read.".into()
        } else {
            match PreferencesStore::local().and_then(|s| s.save(&self.prefs)) {
                Ok(()) => "Settings saved; network changes apply to new checks".into(),
                Err(error) => format!("Settings not saved: {error}"),
            }
        };
        cx.notify();
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if event.keystroke.modifiers.platform && matches!(event.keystroke.key.as_str(), "q" | "w") {
            self.request_close(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.prompting || self.busy {
            return;
        }
        if event.keystroke.key == "tab"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
        {
            if event.keystroke.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            cx.stop_propagation();
            return;
        }
        if event.keystroke.modifiers.modified() {
            return;
        }
        let count = self.doc.as_ref().map_or(0, |d| d.items.len());
        match event.keystroke.key.as_str() {
            "up" if count > 0 => self.cursor = self.cursor.saturating_sub(1),
            "down" if count > 0 => self.cursor = (self.cursor + 1).min(count - 1),
            "space" if count > 0 => {
                let Some(id) = self
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.items.get(self.cursor))
                    .map(|item| item.id)
                else {
                    return;
                };
                if !self.selected.remove(&id) {
                    self.selected.insert(id);
                }
            }
            "a" if count > 0 => {
                if let Some(doc) = &self.doc {
                    self.selected = doc.items.iter().map(|i| i.id).collect();
                }
            }
            "k" => self.decide(Decision::Keep, cx),
            "r" => self.decide(Decision::Remove, cx),
            "u" => {
                if let Some(previous) = self.undo.pop() {
                    self.decisions = previous;
                }
            }
            "o" => self.request_replace("open", window, cx),
            "e" => self.export(window, cx),
            _ => return,
        }
        if count > 0 {
            self.scroll
                .scroll_to_item(self.cursor, gpui::ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn action(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.prompting || (self.busy && id != "cancel") {
            return;
        }
        match id {
            "import" => self.request_replace("import", window, cx),
            "cancel" => {
                if let Some(cancellation) = &self.import_cancellation {
                    cancellation.cancel();
                    self.message = "Cancelling import…".into();
                    cx.notify();
                }
            }
            "open" => self.request_replace("open", window, cx),
            "sample" => self.request_replace("sample", window, cx),
            "previous" => self.request_replace("previous", window, cx),
            "settings" => {
                self.settings = !self.settings;
                cx.notify();
            }
            "theme" => self.theme(window, cx),
            "classic" => {
                self.prompting = true;
                let answer = window.prompt(gpui::PromptLevel::Info, "Open classic settings?", Some("A separate classic window will open. Current review decisions are not transferred."), &["Cancel", "Open"], cx);
                cx.spawn_in(window, async move |this, cx| {
                    let confirmed = matches!(answer.await, Ok(1));
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.prompting = false;
                        if confirmed {
                            this.message = match std::env::current_exe().and_then(|path| {
                                std::process::Command::new(path).arg("--classic").spawn()
                            }) {
                                Ok(_) => "Classic window requested; open Settings there.".into(),
                                Err(error) => format!("Could not open classic window: {error}"),
                            };
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            "language" => {
                self.prefs.language = match self.prefs.language {
                    LanguageChoice::System => LanguageChoice::SimplifiedChinese,
                    LanguageChoice::SimplifiedChinese => LanguageChoice::English,
                    LanguageChoice::English => LanguageChoice::System,
                };
                self.save_preferences(cx);
            }
            "check" => self.check(window, cx),
            "refresh" => self.refresh(window, cx),
            "keep" => self.decide(Decision::Keep, cx),
            "select-dead" => {
                let now = chrono::Utc::now();
                if let Some(doc) = &self.doc {
                    self.selected = doc
                        .items
                        .iter()
                        .filter(|item| {
                            health_label(item, now) == "Confirmed dead"
                                && !self.decisions.contains_key(&item.id)
                        })
                        .map(|item| item.id)
                        .collect();
                    self.message = if self.prefs.language.prefers_chinese() {
                        format!(
                            "选中 {} 条有当前失效证据且尚未标记的书签。请复核后选择移除。",
                            self.selected.len()
                        )
                    } else {
                        format!("Selected {} undecided bookmarks with current dead-link evidence. Review before removing.", self.selected.len())
                    };
                    cx.notify();
                }
            }
            "remove" => self.decide(Decision::Remove, cx),
            "undo" => {
                if let Some(previous) = self.undo.pop() {
                    self.decisions = previous;
                    cx.notify();
                }
            }
            "export" => self.export(window, cx),
            "route" => {
                self.prefs.network.route = match self.prefs.network.route {
                    NetworkRoute::Direct => NetworkRoute::LocalHttpProxy,
                    _ => NetworkRoute::Direct,
                };
                self.save_preferences(cx);
            }
            "host" => {
                self.prefs.network.proxy_host = match self.prefs.network.proxy_host {
                    ProxyHost::Localhost => ProxyHost::Ipv4Loopback,
                    _ => ProxyHost::Localhost,
                };
                self.save_preferences(cx);
            }
            "dns" => {
                self.prefs.network.dns_strategy = match self.prefs.network.dns_strategy {
                    DnsStrategy::Automatic => DnsStrategy::CloudflareFirst,
                    DnsStrategy::CloudflareFirst => DnsStrategy::AliDnsFirst,
                    DnsStrategy::AliDnsFirst => DnsStrategy::Automatic,
                };
                self.save_preferences(cx);
            }
            "fallback" => {
                self.prefs.network.dns_fallback_on_error =
                    !self.prefs.network.dns_fallback_on_error;
                self.save_preferences(cx);
            }
            "schedule" => {
                self.prefs.network.scheduling = match self.prefs.network.scheduling {
                    ScanScheduling::Conservative => ScanScheduling::ExtraGentle,
                    ScanScheduling::ExtraGentle => ScanScheduling::Conservative,
                };
                self.save_preferences(cx);
            }
            "port-minus" => {
                self.prefs.network.proxy_port =
                    self.prefs.network.proxy_port.saturating_sub(1).max(1);
                self.save_preferences(cx);
            }
            "port-plus" => {
                self.prefs.network.proxy_port = self.prefs.network.proxy_port.saturating_add(1);
                self.save_preferences(cx);
            }
            "timeout-minus" => {
                self.prefs.network.timeout_secs =
                    self.prefs.network.timeout_secs.saturating_sub(1).max(5);
                self.save_preferences(cx);
            }
            "timeout-plus" => {
                self.prefs.network.timeout_secs = (self.prefs.network.timeout_secs + 1).min(60);
                self.save_preferences(cx);
            }
            _ => {}
        }
    }
}

fn duplicate_decisions(doc: &ReviewDocument) -> BTreeMap<usize, Decision> {
    let mut seen = BTreeSet::new();
    doc.items
        .iter()
        .filter_map(|item| (!seen.insert(item.url.as_str())).then_some((item.id, Decision::Remove)))
        .collect()
}

fn health_label(
    item: &crate::health::review::ReviewItem,
    now: chrono::DateTime<chrono::Utc>,
) -> &'static str {
    let current = item
        .last_checked_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| {
            crate::health::state_machine::StateMachine::is_current_evidence(
                at.with_timezone(&chrono::Utc),
                now,
            )
        });
    match item.verdict.as_str() {
        "live" if current => "Live",
        "recovered" if current => "Recovered",
        "confirmed_dead" if current => "Confirmed dead",
        "live" | "recovered" | "confirmed_dead" => "Outdated · recheck",
        "probable_dead" => "Probably dead · review",
        "needs_review" => "Needs review",
        "protected" => "Protected",
        "temporary_failure" => "Temporary failure",
        "untested" => "Untested",
        _ => "Recheck",
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let dark = match self.prefs.theme {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            ThemeChoice::System => matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            ),
        };
        let (bg, panel, ink, muted, border) = if dark {
            (0x141720, 0x202631, 0xf0f3fb, 0xaab4c7, 0x394353)
        } else {
            (0xf4f7fc, 0xffffff, 0x17243a, 0x65748b, 0xdce4ef)
        };
        let busy_indicator = self.busy.then(|| {
            let dot = div().size(px(8.)).rounded_full().bg(rgb(0x3985dd));
            if cx.reduce_motion() {
                dot.into_any_element()
            } else {
                dot.with_animation(
                    "loading-pulse",
                    gpui::Animation::new(std::time::Duration::from_millis(1200))
                        .repeat()
                        .with_easing(gpui::pulsating_between(0.35, 1.0)),
                    |dot, opacity| dot.opacity(opacity),
                )
                .into_any_element()
            }
        });
        let button = |id: &'static str, label: &'static str| {
            let label = copy::text(self.prefs.language, label);
            let weak = cx.entity().downgrade();
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .track_focus(&self.controls[id])
                .focus_visible(|s| s.border_2().border_color(rgb(0x3985dd)))
                .on_click(cx.listener(move |this, _, window, cx| this.action(id, window, cx)))
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !event.keystroke.modifiers.modified()
                        {
                            this.action(id, window, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.action(id, window, cx));
                })
                .px_3()
                .py_2()
                .rounded_md()
                .bg(rgb(panel))
                .border_1()
                .border_color(rgb(border))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x8baad0)))
                .child(label)
        };
        let count = self.doc.as_ref().map_or(0, |d| d.items.len());
        let rows = uniform_list(
            "bookmark-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let item = this.doc.as_ref()?.items.get(index)?;
                        let id = item.id;
                        let selected = this.selected.contains(&id);
                        let state = match this.decisions.get(&id) {
                            Some(Decision::Keep) => "Keep",
                            Some(Decision::Remove) => "Remove",
                            None => "Unreviewed",
                        };
                        let title = if item.title.trim().is_empty() {
                            item.url.clone()
                        } else {
                            item.title.clone()
                        };
                        let url = item.url.clone();
                        let health = health_label(item, chrono::Utc::now());
                        let signal = match health {
                            "Live" | "Recovered" => 0x238554,
                            "Confirmed dead" => 0xcd4943,
                            "Untested" => muted,
                            _ => 0xb2761c,
                        };
                        let state = copy::text(this.prefs.language, state);
                        let verdict = copy::text(this.prefs.language, health);
                        let observed = match item.last_checked_at.as_deref() {
                            None => copy::tr(this.prefs.language, "无检测记录", "Not checked")
                                .to_owned(),
                            Some(at) => chrono::DateTime::parse_from_rfc3339(at)
                                .map(|at| {
                                    at.with_timezone(&chrono::Local)
                                        .format("%Y-%m-%d %H:%M")
                                        .to_string()
                                })
                                .unwrap_or_else(|_| {
                                    copy::tr(
                                        this.prefs.language,
                                        "时间无效 · 需复核",
                                        "Invalid time · recheck",
                                    )
                                    .to_owned()
                                }),
                        };
                        let attribution =
                            if item.evidence.iter().any(|e| e.backend == "green_memory") {
                                copy::tr(this.prefs.language, " · 沿用", " · remembered")
                            } else {
                                ""
                            };
                        let weak = cx.entity().downgrade();
                        Some(
                            div()
                                .id(("row", id))
                                .role(gpui::Role::ListItem)
                                .on_a11y_action(
                                    gpui::AccessibleAction::Click,
                                    move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.toggle_row(index, id, window, cx)
                                        });
                                    },
                                )
                                .aria_label(format!(
                                    "{title}, {verdict}, {state}, {observed}{attribution}, {}",
                                    copy::text(
                                        this.prefs.language,
                                        if selected { "selected" } else { "not selected" }
                                    )
                                ))
                                .w_full()
                                .h(px(60.))
                                .px_4()
                                .flex()
                                .items_center()
                                .gap_3()
                                .border_b_1()
                                .border_color(rgb(if index == this.cursor {
                                    0x3985dd
                                } else {
                                    border
                                }))
                                .bg(rgb(if selected {
                                    if dark {
                                        0x334760
                                    } else {
                                        0xe0edff
                                    }
                                } else {
                                    panel
                                }))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_row(index, id, window, cx);
                                }))
                                .child(if selected { "☑" } else { "☐" })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(title))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(rgb(muted))
                                                .truncate()
                                                .child(url),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(muted))
                                        .flex()
                                        .gap_2()
                                        .items_center()
                                        .w(px(236.))
                                        .flex_shrink_0()
                                        .child(
                                            div()
                                                .size(px(9.))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(rgb(signal)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_color(rgb(ink))
                                                        .truncate()
                                                        .child(format!("{verdict} · {state}")),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .child(format!("{observed}{attribution}")),
                                                ),
                                        ),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        div().size_full().track_focus(&self.focus).focus_visible(|s| s.border_2().border_color(rgb(0x3985dd))).on_key_down(cx.listener(Self::key_down)).flex().bg(rgb(bg)).text_color(rgb(ink)).child(
            div().id("source-rail").w(px(232.)).flex_shrink_0().h_full().overflow_y_scroll().p_4().flex().flex_col().gap_3().bg(rgb(panel)).border_r_1().border_color(rgb(border))
                .child(img(self.logo.clone()).w(px(180.)).h(px(150.)).object_fit(gpui::ObjectFit::Contain))
                .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("BomaklC"))
                .child(div().text_sm().text_color(rgb(muted)).child(copy::text(self.prefs.language, "Review a copy, keep the original")))
                .child(button("import", "◉  Import browsers"))
                .when(self.import_cancellation.is_some(), |view| view.child(button("cancel", "Cancel import")))
                .child(button("open", "▤  Open HTML export"))
                .child(button("sample", "◇  Try sample"))
                .child(button("previous", "◷  Open previous check"))
                .child(div().flex_1())
                .child(button("settings", "⚙  Network settings"))
                .child(button("theme", "◐  Toggle appearance"))
                .child(button("language", "Language: cycle"))
                .child(button("classic", "Open classic settings…"))
        ).child(div().flex_1().min_w_0().h_full().p_5().flex().flex_col().gap_3()
            .child(div().text_2xl().font_weight(gpui::FontWeight::BOLD).child(copy::text(self.prefs.language, "Bookmark health")))
            .child(div().text_sm().text_color(rgb(muted)).child(if self.prefs.language.prefers_chinese() { format!("{count} 条书签 · 选中 {} · 已标记 {}", self.selected.len(), self.decisions.len()) } else { format!("{count} bookmarks · {} selected · {} decisions", self.selected.len(), self.decisions.len()) }))
            .when(self.doc.is_some(), |view| view.child(div().flex().flex_wrap().gap_2().child(button("check", "Check health")).when(self.scan.is_some(), |bar| bar.child(button("refresh", "Refresh check"))).child(button("select-dead", "Select confirmed dead")).when(!self.selected.is_empty(), |bar| bar.child(button("keep", "Keep selected")).child(button("remove", "Remove selected"))).when(!self.undo.is_empty(), |bar| bar.child(button("undo", "Undo"))).child(button("export", "Export copy…"))))
            .child(div().flex().gap_2().items_center().when_some(busy_indicator, |row, indicator| row.child(indicator)).child(div().text_sm().text_color(rgb(muted)).child(copy::text(self.prefs.language, if self.message.is_empty() { "Import bookmarks or try the sample to begin." } else { &self.message }).to_owned())))
            .when(count > 0, |view| view.child(div().text_sm().text_color(rgb(muted)).child(copy::text(self.prefs.language, "Keyboard: ↑/↓ move · Space select · A select all · K keep · R remove · U undo · O open · E export"))))
            .when(self.settings, |view| view.child(div().p_3().bg(rgb(panel)).flex().flex_wrap().gap_2()
                .child(button("route", "Route: toggle direct/proxy"))
                .child(button("host", "Proxy host: toggle"))
                .child(button("dns", "DNS: cycle provider"))
                .child(button("fallback", "DNS fallback: toggle"))
                .child(button("schedule", "Scheduling: toggle"))
                .child(button("port-minus", "Proxy port −"))
                .child(button("port-plus", "Proxy port +"))
                .child(button("timeout-minus", "Timeout −"))
                .child(button("timeout-plus", "Timeout +"))
                .child(div().w_full().text_sm().child(copy::network_summary(self.prefs.language, self.prefs.network)))
                .child(div().text_sm().child(copy::text(self.prefs.language, "Changes apply to new checks.")))))
            .when(self.doc.is_none() && !self.settings, |view| view.child(div().flex_1().flex().flex_col().justify_center().gap_3().p_5().rounded_lg().bg(rgb(panel))
                .child(div().text_sm().text_color(rgb(muted)).child(copy::tr(self.prefs.language, "入门指南", "GETTING STARTED")))
                .child(div().text_2xl().font_weight(gpui::FontWeight::BOLD).child(copy::tr(self.prefs.language, "把散落的书签整理成一份 HTML。", "Turn scattered bookmarks into one HTML file.")))
                .child(copy::tr(self.prefs.language, "从左侧导入浏览器或 HTML，也可以先试用示例。", "Import browsers or an HTML file on the left, or try the sample first."))
                .child(div().text_sm().text_color(rgb(muted)).child(copy::tr(self.prefs.language, "01  导入来源      02  复核健康状态      03  导出新副本", "01  Collect sources      02  Review link health      03  Export a new copy")))))
            .when(self.doc.is_some(), |view| view.child(rows))
            .when_some(self.doc.as_ref().and_then(|doc| doc.items.get(self.cursor)).filter(|_| !self.selected.is_empty()), |view, item| view.child(div().id("detail-strip").overflow_x_scroll().whitespace_nowrap().text_sm().text_color(rgb(muted)).child(format!("{}  ·  {}  ·  {}", item.path.join(" / "), item.title, item.url))))
            .when(!self.source_details.is_empty(), |view| view.child(div().id("sources").max_h(px(120.)).overflow_y_scroll().text_sm().text_color(rgb(muted)).children(self.source_details.iter().enumerate().map(|(idx, source)| {
                let zh = self.prefs.language.prefers_chinese();
                let line = format!("{} · {} · {} · {} · {} · {}", source.browser, source.profile, crate::native_review::collection_label(zh, &source.collection), crate::native_review::source_label(zh, source.state), source.count.map(|n| n.to_string()).unwrap_or_else(|| "—".into()), source.detail);
                div().id(("source-line", idx)).role(gpui::Role::ListItem).aria_label(line.clone()).flex().gap_2().items_center().when_some(browser_marks::asset_path(&source.browser), |row, path| row.child(img(path).size(px(18.)))).child(line)
            })))))
    }
}

pub fn start(
    input: Option<PathBuf>,
    db: Option<PathBuf>,
    source_review: Option<PathBuf>,
) -> anyhow::Result<()> {
    let error = std::rc::Rc::new(std::cell::RefCell::new(None));
    let launch_error = error.clone();
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, gpui::size(px(1200.), px(760.)), cx);
            if let Err(error) = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("BomaklC");
                    let view = cx.new(|cx| Workspace::new(input, db, source_review, cx));
                    let appearance_view = view.downgrade();
                    window
                        .observe_window_appearance(move |_, cx| {
                            let _ = appearance_view.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    let weak = view.downgrade();
                    window.on_window_should_close(cx, move |window, cx| {
                        let _ = weak.update(cx, |view, cx| view.request_close(window, cx));
                        false
                    });
                    window.focus(&view.read(cx).focus.clone(), cx);
                    view
                },
            ) {
                *launch_error.borrow_mut() =
                    Some(format!("Could not open bookmark workspace: {error:#}"));
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
    let result = error.borrow_mut().take();
    match result {
        Some(error) => Err(anyhow::anyhow!(error)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_duplicates_mark_only_later_occurrences() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("bookmarks.html");
        std::fs::write(&input, "<DL><DT><A HREF='https://example.test/'>first</A><DT><A HREF='https://example.test/'>second</A><DT><A HREF='https://example.test/other'>other</A></DL>").unwrap();
        let doc = ReviewDocument::load(&input, None, None).unwrap();
        assert_eq!(
            duplicate_decisions(&doc),
            BTreeMap::from([(1, Decision::Remove)])
        );
    }

    #[test]
    fn stale_dead_is_never_presented_as_current() {
        let now = chrono::Utc::now();
        let mut item = crate::health::review::ReviewItem {
            id: 0,
            title: String::new(),
            url: String::new(),
            path: Vec::new(),
            verdict: "confirmed_dead".into(),
            last_checked_at: Some((now - chrono::Duration::days(365)).to_rfc3339()),
            total_checks: 1,
            evidence: Vec::new(),
        };
        assert_eq!(health_label(&item, now), "Outdated · recheck");
        item.last_checked_at = Some(now.to_rfc3339());
        assert_eq!(health_label(&item, now), "Confirmed dead");
    }
}

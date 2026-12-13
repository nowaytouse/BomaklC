//! GPUI review workspace. Browser data is imported into a disposable copy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::health::review::{Decision, FolderMode, ReviewDocument};
use crate::native_preferences::{
    DnsStrategy, LanguageChoice, NativePreferences, NetworkRoute, PreferencesStore, ProxyHost,
    ScanScheduling, ThemeChoice,
};
use crate::native_scan::{self, ScanHandle};
use crate::native_sources::{self, BrowserImport};
use manual_files::{ImportMode, Pick};
use navigation::{Navigation, Page};
use pages::Palette;
mod browser_marks;
mod cleanup;
mod copy;
mod diagnostics;
mod duplicate_review;
mod duplicates;
mod export;
mod folder_chooser;
mod folder_inputs;
mod history;
mod installed_sources;
mod list_selection;
mod manual;
mod manual_files;
mod navigation;
mod pages;
mod restore;
mod source_selection;

struct Assets;
impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(browser_marks::asset_bytes(path)
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| pages::icon_bytes(path).map(std::borrow::Cow::Owned)))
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
    is_sample: bool,
    directory: Option<tempfile::TempDir>,
    decisions: BTreeMap<usize, Decision>,
    marked_removals: usize,
    duplicates: duplicates::ExactDuplicates,
    show_duplicates: bool,
    selection_tools: bool,
    folder_chooser: Option<folder_chooser::FolderChooser>,
    last_exported: BTreeMap<usize, Decision>,
    selected: BTreeSet<usize>,
    selection_range: list_selection::RangeSelection,
    drag: Option<list_selection::DragSelection>,
    suppress_drag_click: bool,
    undo: Vec<BTreeMap<usize, Decision>>,
    prefs: NativePreferences,
    message: String,
    diagnostics: diagnostics::Session,
    board: manual::Board,
    last_batch: Option<String>,
    lib_location: Result<Option<history::Location>, ()>,
    busy: bool,
    prompting: bool,
    scan: Option<ScanHandle>,
    source_details: Vec<native_sources::SourceRow>,
    source_profiles: Vec<String>,
    show_source_details: bool,
    local_selections: Vec<String>,
    logo: Arc<Image>,
    focus: gpui::FocusHandle,
    list_focus: gpui::FocusHandle,
    cursor: usize,
    nav: Navigation,
    manual_files: Vec<PathBuf>,
    imported_html: BTreeMap<PathBuf, String>,
    files_only_picker: bool,
    export_receipt: Option<crate::health::review::ReviewAudit>,
    export_mode: FolderMode,
    preview: export::Preview,
    restore_selection: Option<crate::health::review::resume::SavedReview>,
    restored_layout: bool,
    bound_input: bool,
    profiles: Vec<crate::source_cleanup::native::Profile>,
    profile_index: usize,
    plan_scope: export::PlanScope,
    cleanup_request: Option<crate::source_cleanup::Request>,
    cleanup_watch: Option<gpui::Task<()>>,
    cleanup_state: cleanup::Stage,
    scan_label: String,
    scan_fraction: Option<f32>,
    scan_finished: bool,
    preferences_writable: bool,
    scroll: gpui::UniformListScrollHandle,
    controls: BTreeMap<&'static str, gpui::FocusHandle>,
    import_cancellation: Option<crate::sync::cancellation::Cancellation>,
    browser_picker: Option<Vec<(crate::data_types::models::BrowserInstallation, bool, bool)>>,
    browser_picker_focus: Vec<gpui::FocusHandle>,
    picker_scroll: gpui::ScrollHandle,
    browser_picker_issues: Vec<serde_json::Value>,
    picker_scope: installed_sources::PickerScope,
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
        let batch = input.as_ref().filter(|p| p.is_dir()).cloned();
        let doc = input.filter(|_| batch.is_none()).and_then(|path| {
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
            is_sample: false,
            directory: None,
            decisions: BTreeMap::new(),
            marked_removals: 0,
            duplicates: duplicates::ExactDuplicates::default(),
            show_duplicates: false,
            selection_tools: false,
            folder_chooser: None,
            last_exported: BTreeMap::new(),
            selected: BTreeSet::new(),
            selection_range: Default::default(),
            drag: None,
            suppress_drag_click: false,
            undo: Vec::new(),
            prefs,
            message,
            diagnostics: diagnostics::Session::local(),
            board: Default::default(),
            last_batch: None,
            lib_location: Ok(None),
            busy: false,
            prompting: false,
            scan: None,
            source_details: Vec::new(),
            source_profiles: Vec::new(),
            show_source_details: false,
            local_selections: Vec::new(),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/branding/bomaklc-symbol.png").to_vec(),
            )),
            focus: cx.focus_handle().tab_stop(true),
            list_focus: cx.focus_handle().tab_stop(true),
            cursor: 0,
            nav: Navigation::default(),
            manual_files: Vec::new(),
            imported_html: BTreeMap::new(),
            files_only_picker: false,
            export_receipt: None,
            export_mode: FolderMode::Original,
            preview: export::Preview::default(),
            restore_selection: None,
            restored_layout: false,
            bound_input: false,
            profiles: Vec::new(),
            profile_index: 0,
            plan_scope: export::PlanScope::CopyOnly,
            cleanup_request: None,
            cleanup_watch: None,
            cleanup_state: cleanup::Stage::Waiting,
            scan_label: String::new(),
            scan_fraction: None,
            scan_finished: false,
            preferences_writable,
            scroll: gpui::UniformListScrollHandle::new(),
            controls: [
                "home",
                "review",
                "back",
                "trim-folders",
                "export-organize",
                "export-prune",
                "export-original",
                "export-save",
                "plan-off",
                "plan-migrated",
                "plan-marked",
                "profile-next",
                "profile-prev",
                "restore-audit",
                "restore-current",
                "locate-plan",
                "tree-view",
                "tree-changes",
                "tree-fold",
                "tree-reset",
                "density",
                "files-only",
                "picker-files",
                "picker-folders",
                "picker-new",
                "picker-clear-files",
                "cleanup-plan",
                "connect-browser",
                "developer-mode",
                "disconnect-browser",
                "cleanup",
                "show-recovery",
                "show-export",
                "manual",
                "manual-scope",
                "manual-all",
                "manual-invert",
                "manual-clear",
                "manual-done",
                "manual-reset",
                "manual-undo",
                "end-review",
                "open-check",
                "manual-newer",
                "manual-older",
                "manual-backup",
                "manual-imported",
                "manual-demo",
                "manual-pending",
                "manual-forget",
                "library-show",
                "library-delete",
                "library-move",
                "copy-log",
                "clear-log",
                "scan-log",
                "import-marker",
                "rebuild-html",
                "migrated",
                "marked",
                "authorize",
                "bound-file",
                "discard-request",
                "chrome-helper",
                "port-6152",
                "port-7890",
                "port-8080",
                "import",
                "picker-import",
                "picker-local",
                "source-details",
                "picker-all",
                "picker-none",
                "picker-bookmarks",
                "picker-reading",
                "cancel",
                "sample",
                "previous",
                "settings",
                "theme",
                "language",
                "duplicates",
                "list-all",
                "list-none",
                "dup-first",
                "dup-tools",
                "dup-prev",
                "dup-next",
                "dup-random",
                "dup-short",
                "dup-long",
                "dup-folder",
                "dup-invert",
                "dup-keep-only",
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
            browser_picker: None,
            browser_picker_focus: Vec::new(),
            picker_scroll: gpui::ScrollHandle::new(),
            browser_picker_issues: Vec::new(),
            picker_scope: Default::default(),
        };
        if let Some(doc) = doc {
            let error = workspace.message.clone();
            workspace.accept(doc, None, sources);
            if !error.is_empty() {
                workspace.message = format!("{error} · {}", workspace.message);
            }
        }
        if let Some(directory) = batch {
            if db.is_some() || source.is_some() {
                workspace.message = copy::tr(
                    workspace.prefs.language,
                    "检测目录包含自己的检测和来源记录，不能另外指定。",
                    "A saved check uses its own database and source report.",
                )
                .into();
            } else {
                workspace.load_previous(directory, cx);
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
        if !self.busy
            && self.decisions == self.last_exported
            && !self
                .cleanup_request
                .as_ref()
                .is_some_and(|r| r.link.is_some() && r.finished().is_err())
        {
            window.remove_window();
            return;
        }
        let detail = copy::tr(self.prefs.language, "关闭将断开浏览器连接，可能丢失未导出的决定。已经确认的移除不会因此撤销。确定关闭？", "Closing disconnects the browser and may discard unsaved decisions. It cannot undo an approved removal. Close anyway?");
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

    fn end_review(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.nav.current != Page::Home || self.doc.is_none() || self.prompting || self.busy {
            return;
        }
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let connecting = self
            .cleanup_request
            .as_ref()
            .is_some_and(|r| r.link.is_some() || r.sent);
        let unfinished = self.scan.is_some() && !self.scan_finished;
        if self.decisions == self.last_exported
            && !self.restored_layout
            && !connecting
            && !unfinished
        {
            self.leave_review();
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let mut detail=t("未导出的标记和撤销记录将丢失。不会删除书签、导出文件或历史清单。","Unsaved decisions and undo history will be lost. Bookmarks, exports and saved checklists stay intact.").to_string();
        if unfinished {
            detail.push_str(t(
                "\n独立检测将继续运行。",
                "\nThe separate check will continue running.",
            ));
        }
        if connecting {
            detail.push_str(t(
                "\n将断开扩展。已确认的移除不会撤销。",
                "\nThe extension will disconnect. Approved removals will not be undone.",
            ));
        }
        self.prompting = true;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            t("关闭当前审阅？", "Close this review?"),
            Some(&detail),
            &[t("取消", "Cancel"), t("关闭审阅", "Close review")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let close = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if close && this.nav.current == Page::Home && !this.busy {
                    this.leave_review();
                    window.focus(&this.focus, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn leave_review(&mut self) {
        // The independent worker has its own copy. Keep its status handle so
        // closing a review cannot accidentally allow a second concurrent scan.
        let running = self
            .scan
            .take()
            .filter(|s| !s.status().is_ok_and(|status| status.exit_code.is_some()));
        self.clear_review();
        self.scan = running;
        self.read_scan_label();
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
        if self.decisions == self.last_exported && (id != "picker-new" || self.doc.is_none()) {
            self.replace_action(id, window, cx);
            return;
        }
        self.prompting = true;
        let l = self.prefs.language;
        let (title, detail, confirm) = if id == "picker-new" && self.nav.current == Page::Restore {
            (
                copy::tr(l,"恢复后替换当前审阅？","Replace this review after verification?"),
                copy::tr(l,"只有来源和上次的副本完全匹配，才会换成上次的审阅。当前未保存的标记和撤销记录将丢失。不会改写文件或浏览器书签。","Only a verified match replaces this review. Unsaved marks and undo history will be lost. Files and browser bookmarks stay unchanged."),
                copy::tr(l,"核对并恢复","Verify and restore"),
            )
        } else if id == "picker-new" {
            (
                copy::tr(l, "开始新一轮审阅？", "Start a new review?"),
                copy::tr(l, "导入成功后才替换当前列表。旧的勾选、保留和移除标记及撤销记录不会带入。原文件和已导出的副本不变。", "Your list is replaced only after import succeeds. Selections, decisions and undo history start fresh. Source files and previous exports stay unchanged."),
                copy::tr(l, "开始新一轮", "Start new review"),
            )
        } else {
            (
                copy::tr(l, "放弃审阅决定？", "Discard review decisions?"),
                copy::tr(
                    l,
                    "打开其他书签将丢弃尚未导出的决定。",
                    "Opening another collection discards decisions not yet exported.",
                ),
                copy::tr(l, "放弃决定", "Discard"),
            )
        };
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            title,
            Some(detail),
            &[copy::tr(l, "取消", "Cancel"), confirm],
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
            "picker-new" => self.import_sources(ImportMode::New, cx),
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
        self.install_review(doc, directory, sources, false);
    }

    fn install_review(
        &mut self,
        doc: ReviewDocument,
        directory: Option<tempfile::TempDir>,
        sources: Vec<native_sources::SourceRow>,
        sample: bool,
    ) {
        self.clear_review();
        self.is_sample = sample;
        self.duplicates = duplicates::ExactDuplicates::find(&doc);
        if !sample {
            self.diagnostics.record("import.ok");
        }
        let groups = self.duplicates.groups;
        self.message = if self.prefs.language.prefers_chinese() {
            format!(
                "已导入 {} 条书签，找到 {groups} 组精确重复。",
                doc.items.len()
            )
        } else {
            format!(
                "{} bookmarks loaded · {groups} exact-match groups.",
                doc.items.len()
            )
        };
        self.nav.go(Page::Review);
        self.bound_input = crate::source_cleanup::is_bound_input(&doc.input_path);
        self.doc = Some(doc);
        self.directory = directory;
        self.source_profiles = native_sources::imported_profiles(&sources);
        self.source_details = sources;
    }

    fn clear_review(&mut self) {
        self.doc = None;
        self.is_sample = false;
        self.directory = None;
        self.duplicates = Default::default();
        self.show_duplicates = false;
        self.selection_tools = false;
        self.folder_chooser = None;
        self.export_mode = FolderMode::Original;
        self.plan_scope = export::PlanScope::CopyOnly;
        self.cleanup_state = cleanup::Stage::Waiting;
        self.message.clear();
        self.scroll = gpui::UniformListScrollHandle::new();
        self.restore_selection = None;
        self.restored_layout = false;
        self.preview = export::Preview::default();
        self.cleanup_watch = None;
        self.bound_input = false;
        self.profiles.clear();
        self.profile_index = 0;
        self.export_receipt = None;
        self.last_batch = None;
        self.cleanup_request = None;
        self.imported_html.clear();
        self.scan_label.clear();
        self.scan_fraction = None;
        self.scan_finished = false;
        self.source_profiles.clear();
        self.source_details.clear();
        self.show_source_details = false;
        self.local_selections.clear();
        self.decisions.clear();
        self.marked_removals = 0;
        self.last_exported.clear();
        self.selected.clear();
        self.selection_range.reset();
        self.drag = None;
        self.suppress_drag_click = false;
        self.undo.clear();
        self.scan = None;
        self.cursor = 0;
    }

    fn import_browsers(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if !self.can_replace(cx) {
            return;
        }
        self.manual_files.clear();
        self.files_only_picker = false;
        window.focus(&self.focus, cx);
        self.busy = true;
        self.browser_picker = Some(Vec::new());
        self.browser_picker_focus.clear();
        self.picker_scope = Default::default();
        self.browser_picker_issues.clear();
        self.message = "Looking for browser installations…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                installed_sources::discover().map(|(apps,issues)|{
                    let profiles=apps.iter().map(installed_sources::profiles).collect::<Vec<_>>();
                    (apps,issues,profiles)
                })
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if this.browser_picker.is_none() {
                    cx.notify();
                    return;
                }
                match result {
                    Ok((installations, issues, profiles)) => {
                        this.message = if issues.is_empty() { "Choose browser collections to import.".into() } else { format!("Choose browser collections; {} discovery issue(s) could not be inspected.", issues.len()) };
                        this.browser_picker_focus = (0..installations.len() * 3).map(|_| cx.focus_handle().tab_stop(true)).collect();
                        this.picker_scope = installed_sources::PickerScope{installed:installations.len(),base_issues:issues.len(),local_visible:false,profiles};
                        this.browser_picker_issues = issues;
                        this.browser_picker = Some(installations.into_iter().map(|i| (i, false, false)).collect());
                    }
                    Err(error) => {
                        this.browser_picker_focus.clear();
                        this.picker_scope=Default::default();
                        this.browser_picker_issues=vec![serde_json::json!({"source_type":"browser_discovery","status":"failed","error":error.to_string()})];
                        this.picker_scope.base_issues=1;
                        this.browser_picker=Some(Vec::new());
                        this.message=format!("Browser discovery failed: {error:#}");
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn toggle_collection(&mut self, row: usize, collection: usize, cx: &mut Context<'_, Self>) {
        if self.prompting || self.busy {
            return;
        }
        if let Some((installation, b, l)) =
            self.browser_picker.as_mut().and_then(|p| p.get_mut(row))
        {
            let supports_reading = !matches!(
                installation.kind,
                crate::data_types::models::BrowserKind::Firefox(_)
            );
            match collection {
                0 => *b = !*b,
                1 if supports_reading => *l = !*l,
                2 => {
                    let selected = !(*b && (*l || !supports_reading));
                    *b = selected;
                    *l = selected && supports_reading;
                }
                _ => return,
            }
            cx.notify();
        }
    }

    fn sweep_picker(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let Some(column) = drag.column else {
            return;
        };
        let Some((range, select)) = drag.sweep(row) else {
            return;
        };
        if let Some(picker) = &mut self.browser_picker {
            for index in range {
                if let Some(item) = picker.get_mut(index) {
                    source_selection::paint(item, Some(column), select);
                }
            }
            self.suppress_drag_click = true;
            cx.notify();
        }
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
            Ok((doc, dir)) => self.install_review(doc, Some(dir), Vec::new(), true),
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
                        this.diagnostics.record("scan.started");
                        this.scan = Some(handle);
                        this.scan_finished = false;
                        this.scan_label =
                            copy::tr(this.prefs.language, "检测已启动", "Check started").into();
                        this.message = "Check started. Use Refresh check to see progress.".into();
                    }
                    Err(error) => {
                        this.diagnostics.record("scan.start_failed");
                        this.message = format!("Check failed: {error:#}");
                    }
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
            prompt: Some(
                copy::tr(
                    self.prefs.language,
                    "选择含 input.html 的检测文件夹",
                    "Choose the check folder containing input.html",
                )
                .into(),
            ),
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
            anyhow::ensure!(
                handle.input().is_file(),
                "{}",
                copy::tr(
                    self.prefs.language,
                    "请选择含 input.html 的检测文件夹，不是里面的 health 子文件夹。",
                    "Choose the check folder containing input.html, not its health subfolder."
                )
            );
            let status = handle.status()?;
            let completed = status.exit_code == Some(0) && status.state == "completed";
            if completed {
                handle.verify_complete()?;
            }
            let report = handle.report();
            let db = handle.db();
            let doc = ReviewDocument::load(
                &handle.input(),
                (completed && db.is_file()).then_some(db.as_path()),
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
        let observed = handle.status();
        self.scan_finished = observed.as_ref().is_ok_and(|s| s.exit_code.is_some());
        match observed {
            Ok(status) if status.state == "completed" && status.exit_code == Some(0) => {
                match handle.verify_complete().and_then(|()| {
                    let original = self
                        .doc
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Original review is no longer open"))?;
                    let db = handle.db();
                    let mut updated = ReviewDocument::load(
                        &original.input_path,
                        db.is_file().then_some(db.as_path()),
                        None,
                    )?;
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
                    updated.origins.clone_from(&original.origins);
                    Ok(updated)
                }) {
                    Ok(doc) => {
                        self.doc = Some(doc);
                        self.diagnostics.record("scan.verified");
                        self.message = "Check complete and verified".into();
                    }
                    Err(error) => {
                        self.diagnostics.record("scan.verification_failed");
                        self.message = format!("Check could not be verified: {error:#}");
                    }
                }
            }
            Ok(status) if status.state == "failed" => {
                self.diagnostics.record("scan.failed");
                self.message = format!(
                    "{}: {}",
                    copy::tr(self.prefs.language, "检测失败", "Check failed"),
                    status.error.unwrap_or_else(|| format!(
                        "{} {} · {}: {}",
                        copy::tr(self.prefs.language, "阶段", "Phase"),
                        status.phase,
                        copy::tr(self.prefs.language, "退出码", "Exit code"),
                        status
                            .exit_code
                            .map_or_else(|| "—".into(), |v| v.to_string())
                    ))
                );
            }
            Ok(status) if status.state == "completed" => {
                self.message = copy::tr(
                    self.prefs.language,
                    "已完成检测，正在等待后台进程写入最终结果。",
                    "Checks finished; waiting for the final process receipt.",
                )
                .into();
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

    fn begin_drag(&mut self, column: Option<usize>, row: usize, select: bool) {
        self.suppress_drag_click = false;
        if !self.busy && !self.prompting {
            self.drag = Some(list_selection::DragSelection::new(column, row, select));
        }
    }

    fn sweep_bookmarks(&mut self, row: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(drag) = &mut self.drag else { return };
        if drag.column.is_some() {
            return;
        }
        let Some((crossed, select)) = drag.sweep(row) else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        for index in crossed {
            if let Some(item) = self.document_index(index).and_then(|i| doc.items.get(i)) {
                if select {
                    self.selected.insert(item.id);
                } else {
                    self.selected.remove(&item.id);
                }
            }
        }
        self.suppress_drag_click = true;
        self.cursor = row;
        self.selection_range.anchor(row);
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn toggle_row(
        &mut self,
        index: usize,
        id: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.prompting || self.busy {
            return;
        }
        self.move_cursor(index, extend);
        window.focus(&self.list_focus, cx);
        if !extend && !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        cx.notify();
    }

    fn move_cursor(&mut self, to: usize, extend: bool) {
        if extend {
            if let Some(doc) = &self.doc {
                let duplicates = self.show_duplicates.then_some(&self.duplicates.rows);
                self.selection_range
                    .extend(self.cursor, to, &mut self.selected, |row| {
                        let index = match duplicates {
                            Some(rows) => rows.get(row)?.0,
                            None => row,
                        };
                        doc.items.get(index).map(|item| item.id)
                    });
            }
        } else {
            self.selection_range.anchor(to);
        }
        self.cursor = to;
    }

    fn select_visible(&mut self, all: bool) {
        self.selection_range.reset();
        if all {
            if let Some(doc) = &self.doc {
                self.selected = (0..self.visible_count())
                    .filter_map(|row| doc.items.get(self.document_index(row)?).map(|item| item.id))
                    .collect();
            }
        } else {
            self.selected.clear();
        }
    }

    fn decide(&mut self, decision: Decision, cx: &mut Context<'_, Self>) {
        if self.selected.is_empty() {
            return;
        }
        self.undo.push(self.decisions.clone());
        for id in &self.selected {
            self.decisions.insert(*id, decision);
        }
        self.update_mark_counts();
        let n = self.selected.len();
        self.message = if self.prefs.language.prefers_chinese() {
            format!("已更新 {n} 条所选书签的标记。")
        } else {
            format!("Updated marks for {n} selected bookmarks.")
        };
        cx.notify();
    }

    fn update_mark_counts(&mut self) {
        self.marked_removals = self
            .decisions
            .values()
            .filter(|&&d| d == Decision::Remove)
            .count();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.doc.is_none() || self.busy || self.prompting {
            return;
        }
        if !self.restored_layout {
            self.export_mode = if self.prefs.remove_empty_folders {
                FolderMode::Prune
            } else {
                FolderMode::Original
            };
            self.preview = export::Preview::default();
        }
        self.default_plan_scope();
        self.message.clear();
        self.navigate(Page::Export, window, cx);
        self.refresh_preview(cx);
    }

    fn export_picker(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.doc.is_none()
            || self.nav.current != Page::Export
            || self.plan_scope == export::PlanScope::Choose
            || self.preview.data.is_none()
            || (self.bound_input && self.export_mode == FolderMode::Organize)
        {
            return;
        }
        self.prompting = true;
        let directory = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let picker = cx.prompt_for_new_path(&directory, Some("reviewed-bookmarks.html"));
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(path))) => this.export_to(path, window, cx),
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

    fn export_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.plan_scope == export::PlanScope::Choose {
            return;
        }
        let Some(doc) = &self.doc else {
            return;
        };
        let Some(preview) = &self.preview.data else {
            return;
        };
        let result = doc.export_edited_copy(
            &self.decisions,
            &path,
            true,
            self.export_mode,
            &self.preview.edits,
            Some(&preview.digest),
        );
        self.diagnostics.record(if result.is_ok() {
            "export.copy_saved"
        } else {
            "export.failed"
        });
        self.message = match result {
            Ok(audit) => {
                self.last_exported.clone_from(&self.decisions);
                if self.is_sample {
                    self.navigate(Page::Review, window, cx);
                    self.message = copy::tr(
                        self.prefs.language,
                        "已导出示例，不加入整理记录。",
                        "Sample exported without adding a checklist.",
                    )
                    .into();
                    cx.notify();
                    return;
                }
                let msg = if self.prefs.language.prefers_chinese() {
                    format!("已导出 {} 条 · 排除 {} 条 · 清理空目录 {} 个 · 合并目录 {} 个 · 清理分隔线 {} 条", audit.retained_count,audit.removed_count,audit.empty_folders_removed,audit.folders_merged,audit.separators_removed)
                } else {
                    format!("Saved {} · Excluded {} · Empty folders removed {} · Folders merged {} · Separators removed {}", audit.retained_count,audit.removed_count,audit.empty_folders_removed,audit.folders_merged,audit.separators_removed)
                };
                self.cleanup_request = None;
                let mut msg = msg;
                if let Some(migrated) = self.plan_scope.migrated() {
                    match crate::source_cleanup::Request::for_profile(
                        doc,
                        &audit,
                        migrated,
                        self.profiles.get(self.profile_index),
                    ) {
                        Ok(request) => {
                            self.diagnostics.record("cleanup.plan_created");
                            self.cleanup_request = Some(request);
                            self.cleanup_state = cleanup::Stage::Waiting;
                        }
                        Err(e) => {
                            self.diagnostics.record("cleanup.plan_failed");
                            let reason=copy::tr(self.prefs.language,"副本已保存，但无法准备原件备份。检查保存位置和来源后再试。","Copy saved, but the backup failed. Check the destination and source before retrying.");
                            msg = if self.prefs.developer_mode {
                                format!("{reason} {e:#}")
                            } else {
                                reason.into()
                            };
                        }
                    }
                } else {
                    self.diagnostics
                        .record(if self.bound_input || !self.profiles.is_empty() {
                            "export.copy_only"
                        } else {
                            "export.no_profile"
                        });
                }
                self.last_batch = history::Store::local()
                    .and_then(|s| s.record(doc, &audit))
                    .ok();
                if self.last_batch.is_none() {
                    msg.push_str(copy::tr(
                        self.prefs.language,
                        " · 已导出，但手动清单未保存。请检查设置中的记录库。",
                        " · Export saved, but not the checklist. Check History in Settings.",
                    ));
                }
                self.export_receipt = Some(audit);
                let next = self.nav.after_export(self.cleanup_request.is_some());
                self.navigate(next, window, cx);
                msg
            }
            Err(error) if self.prefs.language.prefers_chinese() => {
                format!("未导出，请检查文件名和保存位置：{error:#}")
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

    fn visible_count(&self) -> usize {
        if self.show_duplicates {
            self.duplicates.rows.len()
        } else {
            self.doc.as_ref().map_or(0, |doc| doc.items.len())
        }
    }

    fn document_index(&self, row: usize) -> Option<usize> {
        if self.show_duplicates {
            self.duplicates.rows.get(row).map(|&(i, _)| i)
        } else {
            Some(row)
        }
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
        if self.prompting {
            return;
        }
        // Esc leaves a chooser even when focus is on its pinned toolbar.
        if event.keystroke.key == "escape"
            && !event.keystroke.modifiers.modified()
            && (self.folder_chooser.is_some() || self.browser_picker.is_some())
        {
            self.action("back", window, cx);
            cx.stop_propagation();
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
            if self.browser_picker.is_some() {
                if let Some(index) = self
                    .browser_picker_focus
                    .iter()
                    .position(|f| f.is_focused(window))
                {
                    self.picker_scroll.scroll_to_item(index / 3);
                    cx.notify();
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.folder_chooser.is_some() || self.busy {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let select_shortcut = key.eq_ignore_ascii_case("a")
            && mods.secondary(cx)
            && mods.number_of_modifiers() == 1 + u8::from(mods.shift);
        if self.browser_picker.is_some() {
            if select_shortcut {
                self.action(
                    if mods.shift {
                        "picker-none"
                    } else {
                        "picker-all"
                    },
                    window,
                    cx,
                );
                cx.stop_propagation();
            }
            return;
        }
        if self.nav.current != Page::Review {
            if self.nav.current == Page::Manual && self.manual_key(key, mods, window, cx) {
                cx.stop_propagation();
                return;
            }
            if self.nav.current == Page::Export
                && !mods.modified()
                && self.tree_key(key, window, cx)
            {
                cx.stop_propagation();
                return;
            }
            if key == "escape" && !mods.modified() && self.nav.current != Page::Home {
                self.action("back", window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let count = self.visible_count();
        if count > 0 && select_shortcut {
            self.action(
                if mods.shift { "list-none" } else { "list-all" },
                window,
                cx,
            );
            cx.stop_propagation();
            return;
        }
        if !self.focus.is_focused(window) && !self.list_focus.is_focused(window) {
            return;
        }
        if count > 0
            && matches!(key, "up" | "down" | "home" | "end")
            && !mods.platform
            && !mods.control
            && !mods.alt
        {
            let to = match key {
                "up" => self.cursor.saturating_sub(1),
                "down" => self.cursor.saturating_add(1).min(count - 1),
                "home" => 0,
                _ => count - 1,
            };
            self.move_cursor(to, mods.shift);
            window.focus(&self.list_focus, cx);
            self.scroll
                .scroll_to_item(to, gpui::ScrollStrategy::Nearest);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if mods.modified() {
            return;
        }
        match key {
            "enter" if self.show_duplicates && self.list_focus.is_focused(window) => {
                self.preview_one_copy(self.cursor, window, cx);
            }
            "space" if count > 0 => {
                let Some(id) = self
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.items.get(self.document_index(self.cursor)?))
                    .map(|item| item.id)
                else {
                    return;
                };
                self.toggle_row(self.cursor, id, false, window, cx);
            }
            "a" if count > 0 => self.select_visible(true),
            "escape" if !self.selected.is_empty() => self.select_visible(false),
            "escape" => self.action("back", window, cx),
            "k" => self.decide(Decision::Keep, cx),
            "r" => self.decide(Decision::Remove, cx),
            "u" => self.action("undo", window, cx),
            "o" => self.action("files-only", window, cx),
            "e" => self.export(window, cx),
            _ => return,
        }
        if count > 0 {
            self.scroll
                .scroll_to_item(self.cursor, gpui::ScrollStrategy::Nearest);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn action(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.prompting
            || (self.busy && !matches!(id, "cancel" | "home" | "review" | "settings" | "back"))
        {
            return;
        }
        match id {
            "import" => self.import_browsers(window, cx),
            "picker-import" if self.nav.current != Page::Restore => {
                self.import_sources(ImportMode::Append, cx)
            }
            "picker-new" => self.request_replace("picker-new", window, cx),
            "picker-files" => self.pick_manual_files(Pick::Files, cx),
            "picker-folders" => self.pick_manual_files(Pick::Folders, cx),
            "files-only" if self.can_replace(cx) => {
                self.files_only_picker = true;
                self.browser_picker = Some(vec![]);
                self.picker_scope = Default::default();
                self.manual_files.clear();
                self.browser_picker_focus.clear();
                self.browser_picker_issues.clear();
                self.message.clear();
                window.focus(&self.focus, cx);
                cx.notify();
            }
            "picker-clear-files" => {
                self.manual_files.clear();
                cx.notify();
            }
            "picker-local" => self.toggle_local_sources(cx),
            "source-details" => {
                self.show_source_details = !self.show_source_details;
                cx.notify();
            }
            "picker-all" | "picker-none" | "picker-bookmarks" | "picker-reading" => {
                if let Some(picker) = &mut self.browser_picker {
                    let bulk = match id {
                        "picker-all" => source_selection::Bulk::All,
                        "picker-none" => source_selection::Bulk::None,
                        "picker-bookmarks" => source_selection::Bulk::Bookmarks,
                        _ => source_selection::Bulk::Reading,
                    };
                    source_selection::apply(picker, bulk);
                    cx.notify();
                }
            }
            "back" if self.folder_chooser.is_some() => self.close_folder_chooser(window, cx),
            "home" | "back" if self.browser_picker.is_some() => {
                if let Some(cancel) = &self.import_cancellation {
                    cancel.cancel();
                }
                self.browser_picker = None;
                self.browser_picker_focus.clear();
                self.browser_picker_issues.clear();
                self.picker_scope = Default::default();
                self.manual_files.clear();
                self.message = copy::tr(
                    self.prefs.language,
                    "已退出导入，当前审阅未更改。",
                    "Import closed. Review unchanged.",
                )
                .into();
                let target = if id == "home" {
                    Page::Home
                } else {
                    self.nav.current
                };
                self.navigate(target, window, cx);
            }
            "back" if self.nav.current == Page::Review && self.show_duplicates => {
                self.action("duplicates", window, cx)
            }
            "back" => self.navigate(self.nav.parent(), window, cx),
            "cancel" => {
                if let Some(cancellation) = &self.import_cancellation {
                    cancellation.cancel();
                    self.message = "Cancelling import…".into();
                    cx.notify();
                }
            }
            "sample" if self.doc.is_none() => self.request_replace("sample", window, cx),
            "end-review" => self.end_review(window, cx),
            "open-check" if self.nav.current == Page::Home && self.doc.is_none() => {
                if let Some(scan) = &self.scan {
                    self.load_previous(scan.directory.clone(), cx);
                }
            }
            "previous" => self.request_replace("previous", window, cx),
            "home" => {
                self.folder_chooser = None;
                self.navigate(Page::Home, window, cx);
            }
            "review" if self.doc.is_some() => self.navigate(Page::Review, window, cx),
            "settings" => self.navigate(Page::Settings, window, cx),
            "library-show" | "library-move" | "library-delete" => {
                self.storage_action(id, window, cx)
            }
            "manual" | "manual-scope" | "manual-newer" | "manual-older" | "manual-backup"
            | "manual-all" | "manual-invert" | "manual-clear" | "manual-done" | "manual-reset"
            | "manual-undo" | "manual-imported" | "manual-demo" | "manual-pending"
            | "manual-forget" => self.manual_action(id, window, cx),
            "copy-log" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.diagnostics.report()));
                self.message = copy::tr(
                    self.prefs.language,
                    "已复制最近的诊断日志。",
                    "Recent diagnostics copied.",
                )
                .into();
                cx.notify();
            }
            "clear-log" => {
                self.message = if self.diagnostics.clear() {
                    String::new()
                } else {
                    copy::tr(
                        self.prefs.language,
                        "无法清空本地日志，请检查数据位置。",
                        "Could not clear the log. Check data location.",
                    )
                    .into()
                };
                cx.notify();
            }
            "scan-log" => {
                if let Some(scan) = &self.scan {
                    let path = scan.directory.join("health/browser-sync.log");
                    if path.is_file() {
                        cx.reveal_path(&path);
                    } else {
                        self.message = copy::tr(
                            self.prefs.language,
                            "当前批次没有检测日志。",
                            "No log for this check.",
                        )
                        .into();
                        cx.notify();
                    }
                }
            }
            "density" => {
                use crate::native_preferences::DisplayDensity::*;
                self.prefs.density = if self.prefs.density == Compact {
                    Comfortable
                } else {
                    Compact
                };
                self.save_preferences(cx)
            }
            "trim-folders" => {
                self.prefs.remove_empty_folders = !self.prefs.remove_empty_folders;
                self.save_preferences(cx)
            }
            "chrome-helper" => self.open_cleanup_helper(cx),
            "developer-mode" => {
                self.prefs.developer_mode = !self.prefs.developer_mode;
                self.save_preferences(cx);
            }
            "locate-plan" if self.prefs.developer_mode && self.decisions == self.last_exported => {
                if let Some(req) = self.cleanup_request.as_ref().filter(|r| !r.sent) {
                    cx.reveal_path(&req.directory.join("plan.json"));
                }
            }
            "restore-audit" if self.can_replace(cx) => self.pick_review(window, cx),
            "restore-current" if self.nav.current == Page::Restore => {
                self.restore_current(window, cx)
            }
            "plan-off" | "plan-marked" | "plan-migrated" | "profile-next" | "profile-prev"
                if matches!(self.nav.current, Page::Export | Page::Cleanup)
                    && (self.nav.current == Page::Export || self.cleanup_request.is_none()) =>
            {
                self.choose_plan(id);
                cx.notify();
            }
            "cleanup" => {
                self.message.clear();
                self.navigate(Page::Cleanup, window, cx);
            }
            "bound-file" if self.prefs.developer_mode && self.can_replace(cx) => {
                self.pick_bound_file(window, cx)
            }
            "cleanup-plan" if self.prefs.developer_mode => self.save_cleanup_plan(window, cx),
            "connect-browser" | "disconnect-browser" => self.cleanup_action(id, window, cx),
            "migrated" | "marked" | "authorize" | "discard-request" | "show-recovery"
            | "show-export" | "import-marker" | "rebuild-html" => {
                self.cleanup_action(id, window, cx)
            }
            "port-6152" | "port-7890" | "port-8080" => {
                self.prefs.network.proxy_port = match id {
                    "port-6152" => 6152,
                    "port-7890" => 7890,
                    _ => 8080,
                };
                self.save_preferences(cx);
            }
            "theme" => self.theme(window, cx),
            "language" => {
                self.prefs.language = match self.prefs.language {
                    LanguageChoice::System => LanguageChoice::SimplifiedChinese,
                    LanguageChoice::SimplifiedChinese => LanguageChoice::English,
                    LanguageChoice::English => LanguageChoice::System,
                };
                self.save_preferences(cx);
            }
            "check" => self.check(window, cx),
            "refresh" if self.nav.current == Page::Home => {
                self.read_scan_label();
                cx.notify()
            }
            "refresh" => self.refresh(window, cx),
            "keep" => self.decide(Decision::Keep, cx),
            "list-all" | "list-none" => {
                self.select_visible(id == "list-all");
                window.focus(&self.list_focus, cx);
                cx.notify();
            }
            "duplicates" => {
                self.show_duplicates = !self.show_duplicates;
                self.selection_tools = false;
                self.cursor = 0;
                self.select_visible(false);
                self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Nearest);
                self.message = if self.show_duplicates {
                    if self.visible_count() == 0 {copy::tr(self.prefs.language, "未找到完整网址相同的书签。", "No bookmarks have the same full URL.")}
                    else {copy::tr(self.prefs.language, "比较文件夹，点「只留这份」预览本组；跨组处理请用「批量选择」。", "Compare folders and choose Keep this… for one group, or use Batch selection for many.")}
                } else {copy::tr(self.prefs.language,"已返回全部书签，导出标记不变。","Back to all bookmarks; export marks are unchanged.")}.into();
                window.focus(&self.list_focus, cx);
                cx.notify();
            }
            "dup-tools" if self.show_duplicates => {
                self.selection_tools = !self.selection_tools;
                cx.notify();
            }
            "dup-prev" | "dup-next" if self.show_duplicates => {
                if let Some(range) = self.duplicates.group_range(self.cursor) {
                    let to = if id == "dup-next" {
                        (range.end < self.visible_count()).then_some(range.end)
                    } else {
                        range
                            .start
                            .checked_sub(1)
                            .and_then(|row| self.duplicates.group_range(row))
                            .map(|r| r.start)
                    };
                    if let Some(to) = to {
                        self.move_cursor(to, false);
                        self.scroll.scroll_to_item(to, gpui::ScrollStrategy::Top);
                    }
                }
                window.focus(&self.list_focus, cx);
                cx.notify();
            }
            "dup-first" | "dup-random" | "dup-short" | "dup-long" | "dup-folder" | "dup-invert"
            | "dup-keep-only"
                if self.show_duplicates =>
            {
                self.duplicate_action(id, window, cx)
            }
            "select-dead" => {
                self.selection_range.reset();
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
                    self.update_mark_counts();
                    self.message = copy::tr(
                        self.prefs.language,
                        "已撤销上一次标记；当前勾选不变。",
                        "Last marks undone; your selection is unchanged.",
                    )
                    .into();
                    cx.notify();
                }
            }
            "export" => self.export(window, cx),
            "export-save" => self.export_picker(window, cx),
            "tree-view" | "tree-changes" | "tree-fold" | "tree-reset"
                if self.nav.current == Page::Export =>
            {
                self.tree_action(id, window, cx)
            }
            "export-organize" | "export-prune" | "export-original"
                if self.nav.current == Page::Export =>
            {
                let mode = match id {
                    "export-organize" if !self.bound_input => FolderMode::Organize,
                    "export-prune" => FolderMode::Prune,
                    _ => FolderMode::Original,
                };
                if mode == self.export_mode && self.preview.data.is_some() {
                    return;
                }
                self.export_mode = mode;
                self.preview.edits = Default::default();
                self.preview.changes = false;
                self.refresh_preview(cx);
                cx.notify();
            }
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
        let palette = Palette::new(dark);
        let Palette {
            bg,
            panel,
            ink,
            muted,
            border,
            ..
        } = palette;
        let busy_indicator = self.busy.then(|| {
            let dot = div().size(px(8.)).rounded_full().bg(rgb(palette.accent));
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
            let home_detail = self.home_detail(id);
            let weak = cx.entity().downgrade();
            let primary = matches!(
                id,
                "review" | "picker-import" | "export-save" | "restore-current" | "manual-done"
            ) || (id == "import"
                && self.nav.current == Page::Home
                && self.browser_picker.is_none())
                || (id == "export" && self.nav.current != Page::Home)
                || (self.nav.current == Page::Restore && id == "picker-new")
                || (self.nav.current == Page::Cleanup
                    && matches!(id, "connect-browser" | "restore-audit" | "migrated"));
            let nav = self.nav.current == Page::Review
                && self.browser_picker.is_none()
                && matches!(
                    id,
                    "files-only" | "settings" | "duplicates" | "restore-audit"
                );
            let icon = match id {
                "duplicates" if self.show_duplicates => Some("review"),
                "restore-audit" => Some("restore-audit"),
                "previous" | "settings" | "files-only" | "home" | "back" | "duplicates"
                | "check" | "cleanup" | "import" | "export" | "picker-files" | "picker-folders" => {
                    Some(id)
                }
                _ => None,
            };
            div()
                .id(id)
                .role(if matches!(id, "picker-local" | "trim-folders") {
                    gpui::Role::CheckBox
                } else {
                    gpui::Role::Button
                })
                .when(id == "picker-local", |v| {
                    v.aria_toggled(if self.picker_scope.local_visible {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                })
                .when(id == "source-details", |v| {
                    v.aria_expanded(self.show_source_details)
                })
                .when(id == "trim-folders", |v| {
                    v.aria_toggled(if self.prefs.remove_empty_folders {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                })
                .aria_label(label)
                .when(id == "dup-tools", |v| v.aria_expanded(self.selection_tools))
                .track_focus(&self.controls[id])
                .focus_visible(|s| s.border_2().border_color(rgb(palette.accent)))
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
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .flex_shrink_0()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .min_h(px(pages::BUTTON_HEIGHT))
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(panel))
                .border_1()
                .border_color(rgb(border))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(palette.tint)))
                .active(|s| s.opacity(0.76))
                .when(
                    nav || matches!(id, "sample" | "list-all" | "list-none" | "end-review"),
                    |v| {
                        v.border_color(gpui::rgba(0))
                            .bg(gpui::rgba(0))
                            .justify_start()
                            .hover(|s| s.bg(rgb(palette.tint)))
                    },
                )
                .when(primary, |v| {
                    v.bg(rgb(palette.accent))
                        .text_color(rgb(palette.on_accent))
                        .border_color(rgb(palette.accent))
                        .hover(|s| s.bg(rgb(palette.accent)).opacity(0.88))
                })
                .when_some(icon.filter(|_| home_detail.is_none()), |v, name| {
                    v.child(pages::symbol(
                        name,
                        if primary {
                            palette.on_accent
                        } else {
                            palette.accent
                        },
                    ))
                })
                .when(id == "cleanup-plan" || id == "remove", |v| {
                    v.text_color(rgb(palette.danger))
                })
                .when(home_detail.is_none(), |v| v.child(div().child(label)))
                .when_some(home_detail, |v, detail| {
                    v.aria_description(detail)
                        .justify_start()
                        .min_h(px(68.))
                        .gap_3()
                        .px_4()
                        .py_3()
                        .rounded_none()
                        .border_color(gpui::rgba(0))
                        .hover(|s| s.bg(rgb(palette.header)))
                        .child(
                            div()
                                .size(px(26.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(pages::symbol(id, palette.accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .whitespace_normal()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(muted))
                                        .font_weight(gpui::FontWeight::NORMAL)
                                        .child(detail),
                                ),
                        )
                        .child(pages::symbol("next", muted))
                })
        };
        // Keep navigation outside every scrollable page and chooser.
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let picker_open = self.browser_picker.is_some() || self.folder_chooser.is_some();
        let review = !picker_open && self.nav.current == Page::Review;
        let frame = |title: &'static str, content: gpui::Div| {
            let header = div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(rgb(palette.line))
                .bg(rgb(panel))
                .child(button("home", t("首页", "Home")))
                .when(!review || self.show_duplicates, |h| {
                    h.child(button("back", t("返回", "Back")))
                })
                .child(
                    div()
                        .ml_2()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .when(!picker_open && self.nav.current == Page::Cleanup, |h| {
                    h.child(button("chrome-helper", t("安装扩展", "Install extension")))
                })
                .when(!picker_open && self.nav.current == Page::Export, |h| {
                    let total = self.doc.as_ref().map_or(0, |d| d.items.len());
                    let removed = self.marked_removals;
                    let kept = total.saturating_sub(removed);
                    let summary = if self.prefs.language.prefers_chinese() {
                        format!("导出 {kept} / {total} 条　·　排除 {removed} 条")
                    } else {
                        format!("{kept} of {total} to export  ·  {removed} excluded")
                    };
                    h.child(
                        div()
                            .id("export-summary")
                            .min_w_0()
                            .truncate()
                            .role(gpui::Role::Status)
                            .aria_label(summary.clone())
                            .text_sm()
                            .text_color(rgb(muted))
                            .child(summary),
                    )
                });
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(bg))
                .text_color(rgb(ink))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .child(content),
                )
        };
        if let Some(chooser) = &self.folder_chooser {
            return frame(
                t("选择书签文件夹", "Choose a bookmark folder"),
                self.render_folder_chooser(chooser, palette, cx),
            );
        }
        if let Some(picker) = &self.browser_picker {
            let lang = self.prefs.language;
            let t = |zh, en| copy::tr(lang, zh, en);
            if self.busy && self.import_cancellation.is_some() {
                return frame(
                    t("准备导入", "Preparing import"),
                    div()
                        .size_full()
                        .p_6()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(self.feedback(palette))
                        .child(
                            div()
                                .flex()
                                .child(button("cancel", t("取消读取", "Cancel reading"))),
                        ),
                );
            }
            let choose_files = || {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button("picker-files", t("选择文件…", "Choose files…")))
                    .child(button(
                        "picker-folders",
                        t("选择文件夹…", "Choose folders…"),
                    ))
                    .when(!self.manual_files.is_empty(), |v| {
                        v.child(button(
                            "picker-clear-files",
                            t("清空候选清单", "Clear file list"),
                        ))
                    })
            };
            let finish =
                |ready: bool| {
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .when(!self.busy, |v| {
                            v.when_else(
                                ready,
                                |v| {
                                    if self.nav.current == Page::Restore {
                                        v.child(button(
                                            "picker-new",
                                            t("核对并恢复", "Verify and restore"),
                                        ))
                                    } else if self.doc.is_some() && !self.is_sample {
                                        v.child(button(
                                            "picker-import",
                                            t("追加到当前审阅", "Append to current review"),
                                        ))
                                        .child(button(
                                            "picker-new",
                                            t("开始新一轮…", "Start a new review…"),
                                        ))
                                    } else {
                                        v.child(button(
                                            "picker-import",
                                            t("导入并开始审阅", "Import and review"),
                                        ))
                                    }
                                },
                                |v| {
                                    v.child(div().text_color(rgb(muted)).child(t(
                                        "先选择要导入的来源",
                                        "Choose a source to continue",
                                    )))
                                },
                            )
                        })
                };
            if self.files_only_picker {
                let n = self.manual_files.len();
                let count = if lang.prefers_chinese() {
                    format!("待导入文件 · {n}")
                } else {
                    format!("Files to import · {n}")
                };
                return frame(t("从文件或文件夹导入","Import files or folders"),div().size_full().flex().justify_center().child(div().id("file-import-page").size_full().max_w(px(pages::SHEET_WIDTH)).overflow_y_scroll().p_6().flex().flex_col().gap_3()
                    .when_else(self.nav.current==Page::Restore,|v|v.child(self.restore_hint(palette)),|v|v.child(div().text_sm().text_color(rgb(muted)).child(t("选择浏览器导出的 .html 或 .htm。选文件夹时也会查找子文件夹，先列出候选文件，不读取浏览器资料。","Choose .html or .htm bookmark exports. Folders include subfolders. Preview the files first; no browser profiles are read."))))
                    .child(div().flex().flex_col().gap_4().p_5().bg(rgb(panel)).border_1().border_color(rgb(border)).rounded_xl().child(choose_files()).child(div().id("file-preview-count").role(gpui::Role::Label).aria_label(count.clone()).font_weight(gpui::FontWeight::SEMIBOLD).child(count))
                        .when(n>0,|v|v.child(self.manual_file_list(palette,cx))))
                    .child(self.feedback(palette))
                    .when(self.doc.is_some() && !self.is_sample && self.nav.current!=Page::Restore,|v|v.child(div().text_sm().text_color(rgb(muted)).child(t("追加会保留现有书签和审阅标记；新一轮只使用这次选中的来源。两种方式都不会改写原文件。","Append keeps your existing bookmarks and decisions. A new review uses only this selection. Neither changes your files."))))
                    .child(finish(n>0))));
            }
            let chosen = picker
                .iter()
                .map(|(_, b, l)| usize::from(*b) + usize::from(*l))
                .sum::<usize>();
            let summary = if lang.prefers_chinese() {
                format!(
                    "已确认安装 {} 个 · 已显示仅本地来源 {} 个 · 已勾选 {chosen} 项（尚未导入）",
                    self.picker_scope.installed,
                    picker.len() - self.picker_scope.installed
                )
            } else {
                format!(
                    "{} installed · {} local-only shown · {chosen} collections selected (not imported yet)",
                    self.picker_scope.installed, picker.len()-self.picker_scope.installed
                )
            };
            return frame(copy::text(lang,"Choose browser sources"),div().size_full()
                .capture_any_mouse_down(cx.listener(|this, _, _, _| { this.drag = None; this.suppress_drag_click = false; }))
                .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                .p_5().flex().flex_col().gap_3().bg(rgb(bg)).text_color(rgb(ink))
                .child(div().id("picker-summary").role(gpui::Role::Label).aria_label(summary.clone()).child(summary))
                .when_else(self.nav.current==Page::Restore,|v|v.child(self.restore_hint(palette)),|v|v.child(copy::tr(lang, "点选或拖选浏览器收藏夹和阅读列表，也可添加本地书签文件。确认导入后才读取书签内容。", "Pick browser bookmarks and reading lists, or add local bookmark files. Contents are read only when you import.")))
                .child(div().flex().flex_wrap().gap_2().child(button("picker-local", if self.picker_scope.local_visible {copy::tr(lang,"☑  显示仅有本地数据的来源","☑  Show local-only sources")} else {copy::tr(lang,"☐  显示仅有本地数据的来源","☐  Show local-only sources")}))
                    .child(choose_files()))
                .when(!self.manual_files.is_empty(),|v|v.child(self.manual_file_list(palette,cx)))
                .when(!self.message.is_empty(),|v|v.child(self.feedback(palette)))
                .when(self.busy, |v|v.child(copy::tr(lang,"正在查找本地收藏夹和阅读列表…","Looking for local bookmark and reading-list stores…")))
                .when(!self.picker_scope.local_visible && self.browser_picker_issues.len()>self.picker_scope.base_issues,|v|v.child(copy::tr(lang,"未能完成本地资料查找。可再次勾选重试，或继续导入已安装来源。","Local discovery did not finish. Select the option to retry, or continue with the installed sources.")))
                .when(self.picker_scope.local_visible && picker.len()==self.picker_scope.installed,|v|v.child(copy::tr(lang,"在可检查的位置没有找到额外的本地资料。","No additional local stores found in accessible locations.")))
                .child(div().flex().items_center().flex_wrap().gap_2().child(button("picker-all", copy::tr(lang, "全选", "Select all"))).child(button("picker-none", copy::tr(lang, "全不选", "Select none"))).child(button("picker-bookmarks", copy::tr(lang, "仅收藏夹", "Bookmarks only"))).child(button("picker-reading", copy::tr(lang, "仅阅读列表", "Reading lists only"))))
                .when(!self.browser_picker_issues.is_empty(), |v| v.child(div().text_sm().text_color(rgb(muted)).child(format!("{}: {}", copy::tr(lang, "未能检查的位置", "Locations unavailable"), self.browser_picker_issues.len()))))
                .when(picker.is_empty(), |v| v.child(copy::tr(lang, "没有发现已安装且有本地资料的受支持浏览器。可勾选上方选项查找遗留资料，或返回打开 HTML。", "No supported installed browser with local storage was found. Try local-only sources above, or go back and open an HTML export.")))
                .child(div().id("browser-catalog").track_scroll(&self.picker_scroll).flex_1().min_h_0().overflow_y_scroll().children(picker.iter().enumerate().map(|(i, row)| {
                    let (install, bookmarks, reading) = row;
                    let toggle = |col: usize, state: source_selection::State, label: &'static str| {
                        let weak = cx.entity().downgrade();
                        let label = copy::text(lang, label);
                        let (toggled, mark, status) = match state {
                            source_selection::State::On => (gpui::Toggled::True, "☑", copy::tr(lang, "已选择", "selected")),
                            source_selection::State::Off => (gpui::Toggled::False, "☐", copy::tr(lang, "未选择", "not selected")),
                            source_selection::State::Mixed => (gpui::Toggled::Mixed, "▣", copy::tr(lang, "部分选择", "partially selected")),
                        };
                        div().id(("picker-collection", i*3+col)).role(gpui::Role::CheckBox).aria_toggled(toggled)
                            .aria_label(format!("{} · {label} · {status}", install.name))
                            .track_focus(&self.browser_picker_focus[i*3+col]).focus_visible(|s| s.border_2().border_color(rgb(palette.accent)))
                            .rounded_md().border_1().px_3().py_2().cursor_pointer().border_color(rgb(if state != source_selection::State::Off {palette.accent} else {border}))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, _| this.begin_drag(Some(col), i, state != source_selection::State::On)))
                            .on_click(cx.listener(move |this, _, _, cx| { if !this.suppress_drag_click { this.toggle_collection(i,col,cx); } }))
                            .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, _, cx| {
                                if matches!(e.keystroke.key.as_str(), "space"|"enter") && !e.keystroke.modifiers.modified() { this.toggle_collection(i,col,cx); cx.stop_propagation(); }
                            }))
                            .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| { let _ = weak.update(cx, |this,cx| this.toggle_collection(i,col,cx)); })
                            .when_else(col == 2, |v| {
                                let v = match browser_marks::asset_path(&install.name) {
                                    Some(path) => v.child(img(path).size(px(32.))),
                                    None => v.child(install.name.chars().next().unwrap_or('•').to_string()),
                                };
                                v.flex().gap_2().items_center().child(format!("{mark} {status}"))
                            }, |v| v.child(format!("{mark}  {label}")))
                    };
                    div().id(("picker-row", i)).w_full().flex().items_center().gap_3().p_3()
                        .bg(rgb(if *bookmarks || *reading { palette.tint } else { panel })).border_b_1().border_color(rgb(border))
                        .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| { if e.dragging() { this.sweep_picker(i, cx); } }))
                        .on_mouse_up(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| this.sweep_picker(i, cx)))
                        .child(toggle(2, source_selection::state(row), copy::tr(lang, "所有可用来源", "All available collections")))
                        .child(div().id(("browser-name", i)).flex_1().min_w_0().flex().flex_col().cursor_pointer()
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener({ let select = source_selection::state(row) != source_selection::State::On; move |this, _, _, _| this.begin_drag(Some(2), i, select) }))
                            .on_click(cx.listener(move |this, _, _, cx| { if !this.suppress_drag_click { this.toggle_collection(i, 2, cx); } }))
                            .child(format!("{}  ·  {}",install.name, if i<self.picker_scope.installed {copy::tr(lang,"已安装","Installed")} else {copy::tr(lang,"仅本地数据（未确认安装）","Local data only (installation unconfirmed)")}))
                            .child({let names=match self.picker_scope.profiles.get(i) {
                                Some(installed_sources::Profiles::Named(names)) if !names.is_empty()=>format!("{}{}",copy::tr(lang,"发现的用户配置：","Detected profiles: "),names.join(" · ")),
                                Some(installed_sources::Profiles::SharedSafari)=>copy::tr(lang,"Safari 共享资料库；不推断个人配置","Shared Safari store; personal profiles not attributed").into(),
                                Some(installed_sources::Profiles::Named(_))=>copy::tr(lang,"未发现可读的用户配置","No profile store found").into(),
                                _=>copy::tr(lang,"用户配置暂无法核实","Profiles could not be verified").into(),
                            };div().id(("profile-preview",i)).role(gpui::Role::Label).aria_label(names.clone()).text_sm().child(names)})
                            .child(div().truncate().text_xs().text_color(rgb(muted)).child(install.root_path.to_string_lossy().into_owned())))
                        .child(toggle(0, if *bookmarks { source_selection::State::On } else { source_selection::State::Off }, "Bookmarks"))
                        .when_else(!matches!(install.kind, crate::data_types::models::BrowserKind::Firefox(_)), |v| v.child(toggle(1, if *reading { source_selection::State::On } else { source_selection::State::Off }, "Reading list")), |v| v.child(div().text_sm().text_color(rgb(muted)).child(copy::tr(lang, "阅读列表不支持", "Reading list unsupported"))))
                })))
                .child(finish(chosen > 0 || !self.manual_files.is_empty())));
        }
        if self.nav.current != Page::Review {
            let content = if self.nav.current == Page::Settings {
                self.settings_page(palette, &button)
            } else if self.nav.current == Page::Manual {
                self.manual_page(palette, &button, cx)
            } else if self.nav.current == Page::Restore {
                self.restore_page(palette, &button)
            } else if self.nav.current == Page::Cleanup {
                self.cleanup_page(palette, &button, cx)
            } else if self.nav.current == Page::Export {
                self.export_page(
                    palette,
                    &button,
                    window.viewport_size().width < px(900.),
                    cx,
                )
            } else {
                self.landing(palette, &button, window.viewport_size().width < px(815.))
            };
            return match self.nav.current {
                Page::Cleanup => frame(t("迁移与原件清理", "Move bookmarks"), content),
                Page::Manual => frame(t("手动清理清单", "Manual checklist"), content),
                Page::Settings => frame(t("设置", "Settings"), content),
                Page::Export => frame(t("预览与导出", "Preview & export"), content),
                Page::Restore => frame(t("恢复上次审阅", "Restore review"), content),
                _ => div()
                    .size_full()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .child(content),
            };
        }
        let count = self.doc.as_ref().map_or(0, |d| d.items.len());
        let visible = self.visible_count();
        let selected = self.selected.len();
        let removed = self.marked_removals;
        let kept = self.decisions.len() - removed;
        let summary = if self.prefs.language.prefers_chinese() {
            format!(
                "共 {count} 条书签 · 当前勾选 {selected}/{visible} · 标记保留 {kept} · 标记移除 {removed}"
            )
        } else {
            format!(
                "{count} bookmarks · {selected}/{visible} picked · {kept} marked to keep · {removed} marked to remove"
            )
        };
        let summary = if self.show_duplicates {
            let groups = self.duplicates.groups;
            let extra = self.duplicates.copies();
            if self.prefs.language.prefers_chinese() {
                format!("{groups} 组 · {extra} 条额外副本　｜　{summary}")
            } else {
                format!("{groups} groups · {extra} extra copies   |   {summary}")
            }
        } else {
            summary
        };
        let list_has_focus = self.list_focus.is_focused(window);
        let narrow = window.viewport_size().width < px(1000.);
        let rows = uniform_list(
            "bookmark-list",
            self.visible_count(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let item = this.doc.as_ref()?.items.get(this.document_index(index)?)?;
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
                        let group = this
                            .show_duplicates
                            .then(|| this.duplicates.row_info[index]);
                        let group_label = group.map(|row| {
                            if this.prefs.language.prefers_chinese() {
                                format!("第 {} 组", row.group)
                            } else {
                                format!("Group {}", row.group)
                            }
                        });
                        let folder = if item.path.is_empty() {
                            copy::tr(this.prefs.language, "根目录", "Root").to_owned()
                        } else {
                            item.path.join(" / ")
                        };
                        let url = &item.url;
                        let health = health_label(item, chrono::Utc::now());
                        let signal = match health {
                            "Live" | "Recovered" => palette.success,
                            "Confirmed dead" => palette.danger,
                            "Untested" => muted,
                            _ => palette.caution,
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
                        let row = div()
                            .id(("row", id))
                            .role(gpui::Role::CheckBox)
                            .aria_description(if let Some(g) = group {
                                format!(
                                    "{} · {} / {} · {folder} · {url}",
                                    group_label.as_deref().unwrap_or_default(),
                                    g.ordinal,
                                    g.size
                                )
                            } else {
                                format!("{}   {}", item.path.join(" / "), item.url)
                            })
                            .aria_toggled(if selected {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .aria_position_in_set(index + 1)
                            .aria_size_of_set(visible)
                            .when(list_has_focus && index == this.cursor, |v| {
                                v.aria_active_descendant()
                            })
                            .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.toggle_row(index, id, false, window, cx)
                                });
                            })
                            .aria_label(format!(
                                "{title}, {verdict}, {state}, {observed}{attribution}, {}",
                                copy::text(
                                    this.prefs.language,
                                    if selected { "selected" } else { "not selected" }
                                )
                            ))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .text_sm()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .when(group.is_some_and(|g| g.ordinal == 1), |row| {
                                row.border_t_2()
                            })
                            .border_color(rgb(if list_has_focus && index == this.cursor {
                                palette.accent
                            } else {
                                palette.line
                            }))
                            .bg(rgb(if selected {
                                palette.tint
                            } else if group.is_some_and(|g| g.group % 2 == 0) {
                                palette.header
                            } else {
                                panel
                            }))
                            .when(!selected, |v| v.hover(|s| s.bg(rgb(palette.header))))
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                    if !event.modifiers.shift {
                                        this.begin_drag(None, index, !this.selected.contains(&id));
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |this, event: &gpui::MouseMoveEvent, window, cx| {
                                    if event.dragging() {
                                        this.sweep_bookmarks(index, window, cx);
                                    }
                                },
                            ))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.sweep_bookmarks(index, window, cx)
                                }),
                            )
                            .on_click(cx.listener(
                                move |this, click: &gpui::ClickEvent, window, cx| {
                                    if this.suppress_drag_click {
                                        return;
                                    }
                                    this.toggle_row(index, id, click.modifiers().shift, window, cx);
                                },
                            ))
                            .when_some(group, |v, g| {
                                v.child(
                                    div()
                                        .w(px(52.))
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(rgb(muted))
                                        .child(if g.ordinal == 1 {
                                            group_label.unwrap_or_default()
                                        } else {
                                            format!("· {}/{}", g.ordinal, g.size)
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .size(px(pages::MARK_SIZE))
                                    .flex_shrink_0()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(rgb(if selected {
                                        palette.accent
                                    } else {
                                        muted
                                    }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(selected, |v| {
                                        v.bg(rgb(palette.accent))
                                            .child(pages::symbol("tick", palette.on_accent))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .truncate()
                                            .child(title),
                                    )
                                    .child(
                                        div().text_xs().text_color(rgb(muted)).truncate().child(
                                            if narrow { folder.clone() } else { url.clone() },
                                        ),
                                    ),
                            )
                            .when(!narrow, |v| {
                                v.child(
                                    div()
                                        .w(px(146.))
                                        .flex_shrink_0()
                                        .truncate()
                                        .text_color(rgb(muted))
                                        .child(folder),
                                )
                            })
                            .child(
                                div()
                                    .w(px(pages::HEALTH_WIDTH))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div().size(px(7.)).rounded_full().bg(rgb(signal)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_color(rgb(signal))
                                                    .child(verdict),
                                            ),
                                    )
                                    .when(
                                        item.last_checked_at.is_some() || !attribution.is_empty(),
                                        |v| {
                                            v.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(muted))
                                                    .truncate()
                                                    .child(if attribution.is_empty() {
                                                        observed
                                                    } else {
                                                        format!(
                                                            "{} · {observed}",
                                                            attribution
                                                                .trim_start_matches([' ', '·'])
                                                        )
                                                    }),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(pages::DECISION_WIDTH))
                                    .flex_shrink_0()
                                    .text_color(rgb(match this.decisions.get(&id) {
                                        Some(Decision::Keep) => palette.success,
                                        Some(Decision::Remove) => palette.danger,
                                        None => muted,
                                    }))
                                    .child(state),
                            );
                        let weak = cx.entity().downgrade();
                        Some(
                            div()
                                .flex()
                                .w_full()
                                .h(px(
                                    if this.prefs.density
                                        == crate::native_preferences::DisplayDensity::Compact
                                    {
                                        38.
                                    } else {
                                        50.
                                    },
                                ))
                                .items_center()
                                .child(row)
                                .when_some(group, |v, g| {
                                    let lang = this.prefs.language;
                                    let name = if lang.prefers_chinese() {
                                        format!("第 {} 组只留这份：{}", g.group, item.title)
                                    } else {
                                        format!(
                                            "Keep only this copy in group {}: {}",
                                            g.group, item.title
                                        )
                                    };
                                    v.child(
                                        div()
                                            .id(("keep-this-copy", id))
                                            .role(gpui::Role::Button)
                                            .aria_label(name)
                                            .w(px(94.))
                                            .h_full()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_sm()
                                            .border_b_1()
                                            .border_color(rgb(border))
                                            .cursor_pointer()
                                            .text_color(rgb(palette.accent))
                                            .hover(|v| v.bg(rgb(palette.tint)))
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.preview_one_copy(index, w, cx)
                                            }))
                                            .on_a11y_action(
                                                gpui::AccessibleAction::Click,
                                                move |_, w, cx| {
                                                    let _ = weak.update(cx, |this, cx| {
                                                        this.preview_one_copy(index, w, cx)
                                                    });
                                                },
                                            )
                                            .child(copy::tr(lang, "只留这份…", "Keep this…")),
                                    )
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let feedback = copy::text(
            self.prefs.language,
            if self.message.is_empty() {
                "Import bookmarks or try the sample to begin."
            } else {
                &self.message
            },
        )
        .to_owned();
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let stat = |label: &'static str, number: usize, color| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .px_2()
                .child(div().flex_1().text_color(rgb(muted)).child(label))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(number.to_string()),
                )
        };
        frame(t("书签审阅","Bookmark review"),div().size_full()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| { this.drag = None; this.suppress_drag_click = false; }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .flex().bg(rgb(bg)).text_color(rgb(ink)).child(
            div().id("source-rail").w(px(if narrow {pages::RAIL_WIDTH - 28.}else{pages::RAIL_WIDTH})).flex_shrink_0().h_full().overflow_y_scroll().p_3().flex().flex_col().gap_2().border_r_1().border_color(rgb(border))
                .child(div().flex().gap_2().items_center().py_3()
                    .child(img(self.logo.clone()).size(px(pages::BRAND_SIZE/2.)).object_fit(gpui::ObjectFit::Contain))
                    .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).child("BomaklC")))
                .when(self.is_sample,|v|v.child(div().rounded_md().bg(rgb(palette.tint)).p_2().text_sm().text_color(rgb(palette.accent)).child(t("示例模式 · 返回首页即退出","Sample · Home ends this demo"))))
                .when(self.scan.is_none() || self.scan_finished, |v|v.child(button("files-only",t("导入书签…","Import…"))))
                .when(self.scan.is_none() || self.scan_finished, |v|v.child(button("restore-audit",t("恢复上次审阅…","Restore review…"))))
                .child(button("duplicates", if self.show_duplicates { "All bookmarks" } else { "Exact duplicates" }))
                .child(div().border_t_1().border_color(rgb(border)).my_2())
                .child(stat(t("全部书签","Bookmarks"),count,ink))
                .child(stat(t("重复分组","Groups"),self.duplicates.groups,palette.accent))
                .child(stat(t("标记保留","Keep"),kept,palette.success))
                .child(stat(t("标记移除","Remove"),removed,palette.danger))
                .child(div().border_t_1().border_color(rgb(border)).my_2())
                .child(stat(t("预计导出","To export"),count.saturating_sub(removed),ink))
                .when(self.import_cancellation.is_some(),|v|v.child(button("cancel","Cancel import")))
                .child(div().flex_1())
                .child(div().text_xs().px_2().text_color(rgb(muted)).child(t("拖动可批量勾选。只有标记移除的书签才会从副本中排除。","Drag to select. Only bookmarks marked for removal are excluded from the export.")))
                .child(button("settings",t("设置","Settings")))
        ).child(div().flex_1().min_w_0().h_full().p_4().flex().flex_col().gap_2().bg(rgb(panel))
            .child(div().flex().items_center().flex_wrap().gap_2()
                .child(div().text_2xl().font_weight(gpui::FontWeight::BOLD).child(if self.show_duplicates {t("精确查重","Duplicates")}else{t("全部书签","Bookmarks")}))
                .child(div().id("review-counts").role(gpui::Role::Status).aria_label(summary.clone()).text_sm().text_color(rgb(palette.accent)).child(if self.show_duplicates {if self.prefs.language.prefers_chinese() {format!("{} 组 · {} 条副本", self.duplicates.groups, self.duplicates.copies())} else {format!("{} groups · {} extra copies",self.duplicates.groups, self.duplicates.copies())}}else{count.to_string()}))
                .child(div().flex_1())
                .when(!self.undo.is_empty(), |bar| bar.child(button("undo", "Undo")))
                .when(!self.show_duplicates && self.scan.is_some(), |b| b.child(button("refresh", "Refresh check")))
                .when(!self.show_duplicates && (self.scan.is_none() || self.scan_finished),|b|b.child(button("check", "Check health")))
                .child(button("export",t("预览与导出","Preview & export"))))
            .when(self.show_duplicates, |view| view.child(div().flex().flex_wrap().items_center().gap_2()
                    .when(visible > 0, |bar| bar.child(button("dup-tools", if self.selection_tools { "Hide batch tools" } else { "Batch selection…" }))
                        .when(selected > 0, |b| b.child(button("dup-keep-only","Keep only the picked copy…"))))
                    .when_some(self.duplicates.row_info.get(self.cursor), |bar, g| bar
                        .when(g.group > 1, |b| b.child(button("dup-prev","Previous group")))
                        .when(g.group < self.duplicates.groups, |b| b.child(button("dup-next","Next group"))))))
            .when(self.show_duplicates && self.selection_tools && visible > 0, |v| v.child(div().bg(rgb(bg)).rounded_md().p_2().flex().flex_wrap().items_center().gap_1()
                .child(copy::tr(self.prefs.language,"每组勾选一条","Pick one per group"))
                .child(button("dup-first","First occurrence")).child(button("dup-random","Random copy"))
                .child(button("dup-short","Shortest folder path")).child(button("dup-long","Longest folder path")).child(button("dup-folder","From folder…"))
                .child(button("list-all","Select duplicate list")).child(button("list-none","Deselect all")).child(button("dup-invert","Invert selection"))))
            .child(div().flex().items_center().gap_1().flex_wrap()
                .when(!self.show_duplicates && visible>0,|bar|bar.child(button("list-all","Select all bookmarks"))
                    .when(selected>0,|bar|bar.child(button("list-none","Deselect all")))
                    .child(button("select-dead","Select confirmed dead")))
                .child(div().id("review-feedback").role(gpui::Role::Status).aria_label(feedback.clone()).flex_1().min_w_0().max_h(px(52.)).overflow_y_scroll().flex().gap_2().items_center().justify_end().when_some(busy_indicator, |row, indicator| row.child(indicator)).child(div().text_sm().text_color(rgb(muted)).child(feedback))))
            .when(self.doc.is_some(), |view| view.child(div().id("review-selection-list").role(gpui::Role::List)
                .aria_label(copy::text(self.prefs.language, "Bookmark selection"))
                .track_focus(&self.list_focus).focus_visible(|s| s.border_2().border_color(rgb(palette.accent)))
                .flex().flex_col().flex_1().min_h_0().rounded_lg().overflow_hidden().border_1().border_color(rgb(palette.line)).bg(rgb(panel))
                .when(visible > 0, |v| v.child(div().flex().items_center().flex_shrink_0().h(px(30.)).bg(rgb(palette.header)).text_xs().text_color(rgb(ink))
                    .child(div().flex_1().min_w_0().px_2().flex().gap_3().items_center()
                        .when(self.show_duplicates, |v| v.child(div().w(px(52.)).child(copy::tr(self.prefs.language,"组","Group"))))
                        .child(div().w(px(pages::MARK_SIZE))).child(div().flex_1().min_w_0().child(copy::tr(self.prefs.language,if narrow {"书签 / 文件夹"} else {"书签 / 网址"},if narrow {"Bookmark / Folder"} else {"Bookmark / URL"})))
                        .when(!narrow,|v|v.child(div().w(px(146.)).child(copy::tr(self.prefs.language,"文件夹","Folder"))))
                        .child(div().w(px(pages::HEALTH_WIDTH)).child(copy::tr(self.prefs.language,"健康状态","Health")))
                        .child(div().w(px(pages::DECISION_WIDTH)).child(copy::tr(self.prefs.language,"导出决定","Decision"))))
                    .when(self.show_duplicates,|v|v.child(div().w(px(94.)).flex().justify_center().child(copy::tr(self.prefs.language,"本组操作","This group"))))))
                .child(rows)))
            .when(visible > 0, |v| v.child(div().min_h(px(42.)).flex_shrink_0().flex().items_center().gap_2()
                .when(selected > 0, |bar| bar.child(div().text_sm().text_color(rgb(muted)).child(if self.prefs.language.prefers_chinese() {format!("已勾选 {selected} 条")} else {format!("{selected} picked")}))
                    .child(button("keep", "Keep selected")).child(button("remove", "Remove selected")))
                .when_some(self.doc.as_ref().and_then(|doc| doc.items.get(self.document_index(self.cursor)?)), |bar, item| {
                    let folder = if item.path.is_empty() {copy::tr(self.prefs.language,"根目录","Root").into()} else {item.path.join(" / ")};
                    let detail = format!("{}  {}  ·  {}  ·  {}",copy::tr(self.prefs.language,"正在查看：","Viewing:"),folder,item.title,item.url);
                    bar.child(div().id("detail-strip").role(gpui::Role::Status).aria_label(detail.clone()).flex_1().min_w_0().overflow_x_scroll().whitespace_nowrap().text_sm().text_color(rgb(muted)).child(detail))
                })))
            .when(self.decisions==self.last_exported && self.export_receipt.is_some(), |v|v.child(self.cleanup_bar(&button,palette).child(button("manual",t("手动清理清单","Manual checklist")))))
            .when(!self.source_details.is_empty(), |view| {
                let lang = self.prefs.language;
                let n=self.source_profiles.len();
                let names=self.source_profiles.iter().take(3).map(String::as_str).collect::<Vec<_>>().join("、");
                let more=if n>3 {format!("  +{}",n-3)} else {String::new()};
                let profiles=if lang.prefers_chinese(){format!("已核实有条目导入的用户配置：{n} 个　{names}{more}")}else{format!("Verified profiles contributing items: {n}   {names}{more}")};
                let summary=match copy::file_receipt(lang.prefers_chinese(),&self.source_details){Some(files) if n>0=>format!("{files} · {profiles}"),Some(files)=>files,None=>profiles};
                let shared=self.source_details.iter().filter(|r|r.is_shared_safari_store() && r.state==native_sources::SourceState::Imported).map(|r|r.browser.as_str()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", ");
                view.child(div().flex().gap_2().items_center().child(div().id("imported-profile-count").role(gpui::Role::Status).aria_label(summary.clone()).flex_1().min_w_0().truncate().child(summary))
                    .child(button("source-details",if self.show_source_details {copy::tr(lang,"收起来源明细","Hide import details")} else {copy::tr(lang,"查看来源明细","Show import details")})))
                    .when(!shared.is_empty(),|v|{let line=format!("{shared} · {}",copy::tr(lang,"已导入共享资料库；未归属到个人配置。","Shared store imported; no personal profile attributed."));v.child(div().id("shared-store-summary").role(gpui::Role::Label).aria_label(line.clone()).text_sm().child(line))})
                    .when(!self.local_selections.is_empty(),|v|{let line=format!("{}{}",copy::tr(lang,"勾选的仅本地来源：","Selected local-only sources: "),self.local_selections.join(", "));v.child(div().id("local-store-summary").role(gpui::Role::Label).aria_label(line.clone()).text_sm().child(line))})
            })
            .when(self.show_source_details && !self.source_details.is_empty(), |view| view.child(div().id("sources").role(gpui::Role::List).max_h(px(160.)).overflow_y_scroll().text_sm().text_color(rgb(muted)).children(self.source_details.iter().enumerate().map(|(idx, source)| {
                let zh = self.prefs.language.prefers_chinese();
                let profile = if source.is_shared_safari_store() { copy::tr(self.prefs.language,"共享资料库","Shared store") } else {source.profile.as_str()};
                let line = format!("{} · {} · {} · {} · {} · {}", source.browser, profile, copy::collection_label(zh, &source.collection), copy::source_label(zh, source.state), source.count.map(|n| n.to_string()).unwrap_or_else(|| "—".into()), source.detail);
                div().id(("source-line", idx)).role(gpui::Role::ListItem).aria_label(line.clone()).flex().gap_2().items_center().when_some(browser_marks::asset_path(&source.browser), |row, path| row.child(img(path).size(px(18.)))).child(line)
            }))))))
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
            let opening = cx.open_window(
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
            );
            cx.spawn(async move |cx| {
                let result = opening.await;
                cx.update(move |cx| match result {
                    Ok(_) => cx.activate(true),
                    Err(error) => {
                        *launch_error.borrow_mut() =
                            Some(format!("Could not open bookmark workspace: {error:#}"));
                        cx.quit();
                    }
                });
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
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
    fn review_text_stays_readable_on_default_hover_and_selected_surfaces() {
        fn luminance(rgb: u32) -> f64 {
            let channel = |shift: u32| {
                let c = f64::from((rgb >> shift) & 255) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        let check = |fg, bg| {
            let (a, b) = (luminance(fg), luminance(bg));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "{fg:06x} on {bg:06x}: {ratio:.2}");
        };
        for p in [Palette::new(false), Palette::new(true)] {
            check(p.on_accent, p.accent);
            for bg in [p.bg, p.panel, p.header, p.tint] {
                for fg in [p.ink, p.muted, p.accent, p.danger, p.success, p.caution] {
                    check(fg, bg);
                }
            }
        }
    }

    #[test]
    fn keep_first_rule_marks_only_later_occurrences_for_removal() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("bookmarks.html");
        std::fs::write(&input, "<DL><DT><A HREF='https://example.test/'>first</A><DT><A HREF='https://example.test/'>second</A><DT><A HREF='https://example.test/other'>other</A></DL>").unwrap();
        let doc = ReviewDocument::load(&input, None, None).unwrap();
        assert_eq!(
            {
                let mut marked = BTreeMap::new();
                let duplicates = duplicates::ExactDuplicates::find(&doc);
                duplicates
                    .keep_only_plan(
                        &doc,
                        &duplicates.choose(&doc, &duplicates::DuplicateRule::First),
                        &marked,
                    )
                    .apply(&mut marked);
                marked
            },
            BTreeMap::from([(0, Decision::Keep), (1, Decision::Remove)])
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

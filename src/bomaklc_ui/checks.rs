//! Pick an existing batch without navigating the hidden app data directory.
use super::*;
use gpui::{Div, Stateful};

// Loading an old batch is read-only. Incomplete attempts have a reusable
// input, but their partial database is never shown as verified evidence.
fn read_saved(handle: &ScanHandle) -> anyhow::Result<(ReviewDocument, bool)> {
    anyhow::ensure!(!native_scan::is_demo_copy(&handle.input()), "Offline demo");
    let status = handle.status()?;
    let verified = status.exit_code == Some(0);
    if verified {
        handle.verify_complete()?;
    } else if status.exit_code.is_some() {
        handle.verify_input()?;
    } else {
        anyhow::ensure!(
            handle.directory.join("launch-request.json").is_file()
                || handle.directory.join("run-manifest.json").is_file(),
            "Missing launch record"
        );
    }
    let db = handle.db();
    let report = handle.report();
    let doc = ReviewDocument::load(
        &handle.input(),
        (verified && db.is_file()).then_some(db.as_path()),
        report.is_file().then_some(report.as_path()),
    )?;
    Ok((doc, verified))
}

impl Workspace {
    pub(super) fn load_previous(&mut self, directory: PathBuf, cx: &mut Context<'_, Self>) {
        let handle = ScanHandle { directory };
        let page = self.nav.current;
        self.busy = true;
        self.message = copy::tr(
            self.prefs.language,
            "正在打开检测记录…",
            "Opening saved check…",
        )
        .into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (handle, result) = cx.background_spawn(async move {
                let result = read_saved(&handle);
                (handle, result)
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message.clear();
                if this.nav.current == page {
                    match result {
                        Ok((doc, verified)) => {
                            let sources = doc.coverage.as_ref()
                                .map(native_sources::rows_from_report)
                                .unwrap_or_default();
                            this.accept(doc, None, sources);
                            this.scan = Some(handle);
                            if verified {
                                this.health.phase = health_check::Phase::Verified;
                            } else {
                                this.watch_scan(cx);
                            }
                        }
                        Err(_) => {
                            this.diagnostics.record("scan.open_failed");
                            this.message = copy::tr(
                                this.prefs.language,
                                "无法核对检测记录。请选择包含 input.html 的完整检测文件夹，或重新导入书签。原审阅未更改。",
                                "Could not verify this check. Choose the original folder containing input.html or reimport your bookmarks. Review unchanged.",
                            ).into();
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn show_checks(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.message.clear();
        self.pending_check = None;
        self.recent_checks = native_scan::recent().unwrap_or_else(|_| {
            self.message = copy::tr(
                self.prefs.language,
                "无法读取本机记录。可手动选择检测文件夹。",
                "Could not read local history. Choose a check folder instead.",
            )
            .into();
            Vec::new()
        });
        self.navigate(Page::Checks, window, cx);
    }

    fn open_recent(&mut self, idx: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.nav.current != Page::Checks || self.busy || self.prompting {
            return;
        }
        let Some(batch) = self.recent_checks.get(idx) else {
            return;
        };
        self.pending_check = Some(batch.directory.clone());
        self.request_replace("previous", window, cx);
    }

    pub(super) fn checks_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
        cx: &Context<'_, Self>,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let entries = self.recent_checks.iter().enumerate().map(|(idx, batch)| {
            let (state, color) = match &batch.status {
                Some(s) if s.exit_code == Some(0) && s.state == "completed" => {
                    (t("打开并核对结果", "Open to verify"), p.accent)
                }
                Some(s) if s.exit_code.is_some_and(|code| code != 0) => {
                    (t("未完成 · 可重试", "Incomplete · can retry"), p.danger)
                }
                Some(s) if s.state == "running" => {
                    (t("上次记录：运行中", "Last seen running"), p.accent)
                }
                _ => (t("状态待核对", "Check status"), p.caution),
            };
            let weak = cx.entity().downgrade();
            let title = format!("{} · {state}", batch.started);
            div()
                .id(("saved-check", idx))
                .role(gpui::Role::Button)
                .aria_label(title)
                .focusable()
                .tab_stop(true)
                .focus_visible(|v| v.border_color(rgb(p.accent)))
                .flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .rounded_lg()
                .p_4()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.line))
                .cursor_pointer()
                .hover(|v| v.bg(rgb(p.tint)))
                .child(pages::symbol("previous", color))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(batch.started.clone()),
                )
                .child(div().flex_1())
                .child(div().text_color(rgb(color)).text_sm().child(state))
                .child(pages::symbol("next", p.muted))
                .on_click(cx.listener(move |this, _, w, cx| this.open_recent(idx, w, cx)))
                .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, w, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space")
                        && !e.keystroke.modifiers.modified()
                    {
                        this.open_recent(idx, w, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| this.open_recent(idx, w, cx));
                })
        });
        let explanation = t(
            "打开记录只会读取本机副本。想重新检测，打开后点「重试检测」。",
            "Opening a saved check is offline. For an unfinished check, choose Retry check after opening it.",
        );
        let list = div()
            .w_full()
            .max_w(px(pages::SHEET_WIDTH))
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .child(
                div()
                    .text_2xl()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(t("最近的检测", "Recent checks")),
            )
            .child(div().text_sm().text_color(rgb(p.muted)).child(explanation))
            .child(self.feedback(p))
            .when(
                self.recent_checks.is_empty() && self.message.is_empty(),
                |v| {
                    let empty = t(
                        "还没有检测记录。导入书签后，点「检测链接」开始。",
                        "No checks yet. Import bookmarks and choose Check links.",
                    );
                    v.child(div().p_4().rounded_lg().bg(rgb(p.panel)).child(empty))
                },
            )
            .children(entries)
            .child(button(
                "choose-check",
                t("选择其他检测文件夹…", "Choose another check folder…"),
            ));
        div().size_full().child(
            div()
                .id("checks-scroll")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .justify_center()
                .child(list),
        )
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn retry_requires_intact_input_and_never_reads_partial_results() -> anyhow::Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let handle = ScanHandle {
        directory: dir.path().to_owned(),
    };
    fs::write(handle.input(), r#"<DL><A HREF="file:///one"></A></DL>"#)?;
    fs::write(
        handle.directory.join("process-exit.json"),
        r#"{"process_exit_code":1}"#,
    )?;
    fs::write(handle.db(), "not a complete database")?;
    assert!(read_saved(&handle).is_err());
    fs::write(
        handle.directory.join("run-manifest.json"),
        r#"{"input_sha256":"be61abb426c4452600cc0d6b4f415ce044fcb43f5ff029cec5296a5b3b132756"}"#,
    )?;
    let (doc, verified) = read_saved(&handle)?;
    assert!(!verified);
    assert_eq!(doc.items.len(), 1);
    assert_eq!(doc.items[0].verdict, "untested");
    fs::write(handle.input(), "<DL></DL>")?;
    assert!(read_saved(&handle).is_err());
    Ok(())
}

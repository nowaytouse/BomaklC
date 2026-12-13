//! Navigation changes the visible page, never the review document or its independent check.
use super::*;
use crate::native_preferences::DisplayDensity;
use gpui::{Div, Stateful};

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub bg: u32,
    pub panel: u32,
    pub ink: u32,
    pub muted: u32,
    pub border: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub tint: u32,
    pub danger: u32,
    pub success: u32,
    pub caution: u32,
    pub header: u32,
    pub line: u32,
}
impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x16161c,
                panel: 0x1f1f28,
                ink: 0xf2f1f8,
                muted: 0xb3b2c3,
                border: 0x41414f,
                accent: 0xbeb0ff,
                on_accent: 0x241945,
                tint: 0x383151,
                danger: 0xff9f9e,
                success: 0x77dbb2,
                caution: 0xf3c07c,
                header: 0x292933,
                line: 0x30303b,
            }
        } else {
            Self {
                bg: 0xf5f5f9,
                panel: 0xffffff,
                ink: 0x232234,
                muted: 0x58586b,
                border: 0xd5d4e0,
                accent: 0x5b42be,
                on_accent: 0xffffff,
                tint: 0xeeeaff,
                danger: 0xab2b41,
                success: 0x10684d,
                caution: 0x875109,
                header: 0xf1f1f7,
                line: 0xe7e7ef,
            }
        }
    }
}

pub(super) const SHEET_WIDTH: f32 = 720.;
const SETTINGS_WIDTH: f32 = 840.;
pub(super) const HEALTH_WIDTH: f32 = 144.;
pub(super) const DECISION_WIDTH: f32 = 86.;
pub(super) const MARK_SIZE: f32 = 18.;
pub(super) const BUTTON_HEIGHT: f32 = 32.;
pub(super) const BRAND_SIZE: f32 = 96.;
pub(super) const RAIL_WIDTH: f32 = 204.;

pub(super) fn symbol(path: &'static str, color: u32) -> impl IntoElement {
    gpui::svg()
        .path(path)
        .size(px(MARK_SIZE))
        .flex_shrink_0()
        .text_color(rgb(color))
}

// Small monochrome paths use the current palette through GPUI's SVG mask.
pub(super) fn icon_bytes(name: &str) -> Option<Vec<u8>> {
    let d = match name {
        "files-only" | "picker-folders" => "M3 6a2 2 0 0 1 2-2h5l3 3h6a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z M3 10h18",
        "import" => "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20 M2 12h20 M12 2C6 7 6 17 12 22C18 17 18 7 12 2",
        "previous" => "M3 11a9 9 0 1 1 2 7 M3 5v6h6 M12 7v5l4 2",
        "restore-audit" => "M6 3h13v18l-6.5-4L6 21v-4 M2 10h12M6 6l-4 4 4 4",
        "settings" => "M3 6h5m4 0h9M3 12h11m4 0h3M3 18h3m4 0h11 M8 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0M14 12a2 2 0 1 0 4 0 2 2 0 1 0-4 0M6 18a2 2 0 1 0 4 0 2 2 0 1 0-4 0",
        "home" => "M3 10l9-8 9 8v10H15v-7H9v7H3Z",
        "duplicates" => "M9 9h12v12H9Z M5 15H3V3h12v2",
        "review" | "cleanup" => "M5 3h14v18l-7-5-7 5Z",
        "manual"=>"M3 6l2 2 4-5M12 6h9M3 14l2 2 4-5M12 14h9M12 20h9",
        "export" => "M12 15V3m-5 5 5-5 5 5M4 14v6h16v-6",
        "check" => "M2 12h5l3-9 4 18 3-9h5",
        "next" => "M9 5l7 7-7 7",
        "back" => "M15 5l-7 7 7 7",
        "expanded" => "M5 9l7 7 7-7",
        "tick" => "M5 12l5 5 9-10",
        "picker-files" => "M5 2h9l5 5v15H5Z M14 2v6h5M9 13h6m-6 4h5",
        _ => return None,
    };
    Some(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" stroke="black" stroke-width="1.9" stroke-linejoin="round" stroke-linecap="round" fill="none"/></svg>"#).into_bytes())
}

impl Workspace {
    pub(super) fn navigate(
        &mut self,
        target: Page,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if target == Page::Review && self.doc.is_none() {
            return;
        }
        let leaving_restore = self.nav.current == Page::Restore && target != Page::Restore;
        self.nav.go(target);
        if target == Page::Settings {
            self.refresh_library();
        }
        if target == Page::Cleanup {
            self.watch_cleanup(cx);
        } else {
            self.cleanup_watch = None;
        }
        if target != Page::Restore {
            if leaving_restore {
                self.message.clear();
            }
            self.restore_selection = None;
        }
        if !matches!(target, Page::Export | Page::Restore) {
            let edits = std::mem::take(&mut self.preview.edits);
            self.preview = export::Preview::default();
            if self.restored_layout {
                self.preview.edits = edits;
            }
        }
        self.drag = None;
        if target == Page::Home {
            if self.is_sample {
                self.leave_review();
            }
            self.message.clear();
            self.read_scan_label();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn read_scan_label(&mut self) {
        let Some(scan) = &self.scan else { return };
        let l = self.prefs.language;
        let observed = scan.status();
        self.scan_fraction = observed.as_ref().ok().and_then(|s| {
            let (done, total) = (s.completed?, s.total?);
            if total == 0 || done > total {
                None
            } else {
                Some(done as f32 / total as f32)
            }
        });
        self.scan_finished = observed.as_ref().is_ok_and(|s| s.exit_code.is_some());
        self.scan_label = match observed {
            Ok(s) => {
                let phase = match s.phase.as_str() {
                    "site" => copy::tr(l, "站点", "Sites"),
                    "content" => copy::tr(l, "页面", "Pages"),
                    _ => copy::tr(l, "准备", "Preparing"),
                };
                let status = match (s.exit_code, s.state.as_str()) {
                    (Some(0), "completed") => {
                        copy::tr(l, "已退出，需核对结果", "Finished · verify results")
                    }
                    (Some(_), _) | (_, "failed" | "aborted") => {
                        copy::tr(l, "未正常完成", "Incomplete")
                    }
                    (_, "running") => copy::tr(l, "运行中", "Running"),
                    _ => copy::tr(l, "等待进程回执", "Awaiting process receipt"),
                };
                match (s.completed, s.total) {
                    (Some(n), Some(total)) => format!("{status}  ·  {phase}  {n} / {total}"),
                    _ => status.into(),
                }
            }
            Err(_) => copy::tr(
                l,
                "暂时无法读取状态；未重启检测",
                "Status unavailable; check was not restarted",
            )
            .into(),
        };
    }

    pub(super) fn feedback(&self, p: Palette) -> Div {
        let msg = copy::text(self.prefs.language, &self.message).to_owned();
        div().when(!msg.is_empty(), |v| {
            v.child(
                div()
                    .id("page-feedback")
                    .role(gpui::Role::Status)
                    .aria_label(msg.clone())
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child(msg),
            )
        })
    }

    pub(super) fn manual_file_list(&self, p: Palette, cx: &Context<'_, Self>) -> Div {
        let l = self.prefs.language;
        let count = self.manual_files.len();
        div().when(count > 0, |view| {
            view.child(
                uniform_list(
                    "pending-files",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let path = &this.manual_files[index];
                                let label = path.file_name().unwrap_or_default().to_string_lossy();
                                let parent = path.parent().unwrap_or(path).display().to_string();
                                let caption = if l.prefers_chinese() {
                                    format!("从候选清单排除：{label}")
                                } else {
                                    format!("Exclude from this import: {label}")
                                };
                                let weak = cx.entity().downgrade();
                                div()
                                    .id(("remove-file", index))
                                    .role(gpui::Role::Button)
                                    .aria_label(caption.clone())
                                    .aria_description(path.display().to_string())
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|s| s.border_1().border_color(rgb(p.accent)))
                                    .text_sm()
                                    .px_2()
                                    .h(px(36.))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.unpick_file(index, cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, e: &gpui::KeyDownEvent, _, cx| {
                                            if matches!(e.keystroke.key.as_str(), "enter" | "space")
                                            {
                                                this.unpick_file(index, cx);
                                                cx.stop_propagation()
                                            }
                                        },
                                    ))
                                    .on_a11y_action(
                                        gpui::AccessibleAction::Click,
                                        move |_, _, cx| {
                                            let _ = weak
                                                .update(cx, |this, cx| this.unpick_file(index, cx));
                                        },
                                    )
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .truncate()
                                            .child(label.into_owned()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(rgb(p.muted))
                                            .child(parent),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(rgb(p.accent))
                                            .child(copy::tr(l, "排除", "Exclude")),
                                    )
                            })
                            .collect()
                    }),
                )
                .h(px(36.
                    * count.min(if self.files_only_picker { 6 } else { 3 })
                        as f32))
                .w_full(),
            )
        })
    }
    fn unpick_file(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if !self.busy && !self.prompting && index < self.manual_files.len() {
            self.manual_files.remove(index);
            cx.notify()
        }
    }

    pub(super) fn open_cleanup_helper(&mut self, cx: &mut Context<'_, Self>) {
        let l = self.prefs.language;
        let result = (|| -> anyhow::Result<()> {
            let exe = std::env::current_exe()?;
            let helper = exe
                .parent()
                .and_then(std::path::Path::parent)
                .ok_or_else(|| anyhow::anyhow!("App bundle unavailable"))?
                .join("Resources/browser-helper");
            anyhow::ensure!(
                helper.join("manifest.json").is_file(),
                "Open the packaged BomaklC.app to use its bundled Chrome helper."
            );
            #[cfg(target_os = "macos")]
            anyhow::ensure!(
                std::process::Command::new("/usr/bin/open")
                    .arg(&helper)
                    .status()?
                    .success(),
                "Finder could not open the helper folder"
            );
            #[cfg(not(target_os = "macos"))]
            anyhow::bail!("The helper folder shortcut is available in the macOS app.");
            #[cfg(target_os = "macos")]
            Ok(())
        })();
        self.message=match result{ Ok(())=>copy::tr(l,"在目标浏览器的扩展管理页开启开发者模式，选择「加载已解压的扩展程序」，选中刚打开的整个文件夹。不要双击 HTML。","In the target profile’s Extensions page turn on Developer mode, choose Load unpacked and select this entire folder. Do not open the HTML directly.").into(),Err(e)=>format!("{e:#}")};
        cx.notify();
    }

    pub(super) fn save_cleanup_plan(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(audit) = self.export_receipt.as_ref().filter(|a| {
            a.removed_count > 0 && self.bound_input && self.last_exported == self.decisions
        }) else {
            return;
        };
        let Some(dir) = audit.output_path.parent() else {
            return;
        };
        let picker = cx.prompt_for_new_path(dir, Some("original-bookmarks-cleanup.json"));
        self.prompting = true;
        cx.spawn_in(window,async move|this,cx| {
            let choice=picker.await;
            let _=this.update_in(cx,|this,_,cx|{
                this.prompting=false;
                let result=(|| -> anyhow::Result<Option<usize>>{
                    let Some(path)=choice?? else{return Ok(None)};
                    let doc=this.doc.as_ref().ok_or_else(||anyhow::anyhow!("No review open"))?;
                    let audit=this.export_receipt.as_ref().ok_or_else(||anyhow::anyhow!("Export again before saving a plan"))?;
                    anyhow::ensure!(this.bound_input && this.decisions==this.last_exported,"Review changed; export again");
                    crate::source_cleanup::write_plan(doc,audit,&path).map(Some)
                })();
                match result{Ok(Some(n))=>this.message=if this.prefs.language.prefers_chinese(){format!("已保存 {n} 条原件清理候选。回到原 Chrome 助手核对与备份；此处没有删除。")}else{format!("Saved {n} candidates. Review and back them up in the original Chrome helper; nothing has been deleted.")},Ok(None)=>(),Err(e)=>this.message=format!("{}: {e:#}",copy::tr(this.prefs.language,"未保存清理清单","Cleanup plan not saved"))};
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn home_detail(&self, id: &str) -> Option<&'static str> {
        if self.nav.current != Page::Home || self.browser_picker.is_some() {
            return None;
        }
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        Some(match id {
            "restore-audit" => t(
                "从导出文件找回标记和目录规则",
                "Recover decisions and folders from an export",
            ),
            "previous" => t(
                "只看链接健康状态，不重新检测",
                "View link health without running a new check",
            ),
            "manual" => t(
                "按浏览器和用户批量打勾，自动记住进度",
                "Track progress by browser and profile",
            ),
            "cleanup" => t(
                "连接扩展，核对后移除原件",
                "Use the extension to remove originals",
            ),
            _ => return None,
        })
    }

    pub(super) fn landing<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
        compact: bool,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let current = self
            .doc
            .as_ref()
            .filter(|_| !self.is_sample)
            .map(|d| d.items.len());
        let can_import = self.scan.is_none() || self.scan_finished;
        let section = |title: &'static str, first: Stateful<Div>, second: Stateful<Div>| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(p.muted))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded_xl()
                        .border_1()
                        .border_color(rgb(p.line))
                        .bg(rgb(p.panel))
                        .overflow_hidden()
                        .child(first)
                        .child(div().ml(px(54.)).h(px(1.)).bg(rgb(p.line)))
                        .child(second),
                )
        };
        let brand = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .text_3xl()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("BomaklC"),
            )
            .child(div().text_color(rgb(p.muted)).whitespace_normal().child(t(
                "合并书签，找出重复和失效链接。",
                "Bring bookmarks together. Find duplicates and broken links.",
            )));
        let start = div()
            .flex()
            .flex_col()
            .gap_5()
            .when_else(compact, |v| v.w_full(), |v| v.w(px(280.)).flex_shrink_0())
            .child(
                div()
                    .flex()
                    .gap_3()
                    .when_else(compact, |v| v.items_center(), |v| v.flex_col())
                    .child(
                        img(self.logo.clone())
                            .size(px(if compact { 68. } else { BRAND_SIZE }))
                            .object_fit(gpui::ObjectFit::Contain)
                            .flex_shrink_0(),
                    )
                    .child(brand),
            )
            .when(can_import, |v| {
                v.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            button("import", t("从浏览器导入…", "Import from browsers…"))
                                .w_full()
                                .min_h(px(44.))
                                .text_base()
                                .rounded_lg(),
                        )
                        .child(
                            button(
                                "files-only",
                                t("导入文件或文件夹…", "Import files or folders…"),
                            )
                            .w_full()
                            .min_h(px(44.))
                            .text_base()
                            .rounded_lg(),
                        ),
                )
            })
            .when(!can_import, |v| {
                v.child(div().text_sm().text_color(rgb(p.muted)).child(t(
                    "检测完成后，可继续导入新来源。",
                    "Import more sources when the check ends.",
                )))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(button("settings", t("设置", "Settings")))
                    .when(current.is_none() && can_import, |v| {
                        v.child(button("sample", t("试用示例", "Try a sample")))
                    }),
            );
        let actions = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_5()
            .when_else(compact, |v| v.w_full(), |v| v.flex_1())
            .when_some(current, |v, n| {
                let title = if l.prefers_chinese() {
                    format!("当前审阅 · {n} 条书签")
                } else {
                    format!("Current review · {n} bookmarks")
                };
                let kept = n.saturating_sub(self.marked_removals);
                let status = if self.scan.is_some() {
                    self.scan_label.clone()
                } else if l.prefers_chinese() {
                    format!("预计保留 {kept} 条 · 排除 {} 条", self.marked_removals)
                } else {
                    format!("{kept} to keep · {} excluded", self.marked_removals)
                };
                v.child(
                    div()
                        .bg(rgb(p.tint))
                        .rounded_xl()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .id("home-review-title")
                                        .role(gpui::Role::Label)
                                        .aria_label(title.clone())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(button("end-review", t("关闭审阅", "Close review"))),
                        )
                        .child(
                            div()
                                .id("home-review-state")
                                .role(gpui::Role::Status)
                                .aria_label(status.clone())
                                .text_sm()
                                .text_color(rgb(p.muted))
                                .child(status),
                        )
                        .when_some(self.scan_fraction, |v, f| {
                            v.child(
                                div()
                                    .w_full()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(rgb(p.panel))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(f))
                                            .rounded_full()
                                            .bg(rgb(p.accent)),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_2()
                                .child(button("review", t("继续审阅", "Continue review")))
                                .child(button("export", t("预览与导出", "Preview & export")))
                                .when(self.scan.is_some(), |v| {
                                    v.child(button("refresh", t("更新检测状态", "Update status")))
                                }),
                        ),
                )
            })
            .when(current.is_none() && self.scan.is_some(), |v| {
                v.child(
                    div()
                        .bg(rgb(p.tint))
                        .rounded_xl()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(t("独立检测", "Background check"))
                        .child(div().text_sm().child(self.scan_label.clone()))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .flex_wrap()
                                .child(button("open-check", t("查看检测", "Open check")))
                                .child(button("refresh", t("更新检测状态", "Update status"))),
                        ),
                )
            })
            .when(can_import, |v| {
                v.child(section(
                    t("找回之前的工作", "Pick up where you left off"),
                    button("restore-audit", t("恢复上次审阅…", "Restore review…")),
                    button("previous", t("打开检测记录…", "Open saved check…")),
                ))
            })
            .child(section(
                t("导出后整理原件", "After export"),
                button("manual", t("手动清理清单", "Manual checklist")),
                button("cleanup", t("迁移与原件清理", "Move bookmarks")),
            ));
        div().size_full().child(
            div()
                .id("home-scroll")
                .size_full()
                .overflow_y_scroll()
                .bg(rgb(p.bg))
                .text_color(rgb(p.ink))
                .flex()
                .flex_col()
                .items_center()
                .p_6()
                .child(div().flex_1())
                .child(
                    div()
                        .w_full()
                        .max_w(px(if compact { 540. } else { 890. }))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .when_else(
                                    compact,
                                    |v| v.flex_col().gap_5(),
                                    |v| v.items_center().gap_10(),
                                )
                                .child(start)
                                .child(actions),
                        )
                        .when(self.import_cancellation.is_some(), |v| {
                            v.child(button("cancel", "Cancel import"))
                        })
                        .child(self.feedback(p)),
                )
                .child(div().flex_1()),
        )
    }

    pub(super) fn settings_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let net = self.prefs.network;
        let section = |title: &'static str, sub: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .flex_shrink_0()
                .bg(rgb(p.panel))
                .rounded_xl()
                .p_5()
                .border_1()
                .border_color(rgb(p.border))
                .child(
                    div()
                        .id(title)
                        .role(gpui::Role::Label)
                        .aria_label(format!("{title}. {sub}"))
                        .text_lg()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_sm()
                        .text_color(rgb(p.muted))
                        .child(sub),
                )
        };
        let actions = || div().flex().items_center().flex_wrap().gap_2();
        let val = |id: &'static str, s: String| {
            div()
                .id(id)
                .role(gpui::Role::Label)
                .aria_label(s.clone())
                .text_sm()
                .text_color(rgb(p.muted))
                .child(s)
        };
        div().size_full().bg(rgb(p.bg)).text_color(rgb(p.ink)).flex().justify_center().child(div().id("settings-scroll").size_full().max_w(px(SETTINGS_WIDTH)).overflow_y_scroll().p_6().flex().flex_col().gap_3()
            .child(section(t("外观与语言","Appearance & language"),t("立即应用于这个窗口。","These changes apply to this window immediately."))
                .child(actions().child(button("theme",t("外观","Appearance"))).child(val("theme-value",match self.prefs.theme{ThemeChoice::Dark=>t("深色","Dark"),ThemeChoice::Light=>t("浅色","Light"),ThemeChoice::System=>t("跟随系统","System")}.into()))
                    .child(button("language",t("语言","Language"))).child(val("language-value",match l{LanguageChoice::System=>t("跟随系统","System"),LanguageChoice::SimplifiedChinese=>"简体中文",LanguageChoice::English=>"English"}.into()))
                    .child(button("density",t("列表密度","Row density"))).child(val("density-value",if self.prefs.density==DisplayDensity::Compact{t("紧凑","Compact")}else{t("舒适","Comfortable")}.into()))))
            .child(section(t("健康检测","Health checks"),t("网络设置仅用于新检测，不改变系统设置，也不干扰正在运行的批次。","Applies only to new checks. System networking and running checks stay unchanged."))
                .child(val("network-value",copy::network_summary(l,net)))
                .child(actions().child(button("schedule",t("切换检测频率","Change pacing"))).child(button("timeout-minus",t("超时 −","Timeout −"))).child(val("timeout-value",format!("{} s",net.timeout_secs))).child(button("timeout-plus",t("超时 +","Timeout +"))))
                .child(actions().child(button("route",t("切换代理 / 直连","Switch proxy / direct")))
                    .when(net.route==NetworkRoute::LocalHttpProxy,|v|v.child(button("host",t("切换本地主机","Change loopback host"))).child(button("port-minus",t("端口 −","Port −"))).child(val("port-value",net.proxy_port.to_string())).child(button("port-plus",t("端口 +","Port +"))).child(button("port-6152","6152")).child(button("port-7890","7890")).child(button("port-8080","8080")))
                    .when(net.route==NetworkRoute::Direct,|v|v.child(button("dns",t("切换 DNS","Change DNS"))).child(button("fallback",t("切换备用 DNS","Toggle fallback DNS"))))))
            .child(section(t("导出与原始收藏","Export & originals"),t("移除标记默认只影响新的 HTML。浏览器原件清理是单独的操作。","Removal marks affect the new HTML by default. Cleaning browser originals is a separate action."))
                .child(actions().child(button("trim-folders",t("默认清理空文件夹","Default to pruning empty folders"))).child(val("trim-value",if self.prefs.remove_empty_folders{t("已开启 · 导出时可更改","On · change at export")}else{t("已关闭 · 导出时可更改","Off · change at export")}.into())))
                .child(actions().child(button("cleanup",t("迁移与原件清理","Move bookmarks"))))
                .child(val("bound-tip",t("要在迁移后清理原件，请从 Brave 或 Chrome 直接导入。导出后再连接原用户。普通 HTML、Safari 和阅读列表只整理副本。","Import directly from Brave or Chrome to clean up originals after migration. Connect the source profile after export. Ordinary HTML, Safari and reading lists stay copy-only.").into())))
            .child(section(t("开发者模式","Developer mode"), t("直连不可用时，显示手动文件传递和旧版工具。不会跳过核对或自动移除书签。","Show manual file exchange and legacy tools if direct connection is unavailable. Checks and confirmation still apply."))
                .child(actions().child(button("developer-mode",if self.prefs.developer_mode{t("关闭开发者模式","Turn off developer mode")}else{t("开启开发者模式","Turn on developer mode")})))
                .when(self.prefs.developer_mode && self.bound_input && self.decisions==self.last_exported && self.export_receipt.as_ref().is_some_and(|a|a.removed_count>0) && self.cleanup_request.is_none(), |v|v.child(actions().child(button("cleanup-plan",t("另存旧版标记清单…","Save legacy marked list…"))))))
            .child(section(t("本地记录库","Local history"),t("自动保存每批导出的书签、网址、原始位置和手动进度。仅在本机使用，请勿放进同步目录。","Stores bookmark titles, URLs, original locations and checklist progress. Keep this database in a private, unsynced folder."))
                .child(val("library-location",match &self.lib_location {
                    Ok(Some(loc))=>format!("{:.1} MiB  ·  {}",loc.path.metadata().map_or(0,|m|m.len()) as f64/1048576.,loc.path.display()),
                    Ok(None)=>t("有新记录时自动建立。","Created automatically with the first record.").into(),
                    Err(_)=>t("无法读取记录库位置。","History location unavailable.").into()
                }))
                .child(actions().child(button("manual",t("手动清理清单","Manual checklist")))
                    .when(matches!(self.lib_location,Ok(Some(_))),|v|v.child(button("library-show",t("显示位置","Reveal")))
                    .child(button("library-move",t("移动记录库…","Move database…")))
                    .child(button("library-delete",t("删除记录库…","Delete database…")).text_color(rgb(p.danger))))))
            .child(section(t("诊断日志","Diagnostics"),t("记录库只保留最近 80 条应用事件，事件不含书签或路径。显示最近 5 条。检测和扩展日志单独存放。","History keeps 80 app events without bookmarks or paths. Last five shown. Scan and extension logs are separate."))
                .when(self.diagnostics.failed,|v|v.child(val("events-error",t("部分日志无法保存或读取。","Some events could not be saved or read.").into())))
                .child(val("session-events",match self.diagnostics.recent(){s if s.is_empty()=>t("暂无记录","No events yet").into(),s=>s}))
                .child(actions().child(button("copy-log",t("复制诊断日志","Copy diagnostics"))).child(button("clear-log",t("清空诊断日志","Clear diagnostics")))
                    .when(self.scan.is_some(),|a|a.child(button("scan-log",t("显示检测日志文件","Reveal scan log"))))))
            .child(self.feedback(p)))
    }
}

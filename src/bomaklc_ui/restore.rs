//! The report identifies a review, never a browser. Verify every occurrence
//! before publishing replacement sources or applying marks to an open document.
use super::*;
use crate::health::review::resume::{PairError, Restored, SavedReview};
use gpui::{Div, Stateful};
use std::path::Path;

fn pair_error(l: LanguageChoice, issue: &PairError) -> &'static str {
    let t = |zh, en| copy::tr(l, zh, en);
    match issue {
        PairError::WrongFile=>t("请选择上次导出的 HTML 或同名 .review-audit.json，不是清理清单 plan.json。","Choose the previous HTML or its .review-audit.json, not plan.json."),
        PairError::Missing=>t("请确认同名审阅报告可以读取。若 Safari 已删除 HTML，请直接选择 .review-audit.json。","Check the matching report is readable. If Safari deleted the HTML, choose .review-audit.json directly."),
        PairError::Invalid=>t("审阅报告不完整或格式不支持。请选择 BomaklC 导出时保存的原始报告。","The report is incomplete or unsupported. Choose the original BomaklC review report."),
        PairError::Mismatch=>t("副本与审阅报告不匹配，或文件已变动。请重新选择同一次导出的文件。","The export and report differ or changed. Choose an unchanged pair from the same export."),
    }
}

pub(super) fn verify(
    saved: &SavedReview,
    path: &Path,
    hash: &str,
    count: usize,
    l: LanguageChoice,
) -> anyhow::Result<Restored> {
    if saved.source_count != count {
        let expected = saved.source_count;
        anyhow::bail!(if l.prefers_chinese() {
            format!("上次有 {expected} 条，所选来源有 {count} 条。请核对浏览器用户、阅读列表和原始文件。")
        } else {
            format!("Expected {expected} bookmarks, found {count}. Check profiles, reading lists and original files.")
        });
    }
    let result=saved.restore(path,hash).map_err(|e|{
        let why=e.downcast_ref::<PairError>().map_or_else(||copy::tr(l,
            "条数相同，但书签、顺序或目录不匹配。请按上次的顺序选择未整理的原始来源。",
            "Counts match but bookmarks, order or folders differ. Select the original sources in the same order."),|issue|pair_error(l,issue));
        anyhow::anyhow!(why)
    })?;
    anyhow::ensure!(
        !(result.mode == FolderMode::Organize && crate::source_cleanup::is_bound_input(path)),
        "{}",
        copy::tr(
            l,
            "此报告使用过目录合并，无法用于扩展单独绑定的文件。",
            "A merged layout cannot be applied to a helper handoff."
        )
    );
    Ok(result)
}

impl Workspace {
    pub(super) fn pick_review(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let l = self.prefs.language;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                copy::tr(
                    l,
                    "选择上次导出的 HTML 或审阅报告",
                    "Choose saved HTML or review report",
                )
                .into(),
            ),
        });
        self.prompting = true;
        cx.spawn_in(window, async move |this, cx| {
            let picked = picker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match picked {
                    Ok(Ok(Some(files))) if files.len() == 1 => {
                        this.navigate(Page::Restore, window, cx);
                        this.load_pair(files[0].clone(), cx);
                    }
                    Ok(Ok(_)) => {}
                    _ => {
                        this.message = copy::tr(
                            l,
                            "无法打开文件选择器，请重试。",
                            "Could not open the file chooser. Try again.",
                        )
                        .into()
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_pair(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        self.busy = true;
        self.restore_selection = None;
        let l = self.prefs.language;
        self.message = copy::tr(
            l,
            "正在核对导出的 HTML 和审阅报告…",
            "Checking the saved HTML and report…",
        )
        .into();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { SavedReview::open(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if this.nav.current == Page::Restore {
                    match result {
                        Ok(pair) => {
                            this.restore_selection = Some(pair);
                            this.message.clear();
                        }
                        Err(e) => this.message = pair_error(l, &e).into(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn current_eligible(&self) -> bool {
        self.decisions.is_empty()
            && self.cleanup_request.is_none()
            && self.preview.edits.keep_empty.is_empty()
            && self.preview.edits.keep_separate.is_empty()
            && self
                .doc
                .as_ref()
                .zip(self.restore_selection.as_ref())
                .is_some_and(|(d, s)| d.items.len() == s.source_count)
    }

    pub(super) fn restore_current(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if !self.current_eligible() || !self.can_replace(cx) {
            return;
        }
        let (Some(doc), Some(pair)) = (&self.doc, self.restore_selection.clone()) else {
            return;
        };
        let path = doc.input_path.clone();
        let hash = doc.input_hash.clone();
        let count = doc.items.len();
        let l = self.prefs.language;
        self.busy = true;
        self.message = copy::tr(
            l,
            "正在逐条核对当前书签…",
            "Verifying the current bookmarks…",
        )
        .into();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { verify(&pair, &path, &hash, count, l) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if this.nav.current == Page::Restore && this.current_eligible() {
                    match result {
                        Ok(saved) => {
                            let migration = this.nav.parent() == Page::Cleanup;
                            this.navigate(Page::Review, window, cx);
                            this.apply_restored(saved, migration);
                        }
                        Err(error) => this.message = error.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_restored(&mut self, mut saved: Restored, migration: bool) {
        self.restore_selection = None;
        self.last_batch = None;
        self.export_receipt = self
            .doc
            .as_ref()
            .filter(|_| !self.profiles.is_empty())
            .and_then(|doc| saved.matched_export(doc));
        self.export_mode = saved.mode;
        self.preview = export::Preview::default();
        self.preview.edits = saved.edits;
        self.restored_layout = true;
        if !saved.decisions.is_empty() {
            self.undo.push(std::mem::take(&mut self.decisions));
        }
        self.decisions = saved.decisions;
        self.update_mark_counts();
        self.show_duplicates = false;
        self.cursor = 0;
        self.diagnostics.record("review.restored");
        if self.export_receipt.is_some() {
            self.last_exported.clone_from(&self.decisions);
            if migration {
                self.nav.go(Page::Cleanup);
            }
            self.message=copy::tr(self.prefs.language,"已核对上次的副本和原浏览器，可选择清理范围。无需重新导出。","Export and source matched. Choose the originals to review without exporting again.").into();
            return;
        }
        let removed = self.marked_removals;
        self.message = if self.prefs.language.prefers_chinese() {
            format!(
                "已恢复 {removed} 条排除标记和目录规则。可继续审阅，或点「预览与导出」另存副本。"
            )
        } else {
            format!("Restored {removed} exclusions and folder rules. Continue reviewing or choose Preview & export.")
        };
    }

    pub(super) fn restore_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let label = |text: &'static str| {
            div()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(text)
        };
        let detail = |text: &'static str| {
            div()
                .text_sm()
                .whitespace_normal()
                .text_color(rgb(p.muted))
                .child(text)
        };
        let panel = || {
            div()
                .w_full()
                .flex_shrink_0()
                .rounded_xl()
                .p_5()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.border))
                .flex()
                .flex_col()
                .gap_3()
        };
        let mut content = div()
            .w_full()
            .max_w(px(pages::SHEET_WIDTH))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .py_6()
            .gap_4();
        if let Some(pair) = &self.restore_selection {
            let metric = |name: &'static str, n: usize, color| {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(detail(name))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(color))
                            .child(n.to_string()),
                    )
            };
            let file = pair.file_name();
            let current = self.doc.as_ref().map(|d| d.items.len());
            content=content.child(panel()
                .child(div().flex().items_center().gap_2().child(if pair.missing_html {pages::symbol("review",p.caution)}else{pages::symbol("tick",p.success)})
                    .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(file))
                    .when(!self.busy,|v|v.child(button("restore-audit",t("换一份…","Change…")))))
                .child(div().flex().gap_3().py_2()
                    .child(metric(t("原有书签","Originals"),pair.source_count,p.ink))
                    .child(metric(t("导出保留","Exported"),pair.retained_count,p.success))
                    .child(metric(t("审阅排除","Excluded"),pair.removed_count,p.caution)))
                .child(detail(if pair.missing_html {
                    t("只有审阅报告。请选原始来源，重现上次导出后才能恢复标记。不会自动写回 HTML。","Report only. Select the originals to reproduce your export before restoring marks. No HTML will be written.")
                }else{t("副本与报告匹配。原始来源核对通过后，将恢复排除标记和目录规则。","The export matches its report. Verify the originals to restore exclusions and folder rules.")})));
            let mut sources = panel().child(label(t(
                "用哪一批原始书签核对？",
                "Which originals should we check?",
            )));
            if let Some(n) = current {
                let eligible = self.current_eligible();
                let status = if n != pair.source_count {
                    if l.prefers_chinese() {
                        format!(
                            "当前有 {n} 条，与上次的 {} 条不符。请重新选择原始来源。",
                            pair.source_count
                        )
                    } else {
                        format!(
                            "There are {n} here, not {}. Select the original sources below.",
                            pair.source_count
                        )
                    }
                } else if eligible {
                    if l.prefers_chinese() {
                        format!("当前 {n} 条，数量一致。还需逐条核对。")
                    } else {
                        format!("All {n} entries will be checked before restoring.")
                    }
                } else {
                    t("当前已有标记、目录调整或清理请求。如要替换，请重新选择原始来源。","This review has decisions, folder changes or a cleanup request. Select the originals again to replace it.").into()
                };
                sources = sources.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(rgb(p.tint))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_sm()
                                .child(status),
                        )
                        .when(eligible && !self.busy, |v| {
                            v.child(button(
                                "restore-current",
                                t("用当前书签恢复", "Verify current bookmarks"),
                            ))
                        }),
                );
            }
            if !self.busy {
                sources=sources.child(div().flex().flex_wrap().gap_2()
                    .child(button("import",t("从浏览器选择…","Choose browsers…")))
                    .child(button("files-only",t("选择原始文件…","Choose original files…"))))
                    .child(detail(t("上次从浏览器导入，就选相同的浏览器和阅读列表。上次用的是文件，就选整理前的 HTML。","Use the same browser collections as before, or select the original HTML files from before cleanup.")));
            }
            content = content.child(sources);
        } else if !self.busy {
            content=content.child(panel()
                .child(label(t("选择上次的导出副本","Choose a previous export")))
                .child(detail(t("选择上次导出的 HTML 和同名报告中的任意一份。若 Safari 已删除 HTML，请选 .review-audit.json。","Choose the HTML or its matching report. If Safari deleted the HTML, choose .review-audit.json.")))
                .child(div().flex().child(button("restore-audit",t("重新选择…","Choose again…")))));
        }
        div()
            .size_full()
            .bg(rgb(p.bg))
            .text_color(rgb(p.ink))
            .child(
                div()
                    .id("restore-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px_5()
                    .child(content.child(self.feedback(p)).child(detail(t(
                        "恢复不会访问网页、删除浏览器书签或沿用上次的清理授权。",
                        "No web checks, browser deletions or previous cleanup approvals.",
                    )))),
            )
    }

    pub(super) fn restore_hint(&self, p: Palette) -> Div {
        let Some(pair) = &self.restore_selection else {
            return div();
        };
        let n = pair.source_count;
        let text=match (self.prefs.language.prefers_chinese(),self.files_only_picker){
            (true,true)=>format!("恢复审阅 · 需要 {n} 条。请选择上次整理前的原始文件，不是刚才选的导出副本。"),
            (true,false)=>format!("恢复审阅 · 需要 {n} 条。勾选上次的浏览器书签和阅读列表。核对通过才会替换当前审阅。"),
            (false,true)=>format!("Restore · {n} originals needed. Choose the initial files, not the reviewed export."),
            (false,false)=>format!("Restore · {n} originals needed. Select the same collections. Only a match replaces your review."),
        };
        div()
            .w_full()
            .whitespace_normal()
            .text_sm()
            .text_color(rgb(p.accent))
            .child(text)
    }
}

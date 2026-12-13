//! A virtualized projection of the exact plan used to write the HTML.
use super::*;
use crate::health::review::{FolderEdits, FolderPreview};
use gpui::{Div, Stateful};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlanScope {
    Choose,
    CopyOnly,
    Migrated,
    Marked,
}

impl PlanScope {
    fn initial(profiles: usize, (kept, marked): (usize, usize)) -> Self {
        match (profiles, kept, marked) {
            (_, 0, 0) => Self::CopyOnly,
            (0 | 1, 1.., _) => Self::Migrated,
            _ => Self::Choose,
        }
    }

    pub(super) fn migrated(self) -> Option<bool> {
        match self {
            Self::CopyOnly | Self::Choose => None,
            Self::Migrated => Some(true),
            Self::Marked => Some(false),
        }
    }
}

#[derive(Default)]
pub(super) struct Preview {
    pub data: Option<FolderPreview>,
    pub edits: FolderEdits,
    pub changes: bool,
    collapsed: BTreeSet<usize>,
    visible: Vec<usize>,
    cursor: usize,
    request: Arc<()>,
    revision: usize,
    scroll: gpui::UniformListScrollHandle,
}

impl Preview {
    fn rebuild(&mut self) {
        self.visible.clear();
        let Some(data) = &self.data else { return };
        if self.changes {
            self.visible.extend(0..data.changes.len());
        } else {
            let mut hiding = None;
            for (i, row) in data.rows.iter().enumerate() {
                if hiding.is_some_and(|depth| row.depth > depth) {
                    continue;
                }
                hiding = self.collapsed.contains(&row.id).then_some(row.depth);
                self.visible.push(i);
            }
        }
        self.cursor = self.cursor.min(self.visible.len().saturating_sub(1));
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Workspace {
    pub(super) fn scope_counts(&self) -> (usize, usize) {
        let range = if let Some(profile) = self.profiles.get(self.profile_index) {
            profile.range()
        } else if self.bound_input {
            0..self.doc.as_ref().map_or(0, |d| d.items.len())
        } else {
            return (0, 0);
        };
        let total = range.len();
        let marked = self
            .decisions
            .range(range)
            .filter(|(_, v)| **v == Decision::Remove)
            .count();
        (total - marked, marked)
    }

    pub(super) fn default_plan_scope(&mut self) {
        self.plan_scope = PlanScope::initial(self.profiles.len(), self.scope_counts());
    }

    pub(super) fn choose_plan(&mut self, id: &str) {
        let n = self.profiles.len();
        self.plan_scope = match id {
            "profile-next" | "profile-prev" if n > 1 => {
                self.profile_index =
                    (self.profile_index + if id == "profile-next" { 1 } else { n - 1 }) % n;
                PlanScope::Choose
            }
            "plan-migrated" if self.scope_counts().0 > 0 => PlanScope::Migrated,
            "plan-marked" if self.scope_counts().1 > 0 => PlanScope::Marked,
            "plan-off" => PlanScope::CopyOnly,
            _ => self.plan_scope,
        };
    }

    pub(super) fn profile_controls<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        button: &B,
        p: Palette,
    ) -> Div {
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let mut row = div().flex().flex_col().gap_1().text_sm().min_w_0();
        if let Some(profile) = self.profiles.get(self.profile_index) {
            row = row.child(
                div()
                    .whitespace_normal()
                    .text_color(rgb(p.accent))
                    .child(profile.label.clone()),
            );
            if self.profiles.len() > 1 {
                row = row.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(button("profile-prev", t("上一位", "Previous")))
                        .child(format!(
                            "{}/{}",
                            self.profile_index + 1,
                            self.profiles.len()
                        ))
                        .child(button("profile-next", t("下一位", "Next"))),
                );
            }
        }
        row
    }

    pub(super) fn refresh_preview(&mut self, cx: &mut Context<'_, Self>) {
        let Some(doc) = &self.doc else { return };
        let (path, hash, decisions, mode, edits) = (
            doc.input_path.clone(),
            doc.input_hash.clone(),
            self.decisions.clone(),
            self.export_mode,
            self.preview.edits.clone(),
        );
        let request = Arc::new(());
        self.preview.request = request.clone();
        self.preview.data = None;
        self.preview.visible.clear();
        self.message.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    ReviewDocument::preview_layout(&path, &hash, &decisions, mode, &edits)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&request, &this.preview.request) {
                    return;
                }
                match result {
                    Ok(data) => {
                        this.preview.data = Some(data);
                        this.preview.rebuild();
                    }
                    Err(err) => {
                        this.message = format!(
                            "{}: {err:#}",
                            copy::tr(
                                this.prefs.language,
                                "预览失败，请重新导入",
                                "Preview failed; reimport the file"
                            )
                        )
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn tree_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let view = &mut self.preview;
        let Some(data) = &view.data else { return };
        match id {
            "tree-reset" => {
                view.edits = Default::default();
                self.refresh_preview(cx);
                return;
            }
            "tree-fold" if view.collapsed.is_empty() => view.collapsed.extend(
                data.rows
                    .iter()
                    .filter(|row| row.children.is_some())
                    .map(|r| r.id),
            ),
            "tree-fold" => view.collapsed.clear(),
            _ => view.changes = id == "tree-changes",
        }
        view.cursor = 0;
        view.rebuild();
        view.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn activate_row(&mut self, n: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.prompting || self.nav.current != Page::Export {
            return;
        }
        let view = &mut self.preview;
        let Some(data) = &view.data else { return };
        let Some(&index) = view.visible.get(n) else {
            return;
        };
        view.cursor = n;
        window.focus(&self.list_focus, cx);
        if view.changes {
            let change = &data.changes[index];
            let exceptions = if change.merge_into.is_some() {
                &mut view.edits.keep_separate
            } else {
                &mut view.edits.keep_empty
            };
            if !exceptions.remove(&change.id) {
                exceptions.insert(change.id);
            }
            self.refresh_preview(cx);
        } else {
            let row = &data.rows[index];
            if row.children.is_some() {
                if !view.collapsed.remove(&row.id) {
                    view.collapsed.insert(row.id);
                }
                view.rebuild();
            }
            cx.notify();
        }
    }

    pub(super) fn tree_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let view = &mut self.preview;
        if !self.list_focus.is_focused(window) || view.visible.is_empty() {
            return false;
        }
        let n = view.cursor;
        match key {
            "down" => view.cursor = (n + 1).min(view.visible.len() - 1),
            "up" => view.cursor = n.saturating_sub(1),
            "space" | "enter" => {
                self.activate_row(n, window, cx);
                return true;
            }
            "left" | "right" if !view.changes => {
                let Some(row) = view
                    .data
                    .as_ref()
                    .and_then(|data| view.visible.get(n).and_then(|i| data.rows.get(*i)))
                else {
                    return false;
                };
                if row.children.is_some() && (key == "right") == view.collapsed.contains(&row.id) {
                    self.activate_row(n, window, cx);
                }
                return true;
            }
            _ => return false,
        }
        view.scroll
            .scroll_to_item(view.cursor, gpui::ScrollStrategy::Nearest);
        cx.notify();
        true
    }

    fn tree_row(
        &self,
        n: usize,
        p: Palette,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<Stateful<Div>> {
        let view = &self.preview;
        let data = view.data.as_ref()?;
        let index = *view.visible.get(n)?;
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let (title, detail, state, icon, color, depth, expanded) = if view.changes {
            let c = &data.changes[index];
            let detail = match c.merge_into {
                Some(to) => format!("#{}   →   #{}", c.id + 1, to + 1),
                None => format!("#{}", c.id + 1),
            };
            let (label, icon, color) = if c.exempt {
                (t("已保留 · 撤销", "Kept · Undo"), "tick", p.success)
            } else if c.merge_into.is_some() {
                (t("合并 · 分开", "Merge · Split"), "duplicates", p.accent)
            } else {
                (
                    t("清理 · 保留", "Prune · Keep"),
                    "picker-folders",
                    p.caution,
                )
            };
            (
                c.path.clone(),
                detail,
                label.to_string(),
                icon,
                color,
                0,
                None,
            )
        } else {
            let r = &data.rows[index];
            let open = !view.collapsed.contains(&r.id);
            if let Some(count) = r.children {
                (
                    r.title.clone(),
                    format!("#{}", r.id + 1),
                    format!("{count} {}", t("项", "items")),
                    "picker-folders",
                    p.accent,
                    r.depth,
                    Some(open),
                )
            } else if let Some(url) = &r.url {
                (
                    r.title.clone(),
                    url.clone(),
                    String::new(),
                    "review",
                    p.muted,
                    r.depth,
                    None,
                )
            } else {
                (
                    t("分隔线", "Separator").to_owned(),
                    String::new(),
                    String::new(),
                    "settings",
                    p.border,
                    r.depth,
                    None,
                )
            }
        };
        let weak = cx.entity().downgrade();
        let caption = format!("{title}  {detail}  {state}");
        Some(
            div()
                .id(("preview-row", n))
                .role(gpui::Role::Button)
                .aria_label(caption)
                .when_some(expanded, |v, open| v.aria_expanded(open))
                .flex()
                .items_center()
                .gap_2()
                .w_full()
                .h(px(46.))
                .pr_3()
                .pl(px(10. + depth.min(12) as f32 * 16.))
                .border_b_1()
                .border_color(rgb(p.line))
                .when(view.changes || expanded.is_some(), |v| v.cursor_pointer())
                .when(
                    view.cursor == n && self.list_focus.is_focused(window),
                    |v| v.bg(rgb(p.tint)),
                )
                .hover(|v| v.bg(rgb(p.tint)))
                .on_click(cx.listener(move |this, _, w, cx| this.activate_row(n, w, cx)))
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| this.activate_row(n, w, cx));
                })
                .child(
                    div()
                        .w(px(18.))
                        .flex_shrink_0()
                        .when_some(expanded, |v, open| {
                            v.child(pages::symbol(
                                if open { "expanded" } else { "next" },
                                p.muted,
                            ))
                        }),
                )
                .child(pages::symbol(icon, color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(detail),
                        ),
                )
                .child(div().text_sm().text_color(rgb(color)).child(state)),
        )
    }

    pub(super) fn export_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
        narrow: bool,
        cx: &Context<'_, Self>,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let view = &self.preview;
        let option = |mode, id, label, detail: &'static str| {
            let selected = self.export_mode == mode;
            button(id, label)
                .w_full()
                .justify_start()
                .py_2()
                .px_3()
                .role(gpui::Role::RadioButton)
                .aria_selected(selected)
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .aria_label(format!("{label}: {detail}"))
                .when(selected, |v| v.bg(rgb(p.tint)).border_color(rgb(p.accent)))
                .child(div().flex_1())
                .when(selected, |v| v.child(pages::symbol("tick", p.accent)))
        };
        let description=match self.export_mode{
            FolderMode::Organize=>t("逐层清理空目录，合并同组同名普通文件夹。文件夹按名称排在前，书签不自动去重。","Trim empty branches. Merge matching plain folders within sections and list folders first. No automatic link removal."),
            FolderMode::Prune=>t("移除空目录，保留原顺序、备注和分隔线。","Prune empty branches. Preserve notes, order and separators."),
            FolderMode::Original=>t("保留原顺序和所有空目录。","Keep the original order and all empty folders."),
        };
        let mut panel = div()
            .id("preview-options")
            .w(px(if narrow { 206. } else { 264. }))
            .h_full()
            .overflow_y_scroll()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3();
        let folder_rules = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_shrink_0()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("目录规则", "Folder rules")),
            )
            .when(!self.bound_input, |v| {
                v.child(option(
                    FolderMode::Organize,
                    "export-organize",
                    t("整理目录", "Organize"),
                    t("清理、合并并排序", "Prune, merge and sort"),
                ))
            })
            .child(option(
                FolderMode::Prune,
                "export-prune",
                t("仅清理空文件夹", "Prune empty folders"),
                t("保留顺序", "Keep order"),
            ))
            .child(option(
                FolderMode::Original,
                "export-original",
                t("保留原结构", "Keep structure"),
                t("保留空目录", "Keep empty folders"),
            ))
            .child(div().text_sm().text_color(rgb(p.muted)).child(description))
            .when(self.bound_input, |v| {
                v.child(div().text_sm().text_color(rgb(p.caution)).child(t(
                    "已绑定浏览器，保留原顺序以核对原件。",
                    "Bound browser: original order required.",
                )))
            });

        if self.bound_input || !self.profiles.is_empty() {
            let (kept, marked) = self.scope_counts();
            let choice = |id, label, scope, count: Option<usize>| {
                let selected = self.plan_scope == scope;
                button(id, label)
                    .w_full()
                    .justify_start()
                    .role(gpui::Role::RadioButton)
                    .aria_selected(selected)
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .when(selected, |v| v.bg(rgb(p.tint)).border_color(rgb(p.accent)))
                    .child(div().flex_1())
                    .when_some(count, |v, n| v.child(n.to_string()))
                    .when(selected, |v| v.child(pages::symbol("tick", p.accent)))
            };
            panel=panel
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(t("导出后要处理哪些原件？","Originals to review after export")))
                .child(self.profile_controls(button,p))
                .when(kept>0,|v|v.child(choice("plan-migrated",t("已导出的原件","Exported"),PlanScope::Migrated,Some(kept))))
                .when(marked>0,|v|v.child(choice("plan-marked",t("标记移除项","Excluded"),PlanScope::Marked,Some(marked))))
                .child(choice("plan-off",t("只要副本","Copy only"),PlanScope::CopyOnly,None))
                .child(div().text_sm().whitespace_normal().text_color(rgb(p.muted)).child(t(
                    "只准备备份，不会删除。请选择未同步的本地文件夹。",
                    "Prepare a backup without removing anything. Choose a private, unsynced folder.")));
        } else {
            panel = panel.child(
                div()
                    .text_sm()
                    .whitespace_normal()
                    .text_color(rgb(p.muted))
                    .child(t(
                        "没有可核对的原浏览器身份。本次仅导出副本。",
                        "No verified source profile. Copy only.",
                    )),
            );
        }

        panel = panel
            .child(div().h(px(1.)).bg(rgb(p.line)))
            .child(folder_rules);
        if let Some(data) = &view.data {
            let metric = |label: &'static str, n: usize, color| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
                    .child(label)
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(color))
                            .child(n.to_string()),
                    )
            };
            panel = panel
                .child(
                    div()
                        .mt_3()
                        .border_t_1()
                        .border_color(rgb(p.border))
                        .pt_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(metric(t("清理空目录", "Pruned"), data.pruned, p.caution))
                        .child(metric(t("合并文件夹", "Merged"), data.merged, p.accent))
                        .child(metric(
                            t("清理分隔线", "Separators"),
                            data.separators,
                            p.muted,
                        )),
                )
                .when(
                    !view.edits.keep_empty.is_empty() || !view.edits.keep_separate.is_empty(),
                    |v| v.child(button("tree-reset", t("重置调整", "Reset edits"))),
                );
        }
        let rows = uniform_list(
            "copy-preview",
            view.visible.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                range
                    .filter_map(|n| this.tree_row(n, p, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&view.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let hint = if view.changes {
            t(
                "点击一行保留该目录或撤销调整。编号用于区分同名目录。",
                "Click a change to keep that folder or undo. Numbers identify source entries.",
            )
        } else {
            t(
                "点击文件夹展开或收起。切换规则会重置手动调整。",
                "Click a folder to expand or collapse it. Changing rules resets edits.",
            )
        };
        let tree = div()
            .id("export-tree")
            .track_focus(&self.list_focus)
            .role(gpui::Role::List)
            .aria_label(hint)
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .overflow_hidden()
            .when(view.visible.is_empty(), |v| {
                v.child(
                    div()
                        .p_5()
                        .text_color(rgb(p.muted))
                        .child(if view.data.is_none() {
                            if self.message.is_empty() {
                                t("正在整理目录…", "Preparing preview…")
                            } else {
                                t("无法预览", "Preview unavailable")
                            }
                        } else if view.changes {
                            t("没有目录变更", "No folder changes")
                        } else {
                            t("这份副本将为空", "This copy will be empty")
                        }),
                )
            })
            .child(rows);
        let tree = if cx.reduce_motion() || view.data.is_none() {
            tree.into_any_element()
        } else {
            tree.with_animation(
                ("tree-reveal", view.revision),
                gpui::Animation::new(std::time::Duration::from_millis(170)),
                |v, x| {
                    let remaining = (1. - x).powi(3);
                    v.opacity(1. - remaining * 0.45)
                        .relative()
                        .top(px(remaining * 6.))
                },
            )
            .into_any_element()
        };
        let tab = |id, label, active| {
            button(id, label).when(active, |v| v.bg(rgb(p.tint)).border_color(rgb(p.accent)))
        };
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .p_3()
                    .flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(tab("tree-view", t("导出结构", "Preview"), !view.changes))
                    .child(tab("tree-changes", t("目录变更", "Changes"), view.changes))
                    .child(div().flex_1())
                    .when(!view.changes, |v| {
                        v.child(button(
                            "tree-fold",
                            if view.collapsed.is_empty() {
                                t("全部收起", "Collapse all")
                            } else {
                                t("全部展开", "Expand all")
                            },
                        ))
                    }),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .bg(rgb(p.header))
                    .text_color(rgb(p.muted))
                    .child(hint),
            )
            .child(tree);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(p.bg))
            .text_color(rgb(p.ink))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .min_h_0()
                    .flex_1()
                    .child(panel)
                    .child(right),
            )
            .child(self.feedback(p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(button(
                        "restore-audit",
                        t("恢复上次审阅…", "Restore review…"),
                    ))
                    .child(div().flex_1().min_w_0().whitespace_normal().text_sm().text_color(rgb(if self.plan_scope==PlanScope::Choose {p.caution} else {p.muted})).child(
                        match self.plan_scope {
                            PlanScope::Choose => t("请在左上方选用户和范围，或选「只要副本」。","Choose a profile and scope at top left, or select Copy only."),
                            PlanScope::CopyOnly if !self.bound_input && self.profiles.is_empty() => t("未核实 Brave 或 Chrome 用户。只保存副本和审阅报告。","No verified Brave or Chrome profile. Copy and report only."),
                            PlanScope::CopyOnly => t("只保存副本和审阅报告。","Save a copy and review report only."),
                            _ if self.prefs.developer_mode=>t("清单保存在副本旁的 BomaklC-…/plan.json。手动模式请保留 HTML。","Find BomaklC-…/plan.json beside your export. Keep the HTML for manual exchange."),
                            _ => t("导出后会自动打开核对页面。确认前不会移除原件。","The review opens after export. Originals stay in place until you confirm."),
                        }
                    ))
                    .when(view.data.is_some() && self.plan_scope != PlanScope::Choose, |v| {
                        v.child(button("export-save", if self.plan_scope == PlanScope::CopyOnly {
                            t("仅保存副本…","Save copy only…")
                        } else {t("导出并备份…","Export and back up…")}))
                    }),
            )
    }
}

#[test]
fn scope_never_silently_picks_a_profile_or_excluded_rows() {
    assert_eq!(PlanScope::initial(0, (0, 0)), PlanScope::CopyOnly);
    assert_eq!(PlanScope::initial(0, (5, 1)), PlanScope::Migrated);
    assert_eq!(PlanScope::initial(1, (5, 1)), PlanScope::Migrated);
    assert_eq!(PlanScope::initial(2, (5, 1)), PlanScope::Choose);
    assert_eq!(PlanScope::initial(1, (0, 7)), PlanScope::Choose);
}

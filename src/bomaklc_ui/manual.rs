//! The user does the work inside their browser. This page can only write
//! completion marks to the local export history.
use super::history::{Batch, Entry, Location, Source, Store};
use super::*;
use anyhow::{Context as _, Result};
use gpui::{Div, Stateful};

#[derive(Default)]
struct Group {
    indices: Vec<usize>,
    done: usize,
    picked: BTreeSet<usize>,
}

impl Group {
    fn count(&self, pending: bool) -> usize {
        self.indices.len() - if pending { self.done } else { 0 }
    }
}

enum Selection {
    All,
    None,
    Invert,
}

#[derive(Default)]
pub(super) struct Board {
    batches: Vec<Batch>,
    active: usize,
    entries: Vec<Entry>,
    groups: Vec<(Source, Group)>,
    group: usize,
    excluded: bool,
    pending: bool,
    backed_up: bool,
    imported: bool,
    visible: Vec<usize>,
    cursor: usize,
    range: list_selection::RangeSelection,
    undo: Option<(Vec<usize>, bool)>,
    scroll: gpui::UniformListScrollHandle,
    demo: bool,
}
impl Board {
    fn load(store: &Store, id: Option<&str>) -> Result<Self> {
        let batches = store.batches()?;
        let active = match id {
            Some(id) => batches
                .iter()
                .position(|b| b.id == id)
                .context("Batch no longer available")?,
            None => 0,
        };
        let entries = match batches.get(active) {
            Some(b) => store.entries(b)?,
            None => Vec::new(),
        };
        let mut board = Self {
            batches,
            active,
            entries,
            ..Self::default()
        };
        board.regroup();
        Ok(board)
    }
    fn regroup(&mut self) {
        // Keep the same browser, profile and collection selected even when
        // there are no rows for that source on the other side of the export.
        let current = self.groups.get(self.group).map(|(s, _)| s.clone());
        let mut groups = BTreeMap::new();
        for (i, e) in self.entries.iter().enumerate() {
            // A profile is the unit of work. Keep the collection on each
            // occurrence so its original location is always visible.
            let g = groups
                .entry((&e.source.browser, &e.source.profile))
                .or_insert_with(|| (e.source.clone(), Group::default()));
            if g.0.kind != e.source.kind {
                g.0.kind = "mixed".into();
            }
            let g = &mut g.1;
            if e.excluded != self.excluded {
                continue;
            }
            g.indices.push(i);
            g.done += usize::from(e.done);
        }
        self.groups = groups.into_values().collect();
        self.group = self
            .groups
            .iter()
            .position(|(source, group)| {
                current
                    .as_ref()
                    .map_or(!group.indices.is_empty(), |key| key == source)
            })
            .unwrap_or_default();
        self.filter();
    }
    fn completed(&self) -> usize {
        self.groups.iter().map(|(_, group)| group.done).sum()
    }
    fn filter(&mut self) {
        self.range.reset();
        self.visible = self
            .groups
            .get(self.group)
            .map(|(_, g)| {
                g.indices
                    .iter()
                    .copied()
                    .filter(|&i| !self.pending || !self.entries[i].done)
                    .collect()
            })
            .unwrap_or_default();
        self.cursor = 0;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
    }
    fn allowed(&self) -> bool {
        self.backed_up || self.imported && !self.excluded
    }
    fn picked(&self) -> usize {
        self.groups.iter().map(|(_, g)| g.picked.len()).sum()
    }

    fn clear_picks(&mut self) {
        self.range.reset();
        for (_, g) in &mut self.groups {
            g.picked.clear();
        }
    }

    fn select_groups(&mut self, groups: std::ops::Range<usize>, how: Selection) {
        self.range.reset();
        for (_, g) in &mut self.groups[groups] {
            if matches!(how, Selection::None) {
                g.picked.clear();
                continue;
            }
            for &i in &g.indices {
                if self.pending && self.entries[i].done {
                    continue;
                }
                if matches!(how, Selection::Invert) && g.picked.remove(&i) {
                    continue;
                }
                g.picked.insert(i);
            }
        }
    }

    fn pick(&mut self, n: usize, extend: bool) {
        let Some(&i) = self.visible.get(n) else {
            return;
        };
        let picked = &mut self.groups[self.group].1.picked;
        if extend {
            self.range
                .extend(self.cursor, n, picked, |row| self.visible.get(row).copied());
        } else {
            self.range.anchor(n);
            if !picked.remove(&i) {
                picked.insert(i);
            }
        }
        self.cursor = n;
    }

    fn sweep(&mut self, rows: std::ops::RangeInclusive<usize>, select: bool) {
        let Some(slice) = self.visible.get(rows.clone()) else {
            return;
        };
        let picked = &mut self.groups[self.group].1.picked;
        for &i in slice {
            if select {
                picked.insert(i);
            } else {
                picked.remove(&i);
            }
        }
        self.range.anchor(self.cursor);
    }

    fn apply(&mut self, mark: bool, undo: bool, store: Option<&Store>) -> Result<usize> {
        let (indices, mark) = if undo {
            let (previous, value) = self.undo.as_ref().context("Nothing to undo")?;
            (previous.clone(), !value)
        } else {
            let changed = self
                .groups
                .iter()
                .flat_map(|(_, group)| group.picked.iter().copied())
                .filter(|&i| self.entries[i].done != mark)
                .collect::<Vec<_>>();
            (changed, mark)
        };
        if indices.is_empty() {
            return Ok(0);
        }
        anyhow::ensure!(!mark || self.allowed(), "Confirm backup or migration first");
        anyhow::ensure!(indices.iter().all(|&i|self.entries[i].excluded == self.excluded && self.entries[i].done != mark),
            "Selection changed");
        if !self.demo {
            let ids: Vec<_> = indices.iter().map(|&i| self.entries[i].id).collect();
            store.context("No history")?.mark(
                &self.batches[self.active].id,
                &ids,
                self.excluded,
                mark,
            )?;
        }
        let count = indices.len();
        for &i in &indices {
            self.entries[i].done = mark;
        }
        self.undo = (!undo).then_some((indices, mark));
        self.clear_picks();
        for (_, g) in &mut self.groups {
            g.done = g.indices.iter().filter(|&&i| self.entries[i].done).count();
        }
        if self.pending {
            let cursor = self.cursor;
            self.filter();
            self.cursor = cursor.min(self.visible.len().saturating_sub(1));
            self.scroll
                .scroll_to_item(self.cursor, gpui::ScrollStrategy::Nearest);
        }
        Ok(count)
    }

    fn switch_scope(&mut self) {
        self.excluded = !self.excluded;
        self.undo = None;
        self.regroup();
    }

    fn toggle_pending(&mut self) {
        self.pending = !self.pending;
        self.clear_picks();
        self.filter();
    }
}

impl Board {
    // Preview only. No browsing history, database or browser permissions needed.
    fn demo() -> Self {
        let sources = [
            (
                "Brave Nightly",
                "Work (Profile 1)",
                "bookmarks",
                "书签栏  ›  Design",
            ),
            ("Brave Nightly", "Personal (Default)", "reading", ""),
            (
                "Firefox",
                "default-release",
                "bookmarks",
                "Bookmarks Menu  ›  Travel",
            ),
            ("Safari", "", "reading", ""),
        ];
        let mut entries = Vec::new();
        for (browser, profile, kind, folder) in sources {
            for title in [
                "Color Atlas",
                "Quiet Places",
                "类型设计 · Typography",
                "Reading Room",
            ] {
                let id = entries.len();
                entries.push(Entry {
                    id,
                    source: Source {
                        browser: browser.into(),
                        profile: profile.into(),
                        kind: kind.into(),
                    },
                    folder: folder.into(),
                    title: title.into(),
                    url: format!("https://example.invalid/library/{}", id % 4 + 1),
                    excluded: id % 4 == 3,
                    done: false,
                });
            }
        }
        let mut board = Self {
            demo: true,
            batches: vec![Batch {
                id: "demo".into(),
                label: "Example.html".into(),
                created: String::new(),
                retained: 12,
                excluded: 4,
            }],
            entries,
            ..Self::default()
        };
        board.regroup();
        board
    }
}
fn label(s: &Source, l: LanguageChoice) -> (String, String, &'static str) {
    let t = move |z, e| copy::tr(l, z, e);
    let name = if s.browser.is_empty() {
        t("来源未记录", "Source unknown").to_owned()
    } else {
        s.browser.clone()
    };
    let profile = match s.kind.as_str() {
        "file" | "unknown" => t("无浏览器身份", "No browser identity").into(),
        _ if matches!(s.browser.as_str(), "Safari" | "Safari Technology Preview") => t(
            "共享资料库 · 用户未区分",
            "Shared store · no profile mapping",
        )
        .into(),
        _ => s.profile.clone(),
    };
    let kind = match s.kind.as_str() {
        "mixed" => t("书签和阅读列表", "Bookmarks & reading list"),
        "reading" => t("阅读列表", "Reading list"),
        "bookmarks" => t("书签", "Bookmarks"),
        "file" => t("本地文件", "Local file"),
        _ => t("待核实", "Unverified"),
    };
    (name, profile, kind)
}

impl Workspace {
    fn open_board(&mut self, id: Option<&str>, cx: &mut Context<'_, Self>) {
        match Store::local().and_then(|s| Board::load(&s, id)) {
            Ok(board) => {
                self.board = board;
                self.message.clear();
            }
            Err(_) => {
                self.board = Board::default();
                self.message = copy::tr(
                    self.prefs.language,
                    "无法读取记录。请检查记录库位置和磁盘连接。",
                    "History unavailable. Check the database location and connected volume.",
                )
                .into();
            }
        }
        cx.notify();
    }
    fn pick_row(&mut self, n: usize, shift: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.nav.current != Page::Manual || self.prompting {
            return;
        }
        self.board.pick(n, shift);
        self.message.clear();
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn sweep_tasks(&mut self, n: usize, w: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let Some((range, select)) = drag.sweep(n) else {
            return;
        };
        self.board.cursor = n;
        self.board.sweep(range, select);
        self.suppress_drag_click = true;
        self.message.clear();
        w.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn apply_picks(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let l = self.prefs.language;
        let t = |z, e| copy::tr(l, z, e);
        let undo = id == "manual-undo";
        let mark = id == "manual-done";
        let result = self.board.apply(mark, undo, Store::local().ok().as_ref());
        self.message = match result {
            Ok(0) => t("没有需要更改的条目。", "No items need changing.").to_owned(),
            Ok(n) => {
                let action = if undo {
                    t("已撤销", "Undone")
                } else if mark {
                    t("已标为处理完毕", "Marked done")
                } else {
                    t("已恢复待办", "Marked pending")
                };
                format!("{action} · {n}")
            }
            Err(_) if !self.board.allowed() && self.board.excluded => t(
                "排除项没有导出，请先确认备份包含它们。",
                "Confirm you backed up these excluded items first.",
            )
            .into(),
            Err(_) if !self.board.allowed() => t(
                "请先确认备份或迁入结果。",
                "Confirm your backup or import first.",
            )
            .into(),
            Err(_) => t(
                "未保存。请检查记录库并从首页重新打开清单。",
                "Changes not saved. Check local history and reopen the checklist.",
            )
            .into(),
        };
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub(super) fn manual_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if id == "manual" {
            let batch = if matches!(self.nav.current, Page::Cleanup | Page::Review) {
                let Some(batch) = self.last_batch.clone() else {
                    self.message = copy::tr(
                        self.prefs.language,
                        "本批没有手动记录。另存副本以记录本批，或从首页查看历史。",
                        "No checklist for this export. Save a new copy or open history from Home.",
                    )
                    .into();
                    cx.notify();
                    return;
                };
                Some(batch)
            } else {
                None
            };
            self.open_board(batch.as_deref(), cx);
            self.navigate(Page::Manual, window, cx);
            return;
        }
        if self.nav.current != Page::Manual {
            return;
        }
        let board = &mut self.board;
        match id {
            "manual-demo" => {
                self.board = Board::demo();
                self.message.clear();
            }
            "manual-newer" | "manual-older" => {
                let pos = if id == "manual-older" {
                    board.active + 1
                } else {
                    board.active.saturating_sub(1)
                };
                if let Some(b) = board.batches.get(pos) {
                    let batch = b.id.clone();
                    self.open_board(Some(&batch), cx);
                }
            }
            "manual-scope" => board.switch_scope(),
            "manual-pending" => board.toggle_pending(),
            "manual-all" | "manual-invert" if !board.groups.is_empty() => {
                let how = if id == "manual-all" {
                    Selection::All
                } else {
                    Selection::Invert
                };
                board.select_groups(board.group..board.group + 1, how);
                window.focus(&self.list_focus, cx);
            }
            "manual-clear" => board.clear_picks(),
            "manual-done" | "manual-reset" | "manual-undo" => {
                self.apply_picks(id, window, cx);
                return;
            }
            "manual-backup" => board.backed_up = !board.backed_up,
            "manual-imported" if !board.excluded => board.imported = !board.imported,
            "manual-forget" if !board.demo => {
                if let Some(batch) = board.batches.get(board.active).cloned() {
                    self.confirm_storage(Change::Forget(batch), window, cx);
                }
                return;
            }
            _ => return,
        }
        if !matches!(id, "manual-newer" | "manual-older") {
            self.message.clear();
        }
        cx.notify();
    }
    pub(super) fn manual_key(
        &mut self,
        key: &str,
        mods: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if self.board.groups.is_empty() {
            return false;
        }
        if mods.secondary(cx) && mods.number_of_modifiers() == 1 + u8::from(mods.shift) {
            let id = match key {
                "a" | "A" if mods.shift => "manual-clear",
                "a" => "manual-all",
                "i" if !mods.shift => "manual-invert",
                "z" if !mods.shift && self.board.undo.is_some() => "manual-undo",
                _ => return false,
            };
            self.manual_action(id, window, cx);
            return true;
        }
        if mods.alt || mods.platform || mods.control {
            return false;
        }
        let b = &mut self.board;
        match key {
            "left" | "right" if !mods.shift => {
                b.group = if key == "left" {
                    b.group.saturating_sub(1)
                } else {
                    (b.group + 1).min(b.groups.len() - 1)
                };
                b.filter();
            }
            "up" | "down" | "home" | "end" if !b.visible.is_empty() => {
                let n = match key {
                    "up" => b.cursor.saturating_sub(1),
                    "down" => (b.cursor + 1).min(b.visible.len() - 1),
                    "home" => 0,
                    _ => b.visible.len() - 1,
                };
                if mods.shift {
                    b.pick(n, true);
                } else {
                    b.cursor = n;
                    b.range.anchor(n);
                }
                b.scroll.scroll_to_item(n, gpui::ScrollStrategy::Nearest);
            }
            "space" if self.list_focus.is_focused(window) && !b.visible.is_empty() => {
                b.pick(b.cursor, mods.shift)
            }
            "enter" if !mods.shift && self.list_focus.is_focused(window) && b.picked() > 0 => {
                self.apply_picks("manual-done", window, cx);
                return true;
            }
            "escape" if !mods.shift && b.picked() > 0 => b.clear_picks(),
            _ => return false,
        }
        self.message.clear();
        window.focus(&self.list_focus, cx);
        cx.notify();
        true
    }

    fn manual_row(&self, n: usize, p: Palette, w: &Window, cx: &Context<'_, Self>) -> Option<Div> {
        let b = &self.board;
        let item = b.entries.get(*b.visible.get(n)?)?;
        let done = item.done;
        let selected = b.groups[b.group].1.picked.contains(&b.visible[n]);
        let l = self.prefs.language;
        let t = move |z, e| copy::tr(l, z, e);
        let title = if item.title.trim().is_empty() {
            t("无标题", "Untitled")
        } else {
            item.title.as_str()
        };
        let folder = match item.source.kind.as_str() {
            "reading" => t("阅读列表", "Reading list").to_string(),
            "bookmarks" if !item.folder.is_empty() => {
                format!("{}  ›  {}", t("书签", "Bookmarks"), item.folder)
            }
            _ if item.folder.is_empty() => t("顶层", "Top level").into(),
            _ => item.folder.clone(),
        };
        let status = if done {
            t("已处理", "Done")
        } else {
            t("待处理", "Pending")
        };
        let accessible = format!(
            "{status} · {title} · {folder} · {} · #{}",
            item.url,
            item.id + 1
        );
        let fg = if done { p.success } else { p.accent };
        let weak = cx.entity().downgrade();
        let copy_url = item.url.clone();
        let copy_label = t("复制网址", "Copy URL");
        let focused = b.cursor == n && self.list_focus.is_focused(w);
        Some(
            div()
                .w_full()
                .h(px(83.))
                .flex()
                .items_center()
                .gap_2()
                .pr_3()
                .border_b_1()
                .border_color(rgb(p.line))
                .bg(rgb(if selected {
                    p.tint
                } else if focused {
                    p.header
                } else {
                    p.panel
                }))
                .border_l_2()
                .border_color(rgb(if focused { p.accent } else { p.line }))
                .child(
                    div()
                        .id(("task", item.id))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .role(gpui::Role::CheckBox)
                        .aria_label(accessible)
                        .aria_toggled(if selected {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.tint)))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                if !event.modifiers.shift {
                                    this.begin_drag(None, n, !selected);
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(
                            move |this, event: &gpui::MouseMoveEvent, w, cx| {
                                if event.dragging() {
                                    this.sweep_tasks(n, w, cx);
                                }
                            },
                        ))
                        .on_mouse_up(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, w, cx| this.sweep_tasks(n, w, cx)),
                        )
                        .on_click(cx.listener(move |this, click: &gpui::ClickEvent, w, cx| {
                            if !this.suppress_drag_click {
                                this.pick_row(n, click.modifiers().shift, w, cx);
                            }
                        }))
                        .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
                            let _ = weak.update(cx, |this, cx| this.pick_row(n, false, w, cx));
                        })
                        .child(
                            div()
                                .size(px(20.))
                                .flex_shrink_0()
                                .border_2()
                                .rounded_md()
                                .border_color(rgb(if selected { p.accent } else { p.muted }))
                                .when(selected, |v| {
                                    v.bg(rgb(p.accent))
                                        .child(pages::symbol("tick", p.on_accent))
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(if done { p.success } else { p.ink }))
                                        .child(title.to_owned()),
                                )
                                .child(
                                    div()
                                        .id(("manual-location", item.id))
                                        .overflow_x_scroll()
                                        .whitespace_nowrap()
                                        .text_sm()
                                        .text_color(rgb(fg))
                                        .child(folder),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .text_color(rgb(p.muted))
                                        .child(item.url.clone()),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap_1()
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if done { p.success } else { p.muted }))
                                .child(format!("#{} · {status}", item.id + 1)),
                        )
                        .child(
                            div()
                                .id(("copy-task-url", item.id))
                                .role(gpui::Role::Button)
                                .aria_label(format!("{copy_label} · {title}"))
                                .text_sm()
                                .rounded_md()
                                .px_2()
                                .py_1()
                                .cursor_pointer()
                                .text_color(rgb(p.accent))
                                .hover(|s| s.bg(rgb(p.tint)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        copy_url.clone(),
                                    ));
                                    this.message = t(
                                        "已复制网址，去原浏览器查找。",
                                        "URL copied. Find it in the source browser.",
                                    )
                                    .into();
                                    cx.notify();
                                }))
                                .child(copy_label),
                        ),
                ),
        )
    }

    pub(super) fn manual_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
        cx: &Context<'_, Self>,
    ) -> Div {
        let b = &self.board;
        let l = self.prefs.language;
        let t = move |z, e| copy::tr(l, z, e);
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .flex_shrink_0()
        };
        let hint = |s: &'static str| {
            div()
                .text_sm()
                .text_color(rgb(p.muted))
                .whitespace_normal()
                .child(s)
        };
        let pane = || {
            div()
                .flex()
                .flex_col()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.line))
                .rounded_xl()
                .overflow_hidden()
                .min_h_0()
        };
        let base = div().size_full().min_h_0().flex().flex_col().gap_3().p_4();
        let Some(batch) = b.batches.get(b.active) else {
            return base.items_center().justify_center().child(pane().w_full().max_w(px(590.)).p_6().gap_4()
                .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child(t("导出后，在这里逐项整理原件","Track originals after export")))
                .child(hint(t("从浏览器导入书签或阅读列表，整理后导出。每次导出都会自动记下来源，之后无需扩展，也不用找文件。","Import a browser’s bookmarks or reading list and export a copy. Your checklist is saved automatically. No extension or files to find.")))
                .child(hint(t("旧版导出没有完整来源记录。若上次审阅仍在，重新导出即可建立清单。","Older exports have no complete source record. Export the open review again to start a checklist.")))
                .child(row().when_else(self.doc.is_some(),|v|v.child(button("review",t("继续审阅","Resume review"))),|v|v.child(button("import",t("从浏览器导入…","Import from browsers…"))))
                    .child(button("manual-demo",t("查看示例","See example"))))
                .child(self.feedback(p)));
        };
        let (what, total) = if b.excluded {
            (t("审阅时排除", "Excluded"), batch.excluded)
        } else {
            (t("已导出", "Exported"), batch.retained)
        };
        let done = b.completed();
        let summary = if b.demo {
            t("示例 · 不保存", "Demo · not saved").to_string()
        } else {
            format!(
                "{}   ·   {} / {}",
                batch.created,
                b.active + 1,
                b.batches.len()
            )
        };
        let bar = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(batch.label.clone()),
                    )
                    .child(div().text_sm().text_color(rgb(p.muted)).child(summary)),
            )
            .when(b.active > 0, |v| {
                v.child(button("manual-newer", t("较新一批", "Newer")))
            })
            .when(b.active + 1 < b.batches.len(), |v| {
                v.child(button("manual-older", t("较早一批", "Older")))
            })
            .when(!b.demo, |v| {
                v.child(button("manual-forget", t("删除本批记录…", "Forget batch…")))
            })
            .child(
                div()
                    .w(px(156.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .ml_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.success))
                            .child(format!("{}  {done} / {total}", t("已处理", "Done"),)),
                    )
                    .child(meter(done, total, p)),
            );
        let mut left = pane()
            .w(px(245.))
            .flex_shrink_0()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("原始位置", "Original locations")),
            )
            .child(div().px_3().pb_3().flex().flex_col().gap_2().child(button(
                "manual-scope",
                if b.excluded {
                    t("查看已导出", "Show exported")
                } else {
                    t("查看审阅排除项", "Show excluded")
                },
            )));

        let mut groups = div()
            .id("places")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb_2();
        let tick = |range: std::ops::Range<usize>, name: String, browser: bool| {
            let subset = &b.groups[range.clone()];
            let total: usize = subset.iter().map(|(_, g)| g.count(b.pending)).sum();
            let picked: usize = subset.iter().map(|(_, g)| g.picked.len()).sum();
            if total == 0 {
                return div().size(px(30.)).flex_shrink_0().into_any_element();
            }
            let all = picked == total;
            let state = if all {
                gpui::Toggled::True
            } else if picked == 0 {
                gpui::Toggled::False
            } else {
                gpui::Toggled::Mixed
            };
            let weak = cx.entity().downgrade();
            let index = range.start;
            let other = range.clone();
            div()
                .id((
                    if browser {
                        "pick-browser"
                    } else {
                        "pick-profile"
                    },
                    index,
                ))
                .role(gpui::Role::CheckBox)
                .aria_label(format!("{name} · {picked} / {total}"))
                .aria_toggled(state)
                .size(px(30.))
                .flex()
                .flex_shrink_0()
                .justify_center()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|v| v.bg(rgb(p.header)))
                .on_click(
                    cx.listener(move |this, _, w, cx| this.pick_groups(range.clone(), all, w, cx)),
                )
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| this.pick_groups(other.clone(), all, w, cx));
                })
                .child(
                    div()
                        .size(px(17.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(rgb(if picked > 0 { p.accent } else { p.muted }))
                        .when(picked > 0, |v| v.bg(rgb(p.accent)))
                        .when(all, |v| v.child(pages::symbol("tick", p.on_accent)))
                        .when(picked > 0 && !all, |v| {
                            v.child(div().w(px(10.)).h(px(2.)).bg(rgb(p.on_accent)))
                        }),
                )
                .into_any_element()
        };
        let mut first = 0;
        while first < b.groups.len() {
            let source = &b.groups[first].0;
            let (browser, _, _) = label(source, l);
            let end = first
                + b.groups[first..]
                    .iter()
                    .take_while(|(s, _)| s.browser == source.browser)
                    .count();
            groups = groups.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .pt_2()
                    .pb_1()
                    .child(div().flex_shrink_0().size(px(23.)).child(
                        match browser_marks::asset_path(&browser) {
                            Some(path) => img(path).size_full().into_any_element(),
                            None => pages::symbol("picker-files", p.accent).into_any_element(),
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(browser.clone()),
                    )
                    .child(tick(
                        first..end,
                        format!("{} · {browser}", t("整组选择", "Select browser")),
                        true,
                    )),
            );
            for n in first..end {
                let (s, g) = &b.groups[n];
                let (_, profile, kind) = label(s, l);
                let selected = n == b.group;
                let count = if g.indices.is_empty() {
                    format!("{kind}  ·  {}", t("无条目", "None"))
                } else {
                    format!("{kind}  ·  {} / {}", g.done, g.indices.len())
                };
                let weak = cx.entity().downgrade();
                groups = groups.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl_2()
                        .pr_2()
                        .border_l_2()
                        .border_color(rgb(if selected { p.accent } else { p.panel }))
                        .when(selected, |v| v.bg(rgb(p.tint)))
                        .hover(|v| v.bg(rgb(p.tint)))
                        .child(
                            div()
                                .id(("place", n))
                                .role(gpui::Role::Button)
                                .aria_label(format!("{browser} · {profile} · {count}"))
                                .aria_selected(selected)
                                .cursor_pointer()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .pl_3()
                                .py_2()
                                .gap_1()
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.select_place(n, w, cx)),
                                )
                                .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| this.select_place(n, w, cx));
                                })
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .whitespace_normal()
                                        .child(profile.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if g.indices.is_empty() {
                                            p.muted
                                        } else if g.done == g.indices.len() {
                                            p.success
                                        } else if selected {
                                            p.accent
                                        } else {
                                            p.muted
                                        }))
                                        .child(count),
                                ),
                        )
                        .child(tick(
                            n..n + 1,
                            format!(
                                "{} · {browser} · {profile}",
                                t("选择用户", "Select profile")
                            ),
                            false,
                        )),
                );
            }
            first = end;
        }

        left = left.child(groups);
        let mut right = pane().flex_1().min_w_0().track_focus(&self.list_focus);
        if let Some((s, g)) = b.groups.get(b.group) {
            let (browser, profile, kind) = label(s, l);
            let guide=match s.kind.as_str(){
                "file"|"unknown"=>t("没有可核实的浏览器身份。请自行核对来源，不能据此删除整个文件或目录。","The browser is unknown. Verify the source yourself. Do not delete entire files or folders."),
                "reading"=>t("在原浏览器打开阅读列表，对照标题与网址逐条处理。","Open the reading list in the source browser. Match both title and URL."),
                "mixed"=>t("按下方位置在此用户的书签或阅读列表内核对。","Check this profile’s bookmarks or reading list using the location below."),
                _=>t("在此用户的书签管理器中，按目录和网址核对。","Match the folder and URL in this profile’s bookmark manager."),
            };
            let header = div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .flex_shrink_0()
                .bg(rgb(p.header))
                .child(
                    row()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .whitespace_normal()
                                .child(format!("{browser}  /  {profile}  /  {kind}")),
                        )
                        .child(button(
                            "manual-pending",
                            if b.pending {
                                t("显示全部", "Show all")
                            } else {
                                t("只看待办", "Pending only")
                            },
                        )),
                )
                .child(hint(guide))
                .child(meter(g.done, g.indices.len(), p));

            let list = uniform_list(
                "tasks",
                b.visible.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    range
                        .filter_map(|n| this.manual_row(n, p, window, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&b.scroll)
            .flex_1()
            .min_h_0()
            .w_full();
            right = right.child(header).when_else(
                b.visible.is_empty(),
                |v| {
                    v.child(
                        div()
                            .p_5()
                            .text_color(rgb(if g.indices.is_empty() {
                                p.muted
                            } else {
                                p.success
                            }))
                            .child(if g.indices.is_empty() {
                                t(
                                    "当前来源在此范围内没有条目。",
                                    "No items for this source in this view.",
                                )
                            } else {
                                t("这里的待办已完成。", "All done here.")
                            }),
                    )
                },
                |v| v.child(list),
            );
        } else {
            right = right.child(
                div()
                    .p_5()
                    .child(t("此范围没有书签。", "No bookmarks in this scope.")),
            );
        }
        let backup = if b.backed_up {
            t("✓ 已备份原件", "✓ Originals backed up")
        } else {
            t("已备份原件", "Originals backed up")
        };
        let imported = if b.imported {
            t("✓ 已核对迁入结果", "✓ Import verified")
        } else {
            t("已核对迁入结果", "Import verified")
        };
        let notice = if b.excluded {
            t(
                "这些条目不在导出副本中。请先确认备份包含原件。",
                "Excluded items are not in the export. Confirm a backup of the originals.",
            )
        } else {
            t("先确认已备份，或已在新浏览器核对。注意同步也可能移除其他设备的书签。","Confirm a backup or verify the import. Removing synced bookmarks may affect other devices.")
        };

        let gate = |id, name, checked| {
            button(id, name)
                .role(gpui::Role::CheckBox)
                .aria_toggled(if checked {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(checked, |v| {
                    v.bg(rgb(p.tint))
                        .text_color(rgb(p.accent))
                        .border_color(rgb(p.accent))
                })
        };
        let selected = b.picked();
        let sources = b
            .groups
            .iter()
            .filter(|(_, g)| !g.picked.is_empty())
            .count();
        let picked = if l.prefers_chinese() {
            format!("已选 {selected} 条 · {sources} 组")
        } else {
            format!("{selected} selected · {sources} groups")
        };
        let toolbar = row()
            .child(button("manual-all", t("全选本组", "Select group")))
            .child(button("manual-invert", t("反选本组", "Invert group")))
            .when(selected > 0, |v| {
                v.child(button("manual-clear", t("清空选择", "Clear selection")))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(112.))
                    .text_sm()
                    .text_color(rgb(p.accent))
                    .id("task-selection")
                    .role(gpui::Role::Status)
                    .aria_label(picked.clone())
                    .child(picked),
            )
            .when(b.undo.is_some(), |v| {
                v.child(button("manual-undo", t("撤销", "Undo")))
            })
            .when(selected > 0, |v| {
                v.when(!b.pending, |v| {
                    v.child(button("manual-reset", t("恢复待办", "Mark pending")))
                })
                .child(button("manual-done", t("标为已处理", "Mark done")))
            });
        base.capture_any_mouse_down(cx.listener(|this,_,_,_|{this.drag=None;this.suppress_drag_click=false;}))
            .on_mouse_up(gpui::MouseButton::Left,cx.listener(|this,_,_,_|this.drag=None))
            .on_mouse_up_out(gpui::MouseButton::Left,cx.listener(|this,_,_,_|this.drag=None))
            .child(bar)
            .child(row()
                .child(div().min_w_0().flex_1().flex().flex_col().gap_1()
                    .child(div().text_color(rgb(if b.excluded{p.caution}else{p.accent})).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{what} · {total}")))
                    .child(hint(notice)))
                .child(gate("manual-backup",backup,b.backed_up))
                .when(!b.excluded,|v|v.child(gate("manual-imported",imported,b.imported))))
            .child(div().flex().flex_1().min_h_0().gap_3().child(left).child(right))
            .child(toolbar)
            .child(row()
                .child(div().flex_1().min_w_0().child(hint(t("点选或拖选 · Shift 连选 · 空格切换 · 回车标为已处理。只记进度，不删书签。","Click or drag · Shift for range · Space toggles · Enter marks done. Never deletes bookmarks."))))
                .when(!self.message.is_empty(),|v|v.child(div().flex_1().min_w_0().child(self.feedback(p)))))
    }

    fn pick_groups(
        &mut self,
        range: std::ops::Range<usize>,
        all: bool,
        w: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.prompting || range.end > self.board.groups.len() {
            return;
        }
        let active = if range.contains(&self.board.group) {
            self.board.group
        } else {
            range.start
        };
        self.board
            .select_groups(range, if all { Selection::None } else { Selection::All });
        self.select_place(active, w, cx);
    }

    fn select_place(&mut self, n: usize, w: &mut Window, cx: &mut Context<'_, Self>) {
        if n < self.board.groups.len() {
            self.board.group = n;
            self.board.filter();
            self.message.clear();
            w.focus(&self.list_focus, cx);
            cx.notify();
        }
    }
}

fn meter(done: usize, total: usize, p: Palette) -> Div {
    let ratio = (done as f32 / total.max(1) as f32).min(1.);
    div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(rgb(p.border))
        .child(
            div()
                .h_full()
                .w(gpui::relative(ratio))
                .rounded_full()
                .bg(rgb(p.success)),
        )
}

enum Change {
    Forget(Batch),
    Delete(Location),
    Move(Location, PathBuf),
}

impl Workspace {
    pub(super) fn refresh_library(&mut self) {
        self.lib_location = Store::local().and_then(|s| s.location()).map_err(|_| ());
    }
    pub(super) fn storage_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let l = self.prefs.language;
        if self.nav.current != Page::Settings {
            return;
        }
        let Ok(Some(loc)) = self.lib_location.clone() else {
            return;
        };
        match id {
            "library-show" => cx.reveal_path(&loc.path),
            "library-delete" => self.confirm_storage(Change::Delete(loc), window, cx),
            "library-move" => {
                self.prompting = true;
                let pick = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(
                        copy::tr(l, "选择本地私密文件夹", "Choose a private local folder").into(),
                    ),
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = pick.await;
                    let _ = this.update_in(cx, |this, w, cx| {
                        this.prompting = false;
                        match result {
                            Ok(Ok(Some(paths))) if paths.len() == 1 => {
                                this.confirm_storage(Change::Move(loc, paths[0].clone()), w, cx)
                            }
                            Ok(Ok(_)) => {}
                            _ => {
                                this.message =
                                    copy::tr(l, "无法选择文件夹。", "Could not choose a folder.")
                                        .into()
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn confirm_storage(&mut self, change: Change, w: &mut Window, cx: &mut Context<'_, Self>) {
        let l = self.prefs.language;
        let t = move |zh, en| copy::tr(l, zh, en);
        let (title,description,confirm)=match &change{
            Change::Forget(b)=>(t("删除这一批的记录？","Forget this batch?"),
                format!("{} · {}\n{}",b.label,b.created,t("将永久删除本批来源与进度，不会改动浏览器、备份或 HTML。","Permanently removes this checklist only. Browsers, backups and exports are untouched.")),t("删除本批记录","Forget batch")),
            Change::Delete(loc)=>(t("删除整个整理记录库？","Delete all local history?"),
                format!("{}\n{}",loc.path.display(),t("永久删除全部批次、勾选进度与诊断记录。浏览器、导出、备份和检测结果不受影响。以后有新记录时会重建空库。","Permanently deletes all batches, progress and diagnostics. Exports, browsers, backups and checks stay intact. New activity starts a fresh database.")),t("删除记录库","Delete history")),
            Change::Move(_,dest)=>(t("移动整理记录库？","Move history?"),
                format!("{}\n{}",dest.display(),t("包含私人书签和网址。请选择未同步的本地文件夹。验证新库后移除原库，不覆盖已有文件。","Contains private bookmarks and URLs. Use a local unsynced folder. The original is removed after verification. Existing files are not overwritten.")),t("移动","Move")),
        };
        self.prompting = true;
        let answer = w.prompt(
            gpui::PromptLevel::Warning,
            title,
            Some(&description),
            &[t("取消", "Cancel"), confirm],
            cx,
        );

        cx.spawn_in(w,async move|this,cx|{
            let result=if matches!(answer.await,Ok(1)){
                Some(cx.background_executor().spawn(async move{
                    let store=Store::local()?;
                    match change{
                        Change::Forget(b)=>{store.forget(&b.id)?; Ok(0)},
                        Change::Delete(loc)=>{store.relocate(&loc,None)?;Ok(1)},
                        Change::Move(loc,dir)=>{store.relocate(&loc,Some(&dir))?;Ok(2)},
                    }
                }).await)
            }else{None};
            let _=this.update_in(cx,|this,_,cx|{
                this.prompting=false;
                if let Some(result)=result{
                    this.refresh_library();
                    let result:Result<u8>=result;
                    match result{
                        Ok(0)=>this.open_board(None,cx),
                        Ok(1)=>{
                            this.board=Board::default();
                            if !this.is_sample {this.notes.clear();}
                            this.diagnostics=diagnostics::Session::local();
                            this.message=t("已删除整理记录库。","History deleted.").into();
                        }
                        Ok(_)=>this.message=t("已验证并移动记录库。","History verified and moved.").into(),
                        Err(_)=>this.message=t("操作未完成。请检查当前路径、同名文件或磁盘权限，保留现有文件。","Operation incomplete. Check the active location, existing files and permissions. Keep existing copies.").into(),
                    }
                }
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_profile_uses_saved_positions_and_reopens_after_bulk_undo() -> Result<()> {
        use crate::native_sources::Span;
        const ITEMS: usize = 24_000;
        let tmp = tempfile::tempdir()?;
        let store = Store::for_test(tmp.path());
        let path = tmp.path().join("input.html");
        let repeated = r#"<DT><A HREF="https://example.invalid/duplicate">Repeat</A>"#;
        std::fs::write(&path, format!("<DL>{}</DL>", repeated.repeat(ITEMS)))?;
        let mut doc = ReviewDocument::load(&path, None, None)?;
        for (start, profile) in [(0, "Personal"), (ITEMS / 2, "Work")] {
            doc.origins.push(Span {
                start,
                len: ITEMS / 2,
                browser: "Brave".into(),
                profile: profile.into(),
                kind: "reading",
            });
        }
        let audit =
            doc.export_copy(&Default::default(), &tmp.path().join("reviewed.html"), true)?;
        let id = store.record(&doc, &audit)?;
        let mut b = Board::load(&store, Some(&id))?;
        assert_eq!(b.groups.len(), 2);
        b.imported = true;
        b.select_groups(1..2, Selection::All);
        assert_eq!(b.apply(true, false, Some(&store))?, ITEMS / 2);
        let reopened = Board::load(&store, None)?;
        assert_eq!(reopened.groups[0].1.done, 0);
        assert_eq!(reopened.groups[1].1.done, ITEMS / 2);
        b.apply(false, true, Some(&store))?;
        assert_eq!(Board::load(&store, None)?.completed(), 0);
        Ok(())
    }

    #[test]
    fn switching_scope_keeps_the_profile_and_does_not_extend_import_consent() -> Result<()> {
        let mut b = Board::demo();
        b.group = b
            .groups
            .iter()
            .position(|(s, _)| s.profile == "Work (Profile 1)")
            .unwrap();
        b.filter();
        b.pick(0, false);
        assert!(b.apply(true, false, None).is_err());
        b.imported = true;
        b.apply(true, false, None)?;
        assert_eq!(b.completed(), 1);
        assert!(b.entries[0].done && !b.entries[4].done);
        b.pick(1, false);
        b.switch_scope();
        assert_eq!(b.picked(), 0);
        assert!(b.undo.is_none());
        assert_eq!(b.visible, [3]);
        assert_eq!(b.completed(), 0);
        b.pick(0, false);
        assert!(b.apply(true, false, None).is_err());
        b.backed_up = true;
        b.toggle_pending();
        assert_eq!(b.picked(), 0);
        b.pick(0, false);
        b.apply(true, false, None)?;
        assert!(b.visible.is_empty());
        assert_eq!(b.completed(), 1);
        b.toggle_pending();
        b.backed_up = false;
        b.pick(0, false);
        b.apply(false, false, None)?;
        assert_eq!(b.completed(), 0);
        b.entries[3].excluded = false;
        b.regroup();
        assert_eq!(b.groups[b.group].0.profile, "Work (Profile 1)");
        assert!(b.visible.is_empty());
        b.excluded = false;
        b.regroup();
        assert_eq!(b.completed(), 1);
        assert_eq!(b.visible, [0, 1, 2, 3]);
        Ok(())
    }

    #[test]
    fn drag_range_invert_and_browser_selection_respect_filters_and_undo() -> Result<()> {
        let mut b = Board::demo();
        b.backed_up = true;
        b.pick(0, false);
        b.pick(2, true);
        assert_eq!(b.picked(), 3);
        b.pick(1, true);
        assert_eq!(b.picked(), 2);
        b.select_groups(0..1, Selection::Invert);
        assert_eq!(b.picked(), 1);
        b.sweep(0..=2, true);
        b.sweep(1..=2, false);
        assert_eq!(b.picked(), 1);
        assert_eq!(b.apply(true, false, None)?, 1);
        b.toggle_pending();
        b.select_groups(0..2, Selection::All);
        assert_eq!(b.picked(), 5);
        b.select_groups(1..2, Selection::None);
        assert_eq!(b.picked(), 2);
        b.select_groups(1..2, Selection::All);
        assert_eq!(b.apply(true, false, None)?, 5);
        assert!(b.visible.is_empty());
        assert_eq!(b.completed(), 6);
        assert!(!b.entries[3].done && !b.entries[7].done && !b.entries[8].done);
        assert_eq!(b.apply(false, true, None)?, 5);
        assert_eq!(b.completed(), 1);
        assert_eq!(b.visible.len(), 2);
        Ok(())
    }

    #[test]
    fn a_single_profile_combines_both_collections_without_losing_their_identity() {
        let mut b = Board::demo();
        for row in &mut b.entries[4..8] {
            row.source.profile = "Work (Profile 1)".into();
        }
        b.regroup();
        assert_eq!(b.groups[0].0.kind, "mixed");
        assert_eq!(b.visible, [0, 1, 2, 4, 5, 6]);
        assert_eq!(b.entries[4].source.kind, "reading");
        assert_eq!(b.entries[0].source.kind, "bookmarks");
    }
}

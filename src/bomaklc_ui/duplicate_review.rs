use super::{duplicates::DuplicateRule, *};

impl Workspace {
    pub(super) fn duplicate_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let rule = match id {
            "dup-first" => DuplicateRule::First,
            "dup-short" => DuplicateRule::ShortestFolder,
            "dup-long" => DuplicateRule::LongestFolder,
            "dup-random" => DuplicateRule::Random,
            "dup-folder" => {
                let chooser = folder_chooser::FolderChooser::new(cx);
                window.focus(&chooser.focus, cx);
                self.folder_chooser = Some(chooser);
                cx.notify();
                return;
            }
            "dup-invert" => {
                let previous = std::mem::take(&mut self.selected);
                self.select_visible(true);
                self.selected.retain(|id| !previous.contains(id));
                self.message = copy::tr(
                    self.prefs.language,
                    "已反选当前重复列表，审阅决定未改变。",
                    "Inverted the duplicate list selection; review decisions are unchanged.",
                )
                .into();
                window.focus(&self.list_focus, cx);
                cx.notify();
                return;
            }
            "dup-keep-only" => return self.preview_duplicate_decisions(window, cx),
            _ => return,
        };
        self.select_by_rule(rule, window, cx);
    }

    fn select_by_rule(
        &mut self,
        rule: DuplicateRule,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(doc) = &self.doc else { return };
        self.selected = self.duplicates.choose(doc, &rule);
        self.selection_range.reset();
        self.drag = None;
        let matched = self.selected.len();
        let skipped = self.duplicates.groups - matched;
        self.message = if self.prefs.language.prefers_chinese() {
            format!("已在 {matched} 组中各勾选一条；{skipped} 组不匹配。仅更改勾选，尚未应用规则。")
        } else {
            format!("Picked one in each of {matched} groups; {skipped} unmatched. Only the selection changed.")
        };
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub(super) fn choose_duplicate_folder(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(path) = self.duplicates.folders.get(index).cloned() else {
            return;
        };
        self.folder_chooser = None;
        self.select_by_rule(DuplicateRule::ExactFolder(path), window, cx);
    }

    pub(super) fn close_folder_chooser(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.folder_chooser = None;
        window.focus(&self.controls["dup-folder"], cx);
        cx.notify();
    }

    fn preview_duplicate_decisions(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(doc) = &self.doc else { return };
        let plan = self
            .duplicates
            .keep_only_plan(doc, &self.selected, &self.decisions);
        let lang = self.prefs.language;
        let (groups, kept, removed) = (plan.eligible_groups, plan.kept, plan.removals);
        let (none, multi, protected) = (
            plan.skipped_none,
            plan.skipped_multiple,
            plan.skipped_protected,
        );
        let summary = if lang.prefers_chinese() {
            format!("处理 {groups} 组：保留 {kept} 条，从新 HTML 移除 {removed} 条。跳过：未勾选 {none} 组、多选 {multi} 组、另有已标记保留项 {protected} 组。")
        } else {
            format!("{groups} groups: keep {kept}, remove {removed} from the new HTML. Skipped: {none} unselected, {multi} with multiple picks, {protected} with another protected copy.")
        };
        if plan.changes.is_empty() {
            self.message = format!(
                "{} {summary}",
                copy::tr(lang, "无需更改。", "No changes needed.")
            );
            cx.notify();
            return;
        }
        self.prompting = true;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            copy::tr(
                lang,
                "仅保留每组勾选的一条？",
                "Keep only the picked copy in each group?",
            ),
            Some(&summary),
            &[
                copy::tr(lang, "取消", "Cancel"),
                copy::tr(lang, "应用标记", "Apply marks"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, _, cx| {
                this.prompting = false;
                if confirmed {
                    this.undo.push(this.decisions.clone());
                    plan.apply(&mut this.decisions);
                    this.update_mark_counts();
                    this.message = format!(
                        "{} {summary}",
                        copy::tr(
                            lang,
                            "已应用，可撤销。",
                            "Marks applied; Undo is available."
                        )
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
}

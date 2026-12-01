use super::*;

pub(super) struct FolderChooser {
    pub(super) focus: gpui::FocusHandle,
    active: usize,
    scroll: gpui::UniformListScrollHandle,
}

impl FolderChooser {
    pub(super) fn new(cx: &mut Context<'_, Workspace>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            active: 0,
            scroll: gpui::UniformListScrollHandle::new(),
        }
    }
}

impl Workspace {
    fn folder_chooser_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(chooser) = self.folder_chooser.as_mut() else {
            return;
        };
        let count = self.duplicates.folders.len();
        match event.keystroke.key.as_str() {
            "escape" => self.close_folder_chooser(window, cx),
            "enter" | "space" if count > 0 => {
                let index = chooser.active;
                self.choose_duplicate_folder(index, window, cx);
            }
            key @ ("up" | "down" | "home" | "end") if count > 0 => {
                chooser.active = match key {
                    "up" => chooser.active.saturating_sub(1),
                    "down" => (chooser.active + 1).min(count - 1),
                    "home" => 0,
                    _ => count - 1,
                };
                chooser
                    .scroll
                    .scroll_to_item(chooser.active, gpui::ScrollStrategy::Nearest);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_folder_chooser(
        &self,
        chooser: &FolderChooser,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> gpui::Div {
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
        let lang = self.prefs.language;
        let active = chooser.active;
        let count = self.duplicates.folders.len();
        let rows = uniform_list(
            "duplicate-folder-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let path = this.duplicates.folders.get(index)?;
                        let label = if path.is_empty() {
                            copy::tr(lang, "根目录", "Root").to_owned()
                        } else {
                            path.join(" / ")
                        };
                        let weak = cx.entity().downgrade();
                        Some(
                            div()
                                .id(("duplicate-folder", index))
                                .role(gpui::Role::Button)
                                .aria_label(label.clone())
                                .aria_position_in_set(index + 1)
                                .aria_size_of_set(count)
                                .when(index == active, |v| v.aria_active_descendant())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_duplicate_folder(index, window, cx)
                                }))
                                .on_a11y_action(
                                    gpui::AccessibleAction::Click,
                                    move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.choose_duplicate_folder(index, window, cx)
                                        });
                                    },
                                )
                                .w_full()
                                .h(px(44.))
                                .px_3()
                                .flex()
                                .items_center()
                                .border_b_1()
                                .border_color(rgb(border))
                                .when(index == active, |v| {
                                    v.bg(rgb(if dark { 0x34435a } else { 0xe1ebf7 }))
                                })
                                .cursor_pointer()
                                .child(div().w_full().truncate().child(label)),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&chooser.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let weak = cx.entity().downgrade();
        div().size_full().track_focus(&chooser.focus).on_key_down(cx.listener(Self::folder_chooser_key_down))
            .p_5().flex().flex_col().gap_3().bg(rgb(bg)).text_color(rgb(ink))
            .child(div().text_2xl().font_weight(gpui::FontWeight::BOLD).child(copy::tr(lang, "选择书签文件夹", "Choose a bookmark folder")))
            .child(div().text_sm().text_color(rgb(muted)).child(copy::tr(lang, "使用方向键、Home 或 End 浏览，按 Enter 或空格选择，Esc 返回。", "Use arrow keys, Home or End to browse; press Enter or Space to choose, or Esc to go back.")))
            .child(div().id("duplicate-folder-current").max_h(px(72.)).overflow_y_scroll().text_sm().child(self.duplicates.folders.get(active).map(|path| if path.is_empty() { copy::tr(lang, "根目录", "Root").to_owned() } else { path.join(" / ") }).unwrap_or_default()))
            .child(div().id("duplicate-folder-catalog").role(gpui::Role::List).aria_label(copy::tr(lang,"重复书签所在的文件夹","Folders containing duplicate bookmarks")).flex().flex_col().flex_1().min_h_0().bg(rgb(panel)).border_1().border_color(rgb(border)).child(rows))
            .child(div().id("duplicate-folder-cancel").role(gpui::Role::Button).aria_label(copy::tr(lang, "返回", "Back"))
                .on_click(cx.listener(|this, _, window, cx| this.close_folder_chooser(window, cx)))
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| { let _ = weak.update(cx, |this, cx| this.close_folder_chooser(window, cx)); })
                .px_3().py_2().rounded_md().bg(rgb(panel)).border_1().border_color(rgb(border)).cursor_pointer().child(copy::tr(lang, "返回", "Back")))
    }
}

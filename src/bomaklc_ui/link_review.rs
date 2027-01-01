//! Per-occurrence link review. Notes never modify a verdict or export decision.
use super::*;
use crate::health::review::ReviewItem;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Rating {
    Reachable,
    NotFound,
    Missing,
    Restricted,
    Unavailable,
}

impl Rating {
    pub fn label(self, l: LanguageChoice) -> &'static str {
        match self {
            Self::Reachable => copy::tr(l, "可访问", "Reachable"),
            Self::NotFound => copy::tr(l, "404 未找到", "404 Not found"),
            Self::Missing => copy::tr(l, "内容不存在", "Content missing"),
            Self::Restricted => copy::tr(l, "需登录或授权", "Login required"),
            Self::Unavailable => copy::tr(l, "无法访问", "Unreachable"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Note {
    pub rating: Rating,
    pub at: chrono::DateTime<chrono::Utc>,
}

pub(super) type Notes = BTreeMap<usize, Note>;

impl Workspace {
    pub(super) fn health_cell(&self, item: &ReviewItem, p: Palette) -> (String, gpui::Div) {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let live = self.live.pages.get(&item.url);
        let (label, code) = automatic(item, live, l);
        let kind = live.map_or_else(
            || health_label(item, chrono::Utc::now()),
            |s| s.kind.label(),
        );
        let tone = match kind {
            "Live" | "Recovered" => p.success,
            "Confirmed dead" => p.danger,
            "Untested" => p.muted,
            _ => p.caution,
        };
        let origin = if live.is_some() && self.is_sample {
            t("演示", "Demo")
        } else if live.is_some() {
            t("实时", "Live")
        } else if self.health.active() && item.last_checked_at.is_some() {
            t("上次", "Prior")
        } else {
            t("自动", "Auto")
        };
        let pending = live.is_none() && self.health.active() && kind == "Untested";
        let title = if pending {
            t("等待检测", "Waiting").to_owned()
        } else if kind == "Untested" {
            label.to_owned()
        } else {
            format!("{origin} · {label}")
        };
        let reused = live.map_or_else(
            || item.evidence.iter().any(|e| e.backend == "green_memory"),
            |s| s.reused,
        );
        let time = if live.is_some() {
            String::new()
        } else {
            item.last_checked_at
                .as_ref()
                .map(|s| {
                    chrono::DateTime::parse_from_rfc3339(s)
                        .map(|at| {
                            at.with_timezone(&chrono::Local)
                                .format("%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|_| t("时间无效", "Invalid time").to_owned())
                })
                .unwrap_or_default()
        };
        let detail = [
            code.map(|c| format!("HTTP {c}")).unwrap_or_default(),
            if reused {
                t("沿用", "Reused").to_owned()
            } else {
                time
            },
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let manual = self
            .notes
            .get(&item.id)
            .map(|n| format!("{} · {}", t("人工", "Manual"), n.rating.label(l)));
        let description = [
            title.as_str(),
            detail.as_str(),
            manual.as_deref().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        let dot = div().rounded_full().bg(rgb(tone));
        let marker = if live.is_some_and(|s| s.arrived.elapsed().as_millis() < 480) {
            dot.with_animation(
                ("live-dot", item.id),
                gpui::Animation::new(std::time::Duration::from_millis(420)),
                |v, x| {
                    v.size(px(7. + 4. * (1. - x).powi(3)))
                        .opacity(0.72 + 0.28 * x)
                },
            )
            .into_any_element()
        } else {
            dot.size(px(7.)).into_any_element()
        };
        let cell = div()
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
                        div()
                            .size(px(11.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(marker),
                    )
                    .child(div().text_color(rgb(tone)).truncate().child(title)),
            )
            .when(manual.is_some() || !detail.is_empty(), |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if manual.is_some() { p.accent } else { p.muted }))
                        .truncate()
                        .child(manual.unwrap_or(detail)),
                )
            });
        (description, cell)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    History,
    HistoryPrevious,
    HistoryNext,
    HistoryBack,
    Mark(Rating),
    Clear,
}

pub(super) struct Menu {
    id: usize,
    pos: gpui::Point<gpui::Pixels>,
    options: Vec<Action>,
    cursor: usize,
    history: Option<HistoryView>,
}

struct HistoryView {
    offset: usize,
    result: Option<Result<crate::native_history::HistoryPage, String>>,
}

fn history_available(verified: bool, sample: bool, has_scan: bool) -> bool {
    verified && !sample && has_scan
}

// Only a user's explicit action may send a web link to the OS. Never hand
// imported file, script, custom protocol or embedded credentials to a handler.
fn web_link(raw: &str) -> Option<reqwest::Url> {
    if raw.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, tgt) = raw.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") || tgt.starts_with('/') {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    let host = url.host_str()?.trim_end_matches('.');
    if host.is_empty()
        || host == "onion"
        || host.ends_with(".onion")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

pub(super) fn automatic(
    item: &ReviewItem,
    live: Option<&live::Signal>,
    l: LanguageChoice,
) -> (&'static str, Option<u16>) {
    let (kind, code, blocked) = if let Some(s) = live {
        (s.kind.label(), s.status, s.blocked)
    } else {
        (
            health_label(item, chrono::Utc::now()),
            item.evidence
                .iter()
                .rev()
                .find_map(|e| u16::try_from(e.status_code?).ok()),
            item.evidence.iter().any(|e| {
                e.error_kind
                    .as_deref()
                    .is_some_and(|e| e.starts_with("SecurityBlocked:"))
            }),
        )
    };
    let t = |zh, en| copy::tr(l, zh, en);
    let label = match (kind, blocked, code) {
        ("Protected", true, _) => t("安全策略拦截", "Safety block"),
        ("Protected", _, Some(401)) => t("需要登录", "Login required"),
        ("Protected", _, Some(403)) => t("拒绝自动访问", "Access denied"),
        ("Protected", _, Some(407)) => t("代理需认证", "Proxy sign-in"),
        ("Protected", _, Some(429)) => t("请求受限", "Rate limited"),
        ("Protected", _, Some(503)) => t("服务暂不可用", "Unavailable"),
        ("Protected", _, Some(520..=527)) => t("网关异常", "Gateway issue"),
        ("Protected", _, _) => t("访问受限", "Restricted"),
        _ => copy::text(l, kind),
    };
    (label, code)
}

impl Workspace {
    pub(super) fn show_link_menu(
        &mut self,
        row: usize,
        point: Option<gpui::Point<gpui::Pixels>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.busy || self.prompting || self.nav.current != Page::Review {
            return;
        }
        let Some(id) = self.document_index(row) else {
            return;
        };
        let Some(item) = self.doc.as_ref().and_then(|d| d.items.get(id)) else {
            return;
        };
        let mut options = Vec::new();
        if !self.is_sample && web_link(&item.url).is_some() {
            options.push(Action::Open)
        }
        if history_available(
            self.health.phase == health_check::Phase::Verified,
            self.is_sample,
            self.scan.is_some(),
        ) {
            options.push(Action::History);
        }
        options.extend(
            [
                Rating::Reachable,
                Rating::NotFound,
                Rating::Missing,
                Rating::Restricted,
                Rating::Unavailable,
            ]
            .map(Action::Mark),
        );
        if self.notes.contains_key(&id) {
            options.push(Action::Clear)
        }
        self.cursor = row;
        self.drag = None;
        let size = window.viewport_size();
        let pos =
            point.unwrap_or_else(|| gpui::point(size.width - px(342.), size.height - px(454.)));
        self.link_menu = Some(Menu {
            id,
            pos,
            options,
            cursor: 0,
            history: None,
        });
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub(super) fn open_current(&mut self, cx: &mut Context<'_, Self>) {
        let Some(item) = self
            .doc
            .as_ref()
            .and_then(|d| d.items.get(self.document_index(self.cursor)?))
        else {
            return;
        };
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        self.message = if self.is_sample {
            t(
                "示例只演示操作，不会打开网页。",
                "Sample links stay offline.",
            )
        } else if let Some(url) = web_link(&item.url) {
            cx.open_url(url.as_str());
            t(
                "看完网页后，点「人工复核」记录结果。",
                "After viewing the page, choose Manual review to record what you saw.",
            )
        } else {
            t(
                "只能打开不含账号密码的 HTTP 或 HTTPS 网页。",
                "Only HTTP or HTTPS links without credentials can be opened.",
            )
        }
        .into();
        cx.notify();
    }

    fn perform_link(&mut self, action: Action, w: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(menu) = self.link_menu.take() else {
            return;
        };
        w.focus(&self.list_focus, cx);
        cx.notify();
        let id = menu.id;
        if self.document_index(self.cursor) != Some(id)
            || self.nav.current != Page::Review
            || !menu.options.contains(&action)
        {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let note = match action {
            Action::History | Action::HistoryPrevious | Action::HistoryNext => {
                let offset = match action {
                    Action::History => 0,
                    Action::HistoryPrevious => menu.history.as_ref().map_or(0, |h| {
                        h.offset.saturating_sub(crate::native_history::PAGE_SIZE)
                    }),
                    Action::HistoryNext => menu
                        .history
                        .as_ref()
                        .map_or(0, |h| h.offset + crate::native_history::PAGE_SIZE),
                    _ => unreachable!(),
                };
                let Some(scan) = self.scan.as_ref() else {
                    return;
                };
                if !history_available(
                    self.health.phase == health_check::Phase::Verified,
                    self.is_sample,
                    true,
                ) {
                    return;
                }
                let path = scan.db();
                let Some(item) = doc.items.get(id) else {
                    return;
                };
                let url = item.url.clone();
                let mut menu = menu;
                menu.history = Some(HistoryView {
                    offset,
                    result: None,
                });
                menu.options = vec![Action::HistoryBack];
                menu.cursor = 0;
                self.link_menu = Some(menu);
                cx.spawn(async move |this, cx| {
                    let db_path = path.clone();
                    let selected_url = url.clone();
                    let result = cx
                        .background_spawn(async move {
                            crate::native_history::load_page(&db_path, &selected_url, offset)
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if !history_available(
                            this.health.phase == health_check::Phase::Verified,
                            this.is_sample,
                            this.scan.is_some(),
                        ) || this.scan.as_ref().map(ScanHandle::db).as_ref() != Some(&path)
                            || this
                                .doc
                                .as_ref()
                                .and_then(|d| d.items.get(id))
                                .map(|i| i.url.as_str())
                                != Some(url.as_str())
                        {
                            return;
                        }
                        let Some(menu) = this.link_menu.as_mut().filter(|m| m.id == id) else {
                            return;
                        };
                        let Some(history) = menu
                            .history
                            .as_mut()
                            .filter(|h| h.offset == offset && h.result.is_none())
                        else {
                            return;
                        };
                        if offset > 0 {
                            menu.options.insert(0, Action::HistoryPrevious);
                        }
                        if result.as_ref().is_ok_and(|p| p.has_more) {
                            menu.options
                                .insert(menu.options.len() - 1, Action::HistoryNext);
                        }
                        history.result = Some(result);
                        cx.notify();
                    });
                })
                .detach();
                return;
            }
            Action::HistoryBack => {
                return self.show_link_menu(self.cursor, Some(menu.pos), w, cx);
            }
            Action::Open => {
                // Leave the assessment choices ready when the user returns.
                // Opening a page alone is never a successful manual check.
                self.link_menu = Some(menu);
                return self.open_current(cx);
            }
            Action::Mark(rating) => Some(Note {
                rating,
                at: chrono::Utc::now(),
            }),
            Action::Clear => None,
        };
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        if !self.is_sample
            && history::Store::local()
                .and_then(|s| s.save_link_notes(&doc.input_hash, &[(id, note)]))
                .is_err()
        {
            self.message = t(
                "无法保存人工复核，原标记未改变。请检查设置中的记录库。",
                "Could not save. Previous assessment unchanged. Check History in Settings.",
            )
            .into();
            return;
        }
        if let Some(note) = note {
            self.notes.insert(id, note);
            self.message = t(
                "已标记人工结果。自动检测和导出决定未改变。",
                "Manual result recorded. Automatic evidence and export decision unchanged.",
            )
            .into();
        } else {
            self.notes.remove(&id);
            self.message = t("已清除人工结果。", "Manual result cleared.").into();
        }
    }

    pub(super) fn link_key(
        &mut self,
        e: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(menu) = &mut self.link_menu else {
            return false;
        };
        let count = menu.options.len();
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" => self.link_menu = None,
            "up" => menu.cursor = (menu.cursor + count - 1) % count,
            "down" => menu.cursor = (menu.cursor + 1) % count,
            "tab" => {
                menu.cursor = if k.modifiers.shift {
                    (menu.cursor + count - 1) % count
                } else {
                    (menu.cursor + 1) % count
                }
            }
            "enter" | "space" if !k.modifiers.modified() => {
                let action = menu.options[menu.cursor];
                self.perform_link(action, w, cx)
            }
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn link_popup(
        &self,
        p: Palette,
        cx: &Context<'_, Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.link_menu.as_ref()?;
        let item = self.doc.as_ref()?.items.get(menu.id)?;
        let note = self.notes.get(&menu.id);
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let live = self.live.pages.get(&item.url);
        let (auto, code) = automatic(item, live, l);
        let source = if self.is_sample {
            t("离线演示", "Demo")
        } else if live.is_some() {
            t("实时 · 待核对", "Live · provisional")
        } else if self.health.active() && item.last_checked_at.is_some() {
            t("上次检测", "Prior check")
        } else {
            t("自动检测", "Automatic")
        };
        let status = format!(
            "{source} · {auto}{}",
            code.map(|v| format!(" · HTTP {v}")).unwrap_or_default()
        );
        let title = row_title(&item.title, l);
        let mut panel = div()
            .id("review-menu")
            .occlude()
            .w(px(306.))
            .bg(rgb(p.panel))
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.border))
            .shadow_lg()
            .p_2()
            .text_sm()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.link_menu = None;
                cx.notify();
            }))
            .child(
                div()
                    .px_2()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .when_some(
                web_link(&item.url).and_then(|url| url.host_str().map(str::to_owned)),
                |v, host| {
                    v.child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .truncate()
                            .child(host),
                    )
                },
            )
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .truncate()
                    .text_color(rgb(p.muted))
                    .child(status),
            );

        if let Some(history) = &menu.history {
            panel = panel.child(div().px_2().text_xs().child(t(
                "当前批次 · 只读，不发起请求",
                "Current batch · read-only, no requests",
            )));
            let mut list = div()
                .id("link-history-scroll")
                .max_h(px(340.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2();
            match &history.result {
                None => list = list.child(t("正在读取…", "Loading…")),
                Some(Err(_)) => {
                    list = list.child(t(
                        "无法读取此批次的历史。",
                        "Could not read this batch's history.",
                    ))
                }
                Some(Ok(page)) => {
                    if page.legacy && !page.records.is_empty() {
                        list = list.child(t(
                            "旧库：只有检测记录，不能确认扫描批次。",
                            "Legacy database: checks only; scan membership is unknown.",
                        ));
                    }
                    if page.records.is_empty() {
                        list = list.child(t("没有此网址的记录。", "No records for this URL."));
                    }
                    for record in &page.records {
                        let state = if record.completed == Some(false) {
                            t("未完成", "Incomplete")
                        } else {
                            match record.activity {
                                crate::native_history::Activity::Fresh => t("实测", "Fresh"),
                                crate::native_history::Activity::Reused => t("沿用", "Reused"),
                                crate::native_history::Activity::Pending => {
                                    t("未完成", "Incomplete")
                                }
                                crate::native_history::Activity::Unknown => {
                                    t("来源未知", "Origin unknown")
                                }
                            }
                        };
                        let mut row = div().px_2().text_xs().child(format!(
                            "{} · {} · {}",
                            record.recorded_at.as_deref().unwrap_or("?"),
                            state,
                            record.verdict.as_deref().unwrap_or("—")
                        ));
                        if record.conflicting {
                            row = row.child(t(" · 别名结果不一致", " · Alias results differ"));
                        }
                        if record.partial {
                            row = row.child(t(" · 部分范围", " · Partial scope"));
                        }
                        for observation in &record.observations {
                            let reused = observation["cache_hit"].as_bool() == Some(true)
                                || observation["request_method"].as_str() == Some("REUSE")
                                || observation["backend"].as_str() == Some("same_day_resume");
                            let origin = if reused {
                                t("沿用证据", "Reused evidence")
                            } else if observation["actual_request"].as_str() == Some("yes") {
                                t("实测证据", "Fresh evidence")
                            } else {
                                t("证据来源未知", "Evidence origin unknown")
                            };
                            row = row.child(div().text_color(rgb(p.muted)).child(format!(
                                    "{} · {} · {}{}",
                                    origin,
                                    observation["finished_at"].as_str().unwrap_or("?"),
                                    observation["backend"].as_str().unwrap_or("?"),
                                    observation["status_code"]
                                        .as_u64()
                                        .map(|c| format!(" · HTTP {c}"))
                                        .unwrap_or_default()
                                )));
                        }
                        list = list.child(row);
                    }
                }
            }
            panel = panel.child(list);
        }

        if menu.history.is_none() && !menu.options.contains(&Action::Open) {
            panel = panel.child(div().text_xs().px_2().text_color(rgb(p.muted)).child(
                if self.is_sample {
                    t(
                        "示例不打开网页，标记不保存。",
                        "Offline sample. Ratings are temporary.",
                    )
                } else {
                    t(
                        "此地址不支持在浏览器中打开。",
                        "Cannot open this address in a browser.",
                    )
                },
            ));
        }
        for (idx, &action) in menu.options.iter().enumerate() {
            if action == Action::Mark(Rating::Reachable) {
                let label = if let Some(n) = note {
                    format!(
                        "{} · {}",
                        t("人工复核", "Manual review"),
                        n.at.with_timezone(&chrono::Local).format("%m-%d %H:%M")
                    )
                } else {
                    t(
                        "人工复核 · 记录你看到的结果",
                        "Manual review · What did you see?",
                    )
                    .to_owned()
                };
                panel = panel.child(
                    div()
                        .mt_1()
                        .pt_2()
                        .px_2()
                        .border_t_1()
                        .border_color(rgb(p.line))
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child(label),
                );
            }
            let (label, icon, tone) = match action {
                Action::Open => (t("在浏览器中打开", "Open in browser"), "external", p.accent),
                Action::History => (
                    t("查看此网址的历史", "View history for this URL"),
                    "previous",
                    p.accent,
                ),
                Action::HistoryPrevious => (t("上一页", "Previous page"), "previous", p.accent),
                Action::HistoryNext => (t("下一页", "Next page"), "next", p.accent),
                Action::HistoryBack => (t("返回", "Back"), "previous", p.accent),
                Action::Mark(rating) => (
                    rating.label(l),
                    "manual",
                    match rating {
                        Rating::Reachable => p.success,
                        Rating::NotFound | Rating::Missing => p.danger,
                        _ => p.caution,
                    },
                ),
                Action::Clear => (t("清除人工标记", "Clear manual result"), "undo", p.muted),
            };
            let checked = note.is_some_and(|n| action == Action::Mark(n.rating));
            let weak = cx.entity().downgrade();
            let name = if checked {
                format!("{label} · {}", t("已标记", "Marked"))
            } else {
                label.to_string()
            };
            panel = panel.child(
                div()
                    .id(("link-action", idx))
                    .role(gpui::Role::Button)
                    .aria_label(name)
                    .flex()
                    .items_center()
                    .min_h(px(32.))
                    .rounded_md()
                    .px_2()
                    .gap_2()
                    .cursor_pointer()
                    .when(idx == menu.cursor, |v| {
                        v.bg(rgb(p.tint)).aria_active_descendant()
                    })
                    .hover(|v| v.bg(rgb(p.header)))
                    .child(if matches!(action, Action::Mark(_)) {
                        div()
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().rounded_full().size(px(7.)).bg(rgb(tone)))
                            .into_any_element()
                    } else {
                        pages::symbol(icon, tone).into_any_element()
                    })
                    .child(div().flex_1().child(label))
                    .when(checked, |v| v.child(pages::symbol("tick", p.accent)))
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.perform_link(action, window, cx)
                        }),
                    )
                    .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.perform_link(action, window, cx));
                    }),
            );
        }
        panel = panel.when(menu.history.is_none(), |panel| {
            panel.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child(t(
                        "仅记录人工判断，不改变导出决定。",
                        "Separate from the scan and export decision.",
                    )),
            )
        });
        Some(gpui::deferred(
            gpui::anchored()
                .position(menu.pos)
                .snap_to_window_with_margin(px(10.))
                .child(panel),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_requires_a_verified_non_sample_batch() {
        assert!(history_available(true, false, true));
        assert!(!history_available(false, false, true));
        assert!(!history_available(true, true, true));
        assert!(!history_available(true, false, false));
    }
    #[test]
    fn explains_limits_without_calling_them_dead() -> anyhow::Result<()> {
        use crate::health::review::ReviewEvidence;
        let root = tempfile::tempdir()?;
        let path = root.path().join("source.html");
        std::fs::write(&path, "<DL><A HREF='https://fixture.test/'>Link</A></DL>")?;
        let mut doc = ReviewDocument::load(&path, None, None)?;
        let item = &mut doc.items[0];
        item.verdict = "protected".into();
        for (code, reason) in [
            (401, "需要登录"),
            (403, "拒绝自动访问"),
            (407, "代理需认证"),
            (429, "请求受限"),
            (503, "服务暂不可用"),
            (522, "网关异常"),
        ] {
            item.evidence.push(ReviewEvidence {
                status_code: Some(i64::from(code)),
                ..Default::default()
            });
            assert_eq!(
                automatic(item, None, LanguageChoice::SimplifiedChinese),
                (reason, Some(code))
            );
        }
        item.evidence.push(ReviewEvidence {
            error_kind: Some("SecurityBlocked: test".into()),
            ..Default::default()
        });
        assert_eq!(
            automatic(item, None, LanguageChoice::English).0,
            "Safety block"
        );
        assert_eq!(item.verdict, "protected");
        Ok(())
    }

    #[test]
    fn only_explicit_web_addresses_are_opened() {
        let url = "https://example.test/a%20b?q=test#here";
        assert_eq!(web_link(url).unwrap().as_str(), url);
        for raw in [
            "javascript:alert(1)",
            "data:text/html,test",
            "file:///tmp/test",
            "ssh://test/",
            "https://x:y@example.test",
            "https://a.onion./x",
            "https://a\n.example.test",
            "https:///example.test",
            "https://example.test\\@host.test",
            "//example.test/",
        ] {
            assert!(web_link(raw).is_none(), "{raw}");
        }
    }
    #[test]
    fn manual_notes_survive_reopen_without_leaks() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = || history::Store::for_test(tmp.path());
        let note = Note {
            rating: Rating::Missing,
            at: chrono::Utc::now(),
        };
        let other = Note {
            rating: Rating::Reachable,
            ..note
        };
        assert!(store().link_notes("one")?.is_empty());
        store().save_link_notes("one", &[(2, Some(note))])?;
        assert_eq!(store().link_notes("one")?, BTreeMap::from([(2, note)]));
        assert!(store().link_notes("two")?.is_empty());
        store().save_link_notes("one", &[(1, Some(note)), (2, Some(other))])?;
        assert_eq!(store().link_notes("one")?[&2], other);
        store().save_link_notes("one", &[(2, None)])?;
        assert_eq!(store().link_notes("one")?, BTreeMap::from([(1, note)]));
        assert!(store().batches()?.is_empty());
        Ok(())
    }
}

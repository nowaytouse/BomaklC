//! The supervisor owns the scan. The UI only observes its local files, and
//! swaps in evidence after the exit receipt, plan and original review agree.
use super::*;
use crate::native_scan::ScanStatus;
use gpui::{Div, Stateful};

#[derive(Default, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Idle,
    Starting,
    LaunchFailed(Hint),
    Running(ScanStatus),
    Unreadable,
    Failed(ScanStatus),
    Detached,
    Verifying,
    Verified,
    DemoDone,
    Unverified,
}

#[derive(PartialEq, Eq)]
pub(super) enum Hint {
    Proxy,
    Conflict,
    Input,
    MissingEngine,
    Other,
}

pub(super) fn launch_hint(error: &anyhow::Error) -> Hint {
    let detail = format!("{error:#}");
    if detail.contains("Local proxy") {
        Hint::Proxy
    } else if detail.contains("existing bsync") {
        Hint::Conflict
    } else if detail.contains("Input changed") {
        Hint::Input
    } else if detail.contains("engine is missing") || detail.contains("Python 3") {
        Hint::MissingEngine
    } else {
        Hint::Other
    }
}

#[derive(Default)]
pub(super) struct Display {
    pub phase: Phase,
    pub live: usize,
    pub uncertain: usize,
    pub dead: usize,
    pub untested: usize,
}

fn uncertain(label: &str) -> bool {
    !matches!(label, "Live" | "Recovered" | "Confirmed dead" | "Untested")
}

impl Display {
    pub fn summarize(&mut self, doc: &ReviewDocument) {
        let mut counts = Self::default();
        let now = chrono::Utc::now();
        for item in &doc.items {
            match health_label(item, now) {
                "Live" | "Recovered" => counts.live += 1,
                "Confirmed dead" => counts.dead += 1,
                "Untested" => counts.untested += 1,
                _ => counts.uncertain += 1,
            }
        }
        counts.phase = std::mem::take(&mut self.phase);
        *self = counts;
    }

    pub fn active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting | Phase::Running(_) | Phase::Unreadable | Phase::Verifying
        )
    }

    pub fn needs_refresh(&self) -> bool {
        matches!(self.phase, Phase::Unreadable | Phase::Unverified)
    }

    pub fn fraction(&self) -> Option<f32> {
        let Phase::Running(status) = &self.phase else {
            return None;
        };
        let (done, total) = (status.completed?, status.total?);
        if total == 0 || done > total {
            return None;
        }
        Some(done as f32 / total as f32)
    }

    pub fn label(&self, language: LanguageChoice) -> String {
        let t = |zh, en| copy::tr(language, zh, en);
        match &self.phase {
            Phase::Idle => t("尚未检测", "Not checked"),
            Phase::DemoDone => t("演示结束 · 未联网", "Demo complete · offline"),
            Phase::Starting => t("准备检测…", "Preparing…"),
            Phase::Running(s) if s.state == "completed" => t("正在保存结果…", "Saving results…"),
            Phase::Running(s) if s.state == "aborted" => {
                t("检测中断，等待退出记录", "Interrupted · awaiting receipt")
            }
            Phase::Running(s) if s.total.is_some() => {
                return copy::progress(
                    language,
                    &s.state,
                    &s.phase,
                    s.completed.unwrap_or(0),
                    s.total,
                );
            }
            Phase::Running(_) => t("正在整理检测网址…", "Preparing links…"),
            Phase::Verifying => t("正在核对检测结果…", "Verifying results…"),
            Phase::Detached => t("检测结束 · 打开后核对结果", "Finished · open to verify"),
            Phase::Verified if self.live + self.uncertain + self.dead == 0 => {
                t("没有可检测的网页链接", "No eligible web links")
            }
            Phase::Verified => t("检测完成 · 结果已核对", "Check complete · verified"),
            Phase::Unreadable => t(
                "暂时无法读取进度，请刷新状态。",
                "Progress unavailable. Refresh status.",
            ),
            Phase::Unverified => t(
                "结果未通过核对，原审阅未更改。",
                "Results not verified. Review unchanged.",
            ),
            Phase::LaunchFailed(Hint::Proxy) => t(
                "本地代理未连接。请启动代理，或在设置中更改连接方式。",
                "Local proxy unavailable. Start it or change the route in Settings.",
            ),
            Phase::LaunchFailed(Hint::Conflict) => t(
                "已有检测运行中，请等它结束。",
                "Another check is active. Wait for it to finish.",
            ),
            Phase::LaunchFailed(Hint::Input) => t(
                "导入后文件有变化，请重新导入。",
                "The file changed. Import it again.",
            ),
            Phase::LaunchFailed(Hint::MissingEngine) => t(
                "缺少检测程序或 Python 3。请检查安装。",
                "Check engine or Python 3 missing. Check the installation.",
            ),
            Phase::LaunchFailed(Hint::Other) => t(
                "未能启动。请检查文件权限和可用空间。",
                "Could not start. Check file access and free space.",
            ),
            Phase::Failed(s) => match s.failure.as_deref() {
                Some("legacy_html") => t(
                    "旧版无法解析这份书签。可直接重试，无需重新导入。",
                    "The old reader rejected this file. Retry without importing again.",
                ),
                Some("bookmark_input") => t(
                    "无法读取书签副本。请检查文件是否完整。",
                    "Cannot read the bookmark copy. Check the file.",
                ),
                Some("dns_policy") => t(
                    "DNS 配置不可用，请检查网络设置。",
                    "DNS configuration unavailable. Check network settings.",
                ),
                _ if s
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("Local proxy")) =>
                {
                    t(
                        "本地代理不可用，请检查网络设置。",
                        "Local proxy unavailable. Check network settings.",
                    )
                }
                _ => {
                    let stage = match s.phase.as_str() {
                        "site" => t("站点检测", "Site check"),
                        "content" => t("页面检测", "Page check"),
                        _ => t("检测准备", "Preparation"),
                    };
                    return format!(
                        "{stage}{} ({}). {}",
                        t("未完成", " incomplete"),
                        s.exit_code.unwrap_or_default(),
                        t("请查看日志后重试。", "Check the log and retry.")
                    );
                }
            },
        }
        .to_owned()
    }
}

fn observed(status: ScanStatus, attached: bool) -> Phase {
    match (status.exit_code, status.state.as_str()) {
        (None, _) => Phase::Running(status),
        (Some(0), "completed") if attached => Phase::Verifying,
        (Some(0), "completed") => Phase::Detached,
        _ => Phase::Failed(status),
    }
}

fn verified_document(handle: ScanHandle, input: PathBuf) -> anyhow::Result<ReviewDocument> {
    handle.verify_complete()?;
    let db = handle.db();
    let updated = ReviewDocument::load(&input, db.is_file().then_some(db.as_path()), None)?;
    anyhow::ensure!(
        updated.input_hash
            == blake3::hash(&std::fs::read(handle.input())?)
                .to_hex()
                .as_str(),
        "Batch input does not match the review"
    );
    Ok(updated)
}

fn apply_results(original: &mut ReviewDocument, updated: ReviewDocument) -> anyhow::Result<()> {
    anyhow::ensure!(
        original.input_hash == updated.input_hash
            && original.items.len() == updated.items.len()
            && original
                .items
                .iter()
                .zip(&updated.items)
                .all(|(a, b)| a.id == b.id && a.url == b.url),
        "Review input changed during checking"
    );
    // Keep profile spans, coverage, decisions, active selection and folder edits.
    original.items = updated.items;
    Ok(())
}

impl Workspace {
    pub(super) fn watch_scan(&mut self, cx: &mut Context<'_, Self>) {
        enum Next {
            Poll,
            Verify(PathBuf),
        }
        self.scan_watch = None;
        let Some(handle) = self.scan.clone() else {
            return;
        };
        self.live = live::View::default();
        self.health.phase = Phase::Starting;
        cx.notify();
        self.scan_watch = Some(cx.spawn(async move |this, cx| {
            let mut feed = live::Reader::default();
            loop {
                let reader = handle.clone();
                let (new_feed, status, delta) = cx
                    .background_spawn(async move {
                        let mut status = reader.status();
                        // A busy DB or a legacy worker only postpones the live preview.
                        // The status file and the final coverage check remain authoritative.
                        let delta = status
                            .as_mut()
                            .ok()
                            .and_then(|s| feed.read(&reader, s).ok().flatten());
                        (feed, status, delta)
                    })
                    .await;
                feed = new_feed;
                let next = this.update(cx, |this, cx| {
                    if this.scan.as_ref().map(|s| &s.directory) != Some(&handle.directory) {
                        return None;
                    }
                    let phase =
                        status.map_or(Phase::Unreadable, |s| observed(s, this.doc.is_some()));
                    if let Some(delta) = delta {
                        this.live.previous = this.health.fraction().unwrap_or_default();
                        this.live.push(delta);
                        cx.notify();
                    }
                    if !matches!(phase, Phase::Running(_) | Phase::Verifying) {
                        this.live = live::View::default();
                    }
                    if matches!(phase, Phase::Failed(_)) {
                        this.diagnostics.record("scan.failed");
                    }
                    if this.health.phase != phase {
                        this.health.phase = phase;
                        cx.notify();
                    }
                    match this.health.phase {
                        Phase::Running(_) => Some(Next::Poll),
                        Phase::Verifying => this
                            .doc
                            .as_ref()
                            .map(|d| Next::Verify(d.input_path.clone())),
                        _ => None,
                    }
                });
                match next {
                    Ok(Some(Next::Poll)) => {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(180))
                            .await;
                    }
                    Ok(Some(Next::Verify(input))) => {
                        let reader = handle.clone();
                        let result = cx
                            .background_spawn(async move { verified_document(reader, input) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.scan.as_ref().map(|s| &s.directory) != Some(&handle.directory) {
                                return;
                            }
                            let Some(doc) = this.doc.as_mut() else { return };
                            this.live = live::View::default();
                            if result.and_then(|next| apply_results(doc, next)).is_ok() {
                                this.health.summarize(doc);
                                this.health.phase = Phase::Verified;
                                this.diagnostics.record("scan.verified");
                            } else {
                                this.health.phase = Phase::Unverified;
                                this.diagnostics.record("scan.verification_failed");
                            }
                            cx.notify();
                        });
                        return;
                    }
                    _ => return,
                }
            }
        }));
    }

    pub(super) fn next_uncertain(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(doc) = self.doc.as_ref() else { return };
        let now = chrono::Utc::now();
        if let Some(index) = (1..=doc.items.len())
            .map(|step| (self.cursor + step) % doc.items.len())
            .find(|i| {
                let item = &doc.items[*i];
                !self.notes.contains_key(i)
                    && !self.decisions.contains_key(i)
                    && self.live.pages.get(&item.url).map_or_else(
                        || !self.health.active() && uncertain(health_label(item, now)),
                        |signal| uncertain(signal.kind.label()),
                    )
            })
        {
            self.cursor = index;
            self.scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
            window.focus(&self.list_focus, cx);
            self.message = copy::tr(
                self.prefs.language,
                "已定位到待复核书签，未改变勾选。",
                "Review item in focus. Selection unchanged.",
            )
            .into();
        } else {
            self.message = copy::tr(
                self.prefs.language,
                "目前的待复核项均已标记或有人工结果。",
                "All current review items have a decision or manual result.",
            )
            .into();
        }
        cx.notify();
    }

    pub(super) fn health_panel<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
    ) -> Div {
        let lang = self.prefs.language;
        let t = |zh, en| copy::tr(lang, zh, en);
        let state = &self.health;
        let failed = matches!(
            state.phase,
            Phase::Failed(_) | Phase::Unverified | Phase::LaunchFailed(_) | Phase::Unreadable
        );
        let label = state.label(lang);
        let color = if failed {
            p.danger
        } else if state.active() {
            p.accent
        } else {
            p.ink
        };
        let metric = |name: &'static str, count: usize, tone| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(div().size(px(7.)).rounded_full().bg(rgb(tone)))
                .child(div().flex_1().child(name))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(count.to_string()),
                )
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .rounded_lg()
            .p_2()
            .bg(rgb(p.panel))
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(pages::symbol("check", p.accent))
                    .child(t("链接健康", "Link health")),
            )
            .when(
                !matches!(state.phase, Phase::Idle)
                    || state.live + state.uncertain + state.dead == 0,
                |v| {
                    v.child(
                        div()
                            .id("scan-progress")
                            .role(gpui::Role::Status)
                            .aria_label(label.clone())
                            .text_color(rgb(color))
                            .text_sm()
                            .child(label),
                    )
                },
            )
            .when_some(state.fraction(), |v, f| {
                v.child(self.live.progress_bar(p, f))
            })
            .when(state.active() && !state.needs_refresh(), |v| {
                let hint = if self.is_sample {
                    t("离线演示 · 不保存", "Offline · not saved")
                } else if matches!(&state.phase,Phase::Running(s) if s.phase=="site") {
                    t(
                        "先检查站点，再逐页更新书签。",
                        "Site checks first, then each page.",
                    )
                } else {
                    t(
                        "实时预览 · 完成后核对",
                        "Live preview · verified at the end",
                    )
                };
                v.child(div().text_xs().text_color(rgb(p.muted)).child(hint))
                    .when_some(self.live.last.as_ref(), |v, (host, signal)| {
                        v.child(
                            div()
                                .flex()
                                .gap_1()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(div().flex_1().min_w_0().truncate().child(host.clone()))
                                .when_some(signal.status, |v, code| {
                                    v.child(format!("HTTP {code}"))
                                }),
                        )
                    })
            })
            .when(!self.live.pages.is_empty(), |v| {
                v.child(metric(
                    t("可访问网址", "Reachable URLs"),
                    self.live.reachable,
                    p.success,
                ))
                .child(metric(
                    t("待复核网址", "Review URLs"),
                    self.live.review,
                    p.caution,
                ))
                .when(self.live.dead > 0, |v| {
                    v.child(metric(
                        t("失效候选", "Dead candidates"),
                        self.live.dead,
                        p.danger,
                    ))
                })
                .when(self.live.review > 0 && !self.show_duplicates, |v| {
                    v.child(button(
                        "next-uncertain",
                        t("下一条待复核", "Next to review"),
                    ))
                })
            })
            .when(
                failed && self.scan.is_some() && !matches!(state.phase, Phase::LaunchFailed(_)),
                |v| v.child(button("scan-log", t("显示日志", "Show log"))),
            )
            .when(state.needs_refresh(), |v| {
                v.child(button("refresh", t("重新读取状态", "Reload status")))
            })
            .when(
                !state.active()
                    && self.live.pages.is_empty()
                    && state.live + state.uncertain + state.dead > 0,
                |v| {
                    v.when(failed, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(t("上次结果", "Previous results")),
                        )
                    })
                    .child(metric(t("可访问", "Reachable"), state.live, p.success))
                    .child(metric(t("待复核", "Review"), state.uncertain, p.caution))
                    .child(metric(t("确认失效", "Dead"), state.dead, p.danger))
                    .when(state.untested > 0, |v| {
                        v.child(metric(t("未检测", "Untested"), state.untested, p.muted))
                    })
                    .when(state.uncertain > 0 && !self.show_duplicates, |v| {
                        v.child(button(
                            "next-uncertain",
                            t("下一条待复核", "Next to review"),
                        ))
                    })
                },
            )
            .when(!self.notes.is_empty(), |v| {
                v.child(metric(
                    t("已人工复核", "Manual results"),
                    self.notes.len(),
                    p.accent,
                ))
            })
    }
}

impl Display {
    pub fn action_label(&self, l: LanguageChoice) -> &'static str {
        match self.phase {
            Phase::Failed(_) | Phase::LaunchFailed(_) => copy::tr(l, "重试检测", "Retry check"),
            Phase::Verified | Phase::Unverified => copy::tr(l, "重新检测", "Check again"),
            _ => copy::tr(l, "检测链接", "Check links"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_and_coverage_are_distinct_from_a_final_progress_update() {
        let mut status = ScanStatus {
            phase: "content".into(),
            state: "completed".into(),
            completed: Some(5),
            total: Some(5),
            ..Default::default()
        };
        assert!(matches!(observed(status.clone(), true), Phase::Running(_)));
        status.exit_code = Some(0);
        assert!(matches!(observed(status.clone(), true), Phase::Verifying));
        assert!(matches!(observed(status.clone(), false), Phase::Detached));
        status.exit_code = Some(1);
        status.failure = Some("legacy_html".into());
        status.error = Some("sensitive text".into());
        let view = Display {
            phase: observed(status, true),
            ..Default::default()
        };
        assert!(!view.active());
        assert!(view
            .label(LanguageChoice::SimplifiedChinese)
            .contains("无需重新导入"));
        assert!(!view.label(LanguageChoice::English).contains("sensitive"));
    }

    #[test]
    fn mismatched_results_cannot_replace_a_review() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("input.html");
        std::fs::write(&path, "<DL><A HREF='http://example.test'>One</A></DL>")?;
        let mut original = ReviewDocument::load(&path, None, None)?;
        let mut changed = ReviewDocument::load(&path, None, None)?;
        changed.items[0].url.push_str("/other");
        assert!(apply_results(&mut original, changed).is_err());
        assert_eq!(original.items[0].url, "http://example.test");
        Ok(())
    }
}

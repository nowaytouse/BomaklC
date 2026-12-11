//! Navigation changes the visible page, never the review document or its independent check.
use super::*;
use crate::native_preferences::DisplayDensity;
use gpui::{Div, Stateful};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Home,
    Review,
    Settings,
}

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
}
impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x101b20,
                panel: 0x19272d,
                ink: 0xecf6f1,
                muted: 0xa3bab8,
                border: 0x34494d,
                accent: 0x8dddc8,
                on_accent: 0x102c27,
                tint: 0x273e40,
                danger: 0xffb7a8,
            }
        } else {
            Self {
                bg: 0xf4f6f2,
                panel: 0xffffff,
                ink: 0x152e2b,
                muted: 0x506760,
                border: 0xd4dfd9,
                accent: 0x176558,
                on_accent: 0xffffff,
                tint: 0xe6f2ea,
                danger: 0x963d2c,
            }
        }
    }
}

impl Workspace {
    pub(super) fn navigate(
        &mut self,
        target: Page,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if target == Page::Settings && self.page != Page::Settings {
            self.settings_return = self.page;
        }
        if target == Page::Review && self.doc.is_none() {
            return;
        }
        self.page = target;
        self.drag = None;
        if target == Page::Home {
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
        div().child(
            div()
                .id("pending-files")
                .max_h(px(90.))
                .overflow_y_scroll()
                .children(self.manual_files.iter().enumerate().map(|(index, path)| {
                    let label = path.file_name().unwrap_or_default().to_string_lossy();
                    let caption = if l.prefers_chinese() {
                        format!("移除此文件：{label}")
                    } else {
                        format!("Remove file: {label}")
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
                        .py_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.unpick_file(index, cx)))
                        .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, _, cx| {
                            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                this.unpick_file(index, cx);
                                cx.stop_propagation()
                            }
                        }))
                        .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.unpick_file(index, cx));
                        })
                        .child(caption)
                })),
        )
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
        self.message=match result{ Ok(())=>copy::tr(l,"在原 Chrome 用户配置的扩展管理页选择「加载已解压的扩展程序」，选此文件夹；再用助手导出带来源标识的 HTML。","In the original Chrome profile, choose Load unpacked on the extensions page, select this folder, and export a bound HTML with the helper.").into(),Err(e)=>format!("{e:#}")};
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

    pub(super) fn landing<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let current = self.doc.as_ref().map(|d| d.items.len());
        let panel = || {
            div()
                .p_5()
                .rounded_lg()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.border))
                .flex()
                .flex_col()
                .gap_2()
        };
        let section = |n: &'static str, title: &'static str, detail: &'static str| {
            panel()
                .id(n)
                .role(gpui::Role::Label)
                .aria_label(format!("{n} · {title} · {detail}"))
                .flex_1()
                .min_w(px(155.))
                .child(div().text_sm().text_color(rgb(p.accent)).child(n))
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().text_sm().text_color(rgb(p.muted)).child(detail))
        };
        div().size_full().bg(rgb(p.bg)).text_color(rgb(p.ink)).child(div().id("home-scroll").size_full().overflow_y_scroll().p_6().flex().flex_col().gap_4()
            .child(div().flex().items_center().gap_3().child(img(self.logo.clone()).size(px(62.))).child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("BomaklC")).child(div().flex_1()).child(button("settings",t("设置","Settings"))))
            .child(div().bg(rgb(p.tint)).rounded_lg().p_6().flex().flex_col().gap_3().child(div().text_sm().text_color(rgb(p.accent)).child(t("书签工作台","BOOKMARK WORKSPACE")))
                .child(div().text_3xl().font_weight(gpui::FontWeight::BOLD).child(t("整理你的书签","Make room for the bookmarks you use")))
                .child(t("从浏览器或文件收集书签。哪些保留、哪些移除，由你在导出前决定。","Collect from browsers or files. Review what to keep before exporting a new copy."))
                .when(current.is_none(),|v|v.child(div().flex().flex_wrap().gap_2().child(button("import",t("选择导入来源…","Choose sources…"))).child(button("open",t("打开书签 HTML…","Open bookmark HTML…"))).child(button("sample",t("试用示例","Try a sample"))))))
            .when_some(current,|v,n|{
                let title=if l.prefers_chinese(){format!("当前审阅 · {n} 条书签")}else{format!("Current review · {n} bookmarks")};
                let status=if self.scan.is_some(){format!("{}{}",t("最近一次检测：","Latest check: "),self.scan_label)}else{t("审阅决定保留在当前窗口。","Your review decisions are kept in this window.").into()};
                v.child(panel().child(div().id("home-review-title").role(gpui::Role::Label).aria_label(title.clone()).text_xl().font_weight(gpui::FontWeight::BOLD).child(title))
                    .child(div().id("home-review-state").role(gpui::Role::Status).aria_label(status.clone()).child(status))
                    .when_some(self.scan_fraction,|v,f|v.child(div().w_full().h(px(6.)).rounded_full().bg(rgb(p.tint)).child(div().h_full().w(gpui::relative(f)).rounded_full().bg(rgb(p.accent)))))
                    .child(div().flex().flex_wrap().gap_2().child(button("review",t("继续审阅","Resume review"))).when(self.scan.is_some(),|v|v.child(button("refresh",t("更新检测状态","Update check status"))))))
            })
            .child(div().flex().flex_wrap().gap_3()
                .child(section("01",t("选择来源","Collect"),t("浏览器用户配置、阅读列表、书签文件","Browser profiles, reading lists and files")))
                .child(section("02",t("审阅与检测","Review"),t("比较精确重复项；需要时再联网检测","Compare exact duplicates. Check links only when needed.")))
                .child(section("03",t("导出新副本","Export"),t("输出可重新导入的 HTML，默认不改原件","Save an importable HTML file; originals stay unchanged by default."))))
            .when(self.scan.is_none()||self.scan_finished,|page|page.child(div().flex().flex_wrap().gap_2().child(button("files-only",t("合并多个本地文件…","Combine local files…"))).when(current.is_some(),|v|v.child(button("import",t("选择导入来源…","Choose sources…"))).child(button("open",t("打开其他 HTML…","Open another HTML…"))))
                .child(button("previous",t("打开已有检测…","Open a saved check…")))))
            .when(self.scan.is_some()&&!self.scan_finished,|v|v.child(t("本批输入已锁定。可以继续审阅或打开设置；不需要停掉检测。","This check keeps its original input. You can review it or open Settings without stopping the check.")))
            .when(self.import_cancellation.is_some(),|v|v.child(button("cancel","Cancel import")))
            .child(self.feedback(p)))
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
                .gap_3()
                .bg(rgb(p.panel))
                .rounded_lg()
                .p_4()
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
                .child(div().text_sm().text_color(rgb(p.muted)).child(sub))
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
        div().size_full().bg(rgb(p.bg)).text_color(rgb(p.ink)).child(div().id("settings-scroll").size_full().overflow_y_scroll().p_6().flex().flex_col().gap_3()
            .child(actions().child(div().flex_1().text_2xl().font_weight(gpui::FontWeight::BOLD).child(t("设置","Settings"))).child(button("settings-back",t("返回","Back"))))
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
                .child(actions().child(button("trim-folders",t("导出时清理空文件夹","Prune empty folders on export"))).child(val("trim-value",if self.prefs.remove_empty_folders{t("已开启","On")}else{t("已关闭 · 保留空文件夹","Off · keep empty folders")}.into())))
                .child(actions().child(button("chrome-helper",t("打开 Chrome 原件清理助手文件夹","Show Chrome cleanup helper"))))
                .child(val("bound-tip",t("只支持由助手绑定的本地书签。普通 HTML、Safari 和阅读列表仍只清理副本。","Only local bookmarks bound by the helper are eligible. Ordinary HTML, Safari and reading lists remain copy-only.").into())))
            .child(self.feedback(p)))
    }
}

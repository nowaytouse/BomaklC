//! Each browser action is explicitly armed in the original profile and approved here.
use super::*;
use crate::source_cleanup::bridge::Status;
use crate::source_cleanup::Request;
use gpui::{Div, Stateful};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Waiting,
    Listening,
    Paired,
    Disconnected,
    Uncertain,
    Authorized,
    Invalid,
    Sent,
    Done,
}
impl Stage {
    fn read(req: &Request, developer: bool) -> Self {
        if let Some(link) = &req.link {
            return match link.status() {
                Status::Listening => Self::Listening,
                Status::Paired => Self::Paired,
                Status::Pending if req.sent => Self::Sent,
                Status::Pending if req.ready().is_ok() => Self::Authorized,
                Status::Pending => Self::Invalid,
                Status::Complete if req.finished().is_ok() => Self::Done,
                Status::Closed | Status::Complete if req.sent => Self::Uncertain,
                _ => Self::Disconnected,
            };
        }
        if !developer && !req.sent {
            return Self::Waiting;
        }
        if req.sent {
            if req.finished().is_ok() {
                Self::Done
            } else {
                Self::Sent
            }
        } else if req
            .directory
            .join("ready.json")
            .metadata()
            .map_or(true, |m| m.len() == 0)
        {
            Self::Waiting
        } else if req.ready().is_ok() {
            Self::Authorized
        } else {
            Self::Invalid
        }
    }
}

impl Workspace {
    pub(super) fn cleanup_bar<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        button: &B,
        p: Palette,
    ) -> Div {
        let t = |zh, en| copy::tr(self.prefs.language, zh, en);
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(p.muted));
        if let Some(req) = &self.cleanup_request {
            bar.child(if req.sent {
                t("请核对原件清理结果", "Check the removal result")
            } else {
                t("已备份 · 原件未改动", "Backup ready · Originals unchanged")
            })
            .when(
                self.prefs.developer_mode && !req.sent && req.link.is_none(),
                |v| v.child(button("locate-plan", t("定位清理清单", "Reveal plan.json"))),
            )
            .child(button("cleanup", t("迁移与原件清理", "Move bookmarks")))
        } else if self.bound_input || !self.profiles.is_empty() {
            bar.child(t(
                "副本已保存 · 原件未改动",
                "Copy saved · Originals unchanged",
            ))
            .child(button(
                "cleanup",
                t("选择要清理的原件…", "Review originals…"),
            ))
        } else {
            bar.child(t(
                "已保存副本 · 未核实原浏览器用户",
                "Copy saved · No verified browser profile",
            ))
            .child(button("cleanup", t("迁移与原件清理", "Move bookmarks")))
        }
    }

    pub(super) fn pick_bound_file(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let l = self.prefs.language;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                copy::tr(
                    l,
                    "选择扩展保存的书签",
                    "Choose bookmarks from the extension",
                )
                .into(),
            ),
        });
        self.prompting = true;
        cx.spawn_in(window,async move|this,cx|{
            let result=picker.await;
            let _=this.update_in(cx,|this,window,cx|{
                this.prompting=false;
                match result {
                    Ok(Ok(Some(files))) if files.len()==1 && crate::source_cleanup::is_bound_input(&files[0])=>{
                        this.files_only_picker=true;
                        this.browser_picker=Some(vec![]);
                        this.picker_scope=Default::default();
                        this.browser_picker_focus.clear();
                        this.browser_picker_issues.clear();
                        this.manual_files=files;
                        this.request_replace("picker-new",window,cx);
                    }
                    Ok(Ok(None))=>{},
                    Ok(Ok(Some(_)))=>this.message=copy::tr(l,"请选择扩展「保存书签给 App」生成的原始文件。普通 HTML 请在首页导入。","Choose the original file from the extension. For regular HTML, import from Home.").into(),
                    Ok(Err(e))=>this.message=e.to_string(),
                    Err(e)=>this.message=e.to_string(),
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn watch_cleanup(&mut self, cx: &mut Context<'_, Self>) {
        self.cleanup_watch = None;
        let Some(req) = &self.cleanup_request else {
            return;
        };
        self.cleanup_state = Stage::read(req, self.prefs.developer_mode);
        if matches!(
            self.cleanup_state,
            Stage::Done | Stage::Disconnected | Stage::Uncertain
        ) || (req.link.is_none() && !self.prefs.developer_mode && !req.sent)
        {
            return;
        }
        // Observe only the active page's local exchange. Never issue a command here.
        self.cleanup_watch = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let keep = this.update(cx, |this, cx| {
                let Some(req) = &this.cleanup_request else {
                    return false;
                };
                let next = Stage::read(req, this.prefs.developer_mode);
                if next != this.cleanup_state {
                    this.diagnostics.record(match next {
                        Stage::Done => "cleanup.receipt_verified",
                        Stage::Invalid => "cleanup.authorization_invalid",
                        Stage::Authorized => "cleanup.authorized",
                        Stage::Waiting => "cleanup.waiting",
                        Stage::Sent => "cleanup.confirmed",
                        Stage::Listening => "connection.listening",
                        Stage::Paired => "connection.matched",
                        Stage::Disconnected => "connection.closed",
                        Stage::Uncertain => "connection.result_unknown",
                    });
                    this.cleanup_state = next;
                    this.message.clear();
                    cx.notify();
                }
                !matches!(next, Stage::Done | Stage::Uncertain | Stage::Disconnected)
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        }));
    }

    pub(super) fn cleanup_page<B: Fn(&'static str, &'static str) -> Stateful<Div>>(
        &self,
        p: Palette,
        button: &B,
        cx: &Context<'_, Self>,
    ) -> Div {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let note = |text: &'static str| {
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .text_color(rgb(p.muted))
                .child(text)
        };
        let heading = |title: &'static str| {
            div()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title)
        };
        let actions = || div().flex().flex_wrap().gap_2().items_center();
        let base = div()
            .size_full()
            .bg(rgb(p.bg))
            .text_color(rgb(p.ink))
            .flex()
            .flex_col()
            .p_5()
            .gap_4();
        let body = div()
            .id("migration-instructions")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_3();
        let panel = || {
            div()
                .w_full()
                .max_w(px(pages::SHEET_WIDTH))
                .min_w_0()
                .border_1()
                .border_color(rgb(p.line))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_3()
                .bg(rgb(p.panel))
                .rounded_xl()
                .p_5()
        };
        let audit = self.export_receipt.as_ref().filter(|_| {
            (self.bound_input || !self.profiles.is_empty()) && self.decisions == self.last_exported
        });
        let developer = self.prefs.developer_mode;
        let Some(audit) = audit else {
            let has_profile = !self.profiles.is_empty() || self.bound_input;
            return base.child(body
                .when(has_profile,|v|v.child(panel()
                    .child(heading(t("先保存本次整理结果","Save this review first")))
                    .child(note(t("导出后，请在新浏览器核对结果。回来时可以直接连接原浏览器。","Check the destination after export, then return here to connect the source browser.")))
                    .child(actions().child(button("export",t("预览与导出","Preview & export"))))))
                .child(panel()
                    .child(heading(t("已经导入 Safari 或其他浏览器？","Already moved your bookmarks?")))
                    .child(note(t("选择上次导出的副本。若 Safari 已删除它，就选审阅报告。再核对原浏览器用户，不必重新检测链接。","Choose your previous export, or its report if Safari deleted the file. Verify the original profile without repeating link checks.")))
                    .child(actions().child(button("restore-audit",t("我已导出，找回审阅…","Use a previous export…")))))
                .when(!has_profile,|v|v.child(panel()
                    .child(heading(t("还没导出？","Starting a move?")))
                    .child(note(t("从 Brave 或 Chrome 选择要迁出的用户。普通书签文件和阅读列表只能整理副本。","Choose a Brave or Chrome profile. Ordinary files and reading lists can only be organized as copies.")))
                    .child(actions().child(button("import",t("从浏览器导入…","Import from browsers…"))))))
                .when(developer,|v|v.child(panel()
                    .child(heading(t("开发者模式 · 手动绑定","Developer mode · Manual handoff")))
                    .child(note(t("仅在无法直接导入时使用。打开扩展的开发者模式，选择「保存书签给 App」，再单独导入该文件。","If direct import fails, save bookmarks from the extension’s developer tools and import the file by itself.")))
                    .child(actions().child(button("bound-file",t("导入助手保存的文件…","Import helper file…"))))))
                .child(self.feedback(p)));
        };
        let rebuild = || {
            actions()
            .child(button("rebuild-html",t("重建导出 HTML","Recreate HTML")))
            .child(div().flex_1().min_w_0().child(note(t(
                "仅在 Safari 已删除副本时使用。将在原位置重建，不覆盖已有文件。",
                "Only if Safari deleted the export. Writes to its original location without replacing files."
            ))))
        };
        let Some(req) = &self.cleanup_request else {
            let (kept, marked) = self.scope_counts();
            let choice = |id, label, count: usize, detail| {
                panel()
                    .child(
                        actions()
                            .child(div().flex_1().text_2xl().text_color(rgb(p.accent)).child(
                                if l.prefers_chinese() {
                                    format!("{count} 条")
                                } else {
                                    format!("{count} bookmarks")
                                },
                            ))
                            .child(button(id, label)),
                    )
                    .child(note(detail))
            };
            return base.child(body.child(panel()
                .child(heading(t("选择原浏览器用户和范围","Choose the source profile and scope")))
                .child(self.profile_controls(button,p))
                .child(note(t("下一步只创建恢复备份。确认前不会移除原件。","Next, create a backup. Nothing is removed without confirmation.")))
                .when(developer,|v|v.child(rebuild())))
                .when(kept>0,|v|v.child(choice("migrated",t("核对已迁移的书签","Review exported bookmarks"),kept,
                    t("仅包含已导出的书签。请先在新浏览器中核对。","Only exported items. Verify them in the destination first."))))
                .when(marked>0,|v|v.child(choice("marked",t("核对标记移除的书签","Review excluded bookmarks"),marked,
                    t("仅包含审阅时排除的书签。已导出的书签仍留在原浏览器。","Only items excluded during review. Exported items stay in the source browser."))))
                .child(self.feedback(p)));
        };
        let name = req
            .directory
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let export = audit
            .output_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let scope = if req.migrated {
            t("已迁移项", "Migrated")
        } else {
            t("仅标记移除项", "Marked only")
        };
        let (color,title,detail)=match self.cleanup_state {
            Stage::Listening=>(p.accent,t("等待原浏览器连接","Waiting for the source browser"),t("请在原用户的浏览器工具栏打开 BomaklC 扩展，点「连接并核对」。无需选择文件。","Open BomaklC in the source profile’s toolbar and click Connect. No files needed.")),
            Stage::Paired=>(p.accent,t("已连接，请在浏览器核对","Connected · Review in the browser"),t("确认已关闭同步，核对条目后在扩展中授权。最后一步仍需回到这里确认。","Check sync is off and review the list in the extension. Return here for final confirmation.")),
            Stage::Disconnected=>(p.caution,t("连接已断开，尚未发送移除指令","Disconnected before confirmation"),t("请确认浏览器用户和书签没有变化，再重新连接。直连不可用时，可在设置中开启开发者模式。","Check the profile and bookmarks, then reconnect. For file exchange enable Developer mode in Settings.")),
            Stage::Uncertain=>(p.danger,t("结果未确认，请勿再次移除","Result unknown · Do not retry"),t("确认已经发送。请先核对浏览器中的实际结果，并保留恢复备份。","Confirmation was sent. Check the browser and keep your backup.")),
            Stage::Waiting if req.supports_direct() && req.migrated=>(p.accent,t("先在新浏览器核对书签","Check your bookmarks in the new browser"),t("将导出的副本导入新浏览器。确认书签齐全后，点击「连接浏览器」核对原件。已导入的不用再导入。","Import the copy once in the new browser. When everything is there, connect the source browser to review the originals.")),
            Stage::Waiting if req.supports_direct()=>(p.accent,t("已备份，原件未改动","Backup ready · Originals unchanged"),t("点击「连接浏览器」，在原用户的扩展中核对标记移除的书签。","Connect the source browser to check the bookmarks marked for removal.")),
            Stage::Waiting=>(p.caution,t("此来源需要手动连接","Manual connection required"),t("直连适用于在 Mac 上直接导入的 Brave 或 Chrome 用户。使用旧版助手文件时，请在设置中开启开发者模式。","Direct connection requires a Brave or Chrome profile imported on Mac. Enable Developer mode in Settings for helper files.")),
            Stage::Authorized=>(p.caution,t("已授权，等待你最终确认","Authorized. Confirm in this app."),t("请核对下方清单。两分钟内确认，超时不会移除。","Check the list below. Authorization expires after two minutes.")),
            Stage::Invalid=>(p.danger,t("授权已过期或不匹配","Expired or invalid authorization"),t("未发送移除指令。取消后重新选择范围。","No command sent. Cancel and choose the scope again.")),
            Stage::Sent=>(p.caution,t("已确认，等待浏览器报告结果","Waiting for the browser result"),t("请保持两个窗口打开。如果结果未返回，请先核对原浏览器，不要重复操作。","Keep both windows open. If the result is missing, check the browser. Do not retry.")),
            Stage::Done=>(p.success,t("浏览器已确认移除","Removal confirmed"),t("如需恢复，请在原配置扩展中选择「恢复书签」，打开本次 Recovery.html。","To undo, choose Restore in the source extension and select Recovery.html."))
        };
        let profile = req.profile_label();
        let summary = if l.prefers_chinese() {
            format!("{profile}　{scope}　{} 条", req.count)
        } else {
            format!("{profile}   {scope}   ·   {}", req.count)
        };
        let waiting = self.cleanup_state == Stage::Waiting;
        let folder_label = format!("{}{name}", t("恢复文件夹：", "Recovery folder: "));
        let file_label = format!(
            "{}{export}",
            if waiting {
                t("再选导出文件：", "Then select export: ")
            } else {
                t("导出文件：", "Export: ")
            }
        );
        let rows = uniform_list(
            "original-items",
            req.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                range
                    .filter_map(|i| {
                        let row = this
                            .doc
                            .as_ref()?
                            .items
                            .get(*this.cleanup_request.as_ref()?.rows.get(i)?)?;
                        let path = format!("{}   {}", row.path.join(" / "), row.url);
                        let position =
                            format!("{}{}", copy::tr(l, "原始序号 ", "Source no. "), row.id + 1);
                        Some(
                            div()
                                .id(("original-item", i))
                                .role(gpui::Role::Label)
                                .aria_label(format!("{}   {path}   {position}", row.title))
                                .w_full()
                                .h(px(55.))
                                .px_4()
                                .flex()
                                .gap_3()
                                .items_center()
                                .border_b_1()
                                .border_color(rgb(p.line))
                                .child(pages::symbol("review", p.accent))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().child(row.title.clone()))
                                        .child(
                                            div()
                                                .text_sm()
                                                .truncate()
                                                .text_color(rgb(p.muted))
                                                .child(path),
                                        ),
                                )
                                .child(div().text_sm().text_color(rgb(p.muted)).child(position)),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full();
        base.child(
            div()
                .bg(rgb(p.panel))
                .rounded_lg()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    actions()
                        .child(
                            div()
                                .id("cleanup-stage")
                                .role(gpui::Role::Status)
                                .aria_label(format!("{title}  {summary}"))
                                .flex_1()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(color))
                                .child(title),
                        )
                        .child(summary),
                )
                .child(note(detail))
                .child(actions()
                    .when(waiting && req.migrated,|v|v.child(button("show-export",t("显示导出的副本","Show exported copy"))))
                    .when(waiting && req.link.is_none(),|v|v.child(button("manual",t("手动清理清单","Manual checklist"))))
                    .when(req.supports_direct() && matches!(self.cleanup_state,Stage::Waiting|Stage::Disconnected),|v|v.child(button("connect-browser",t("连接浏览器","Connect browser"))))
                    .when(req.link.is_some() && !req.sent,|v|v.child(button("disconnect-browser",t("断开连接","Disconnect"))))
                    .when(matches!(self.cleanup_state,Stage::Done|Stage::Uncertain), |v|v.child(button("show-recovery",t("查看恢复备份","Show backup")))))
                .when(developer && waiting,|v|v.child(rebuild()))
                .when(developer && req.link.is_none() && matches!(self.cleanup_state,Stage::Waiting|Stage::Sent),|v|v
                    .child(note(if waiting{t("手动连接：在扩展的开发者模式选「用文件连接」。如下载了 ready.json，点「导入授权」。","Developer: connect by file in the extension and import ready.json if downloaded.")}else{t("手动连接：在扩展选择 confirm.json，再在此导入 done.json。","Manual: select confirm.json in the extension, then import done.json here.")}))
                    .child(actions()
                        .child(button(
                            "show-recovery",
                            if waiting {
                                t("定位清理清单", "Reveal plan")
                            } else {
                                t("显示恢复文件夹", "Reveal recovery folder")
                            },
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_sm()
                                .child(
                                    div()
                                        .id("recovery-location")
                                        .role(gpui::Role::Label)
                                        .aria_label(folder_label.clone())
                                        .truncate()
                                        .child(folder_label),
                                )
                                .child(
                                    div()
                                        .id("export-location")
                                        .role(gpui::Role::Label)
                                        .aria_label(file_label.clone())
                                        .truncate()
                                        .child(file_label),
                                ),
                        ),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .bg(rgb(p.panel))
                .rounded_lg()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(rows),
        )
        .child(
            actions()
                .child(div().flex_1().child(self.feedback(p)))
                .when(
                    developer && req.link.is_none() && matches!(self.cleanup_state, Stage::Waiting | Stage::Sent),
                    |v| {
                        v.child(button(
                            "import-marker",
                            if req.sent {
                                t("导入回执…", "Import receipt…")
                            } else {
                                t("导入授权…", "Import approval…")
                            },
                        ))
                    },
                )
                .when(!req.sent, |v| {
                    v.child(button(
                        "discard-request",
                        t("取消本次清理", "Cancel cleanup"),
                    ))
                })
                .when(self.cleanup_state == Stage::Authorized, |v| {
                    v.child(
                        button(
                            "authorize",
                            t("移除清单中的原件…", "Remove listed originals…"),
                        )
                        .text_color(rgb(p.danger)),
                    )
                }),
        )
    }

    pub(super) fn cleanup_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let l = self.prefs.language;
        let t = |zh, en| copy::tr(l, zh, en);
        let (Some(doc), Some(audit)) = (&self.doc, &self.export_receipt) else {
            return;
        };
        if (!self.bound_input && self.profiles.is_empty())
            || self.decisions != self.last_exported
            || self.nav.current != Page::Cleanup
        {
            return;
        }
        let direct = self
            .cleanup_request
            .as_ref()
            .is_some_and(|r| r.link.is_some());
        if matches!(id, "import-marker" | "rebuild-html") && (!self.prefs.developer_mode || direct)
        {
            return;
        }
        match id {
            "show-export" => {
                if audit.output_path.is_file() {
                    cx.reveal_path(&audit.output_path);
                } else {
                    self.message = t("未找到副本。若已导入并核对，可继续连接；否则请重新导出。","Copy not found. If you already imported and checked it, continue connecting. Otherwise export again.").into();
                    cx.notify();
                }
            }
            "connect-browser"
                if matches!(self.cleanup_state, Stage::Waiting | Stage::Disconnected) =>
            {
                let Some(req) = self
                    .cleanup_request
                    .as_ref()
                    .filter(|r| r.supports_direct() && !r.sent)
                else {
                    return;
                };
                let detail=format!("{}\n{}",req.profile_label(),t(
                    "允许随 App 提供的扩展在这台 Mac 上核对本次导出的书签。连接期间会在浏览器的本机消息目录注册 BomaklC（Brave 使用 Chrome 的共享目录）。不会开启网络端口，也不会移除书签。",
                    "Allow the bundled extension to check this export locally. BomaklC registers a temporary browser messaging host (Brave uses Chrome’s shared location). No network port is opened. Nothing is removed."
                ));
                let answer = window.prompt(
                    gpui::PromptLevel::Info,
                    t("允许本次本机连接？", "Allow this local connection?"),
                    Some(&detail),
                    &[t("取消", "Cancel"), t("允许连接", "Allow connection")],
                    cx,
                );
                self.prompting = true;
                cx.spawn_in(window,async move|this,cx|{
                    let approved=matches!(answer.await,Ok(1));
                    let _=this.update_in(cx,|this,_,cx|{
                        this.prompting=false;
                        if approved && this.nav.current==Page::Cleanup && this.decisions==this.last_exported {
                            if let (Some(req),Some(doc),Some(audit))=(&mut this.cleanup_request,&this.doc,&this.export_receipt){
                                if req.link.as_ref().is_some_and(|link|link.status()==Status::Closed) && !req.sent{req.link=None;}
                                match req.connect(doc,audit){
                                    Ok(())=>{this.diagnostics.record("connection.open");this.message.clear();}
                                    Err(_)=>{this.diagnostics.record("connection.failed");this.message=copy::tr(l,"未能连接。请检查导出副本和备份是否变动，关闭其他连接，并使用项目中的 App。仍无法连接时可在设置中开启开发者模式。","Connection failed. Check the export and backup, close other connections and use the packaged app. Manual exchange is in Developer mode.").into();}
                                }
                                this.watch_cleanup(cx);
                            }
                        }
                        cx.notify();
                    });
                }).detach();
            }
            "disconnect-browser" if direct => {
                if let Some(req) = self.cleanup_request.as_mut().filter(|r| !r.sent) {
                    req.link = None;
                    self.watch_cleanup(cx);
                }
            }
            "rebuild-html"
                if self.cleanup_request.is_none() || self.cleanup_state == Stage::Waiting =>
            {
                self.message = match crate::source_cleanup::rebuild_html(doc, audit) {
                    Ok(()) => {
                        self.diagnostics.record("export.rebuilt");
                        cx.reveal_path(&audit.output_path);
                        t("已重建并定位与上次完全相同的 HTML。无需再次导入 Safari。","Identical HTML recreated and revealed. Do not import it into Safari again.").into()
                    }
                    Err(_) => {
                        self.diagnostics.record("export.rebuild_failed");
                        t("未重建。请检查原位置是否已有文件、能否写入，以及原始来源是否变动。","Not recreated. Check for an existing file, a read-only folder or changed originals.").into()
                    }
                };
            }
            "import-marker" if matches!(self.cleanup_state, Stage::Waiting | Stage::Sent) => {
                let Some(req) = &self.cleanup_request else {
                    return;
                };
                let prompt = if req.sent {
                    t("选择下载的 done.json", "Choose downloaded done.json")
                } else {
                    t("选择下载的 ready.json", "Choose downloaded ready.json")
                };
                let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(prompt.into()),
                });
                self.prompting = true;
                cx.spawn_in(window, async move |this, cx| {
                    let selection = picker.await;
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.prompting = false;
                        match selection {
                            Ok(Ok(Some(files))) if files.len() == 1 => {
                                if let Some(request) = &this.cleanup_request {
                                    let result = request.import_marker(&files[0]);
                                    this.diagnostics.record(if result.is_ok() {
                                        "cleanup.marker_verified"
                                    } else {
                                        "cleanup.marker_rejected"
                                    });
                                    this.message = match result {
                                        Ok(()) => String::new(),
                                        Err(e) => format!("{prompt}：{e}"),
                                    };
                                    this.watch_cleanup(cx);
                                }
                            }
                            Ok(Ok(_)) => {}
                            Ok(Err(e)) => this.message = e.to_string(),
                            Err(e) => this.message = e.to_string(),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            "migrated" | "marked" if self.cleanup_request.is_none() => {
                match Request::for_profile(
                    doc,
                    audit,
                    id == "migrated",
                    self.profiles.get(self.profile_index),
                ) {
                    Ok(request) => {
                        self.diagnostics.record("cleanup.plan_created");
                        self.message.clear();
                        self.cleanup_request = Some(request);
                        self.watch_cleanup(cx);
                    }
                    Err(err) => {
                        self.diagnostics.record("cleanup.plan_failed");
                        self.message = format!(
                            "{}: {err:#}",
                            t("无法准备原件清理", "Cannot prepare removal")
                        )
                    }
                }
            }
            "discard-request" if self.cleanup_request.as_ref().is_some_and(|r| !r.sent) => {
                self.cleanup_watch = None;
                self.cleanup_request = None;
                self.message = t(
                    "请求未发送。请关闭助手中的授权页面。",
                    "Not sent. Close the helper authorization page.",
                )
                .into();
            }
            "show-recovery" => {
                let Some(req) = &self.cleanup_request else {
                    return;
                };
                cx.reveal_path(&req.directory.join(match self.cleanup_state {
                    Stage::Waiting => "plan.json",
                    Stage::Sent => "confirm.json",
                    _ => "Recovery.html",
                }));
            }
            "authorize" if self.cleanup_state == Stage::Authorized => {
                let Some(req) = self.cleanup_request.as_ref().filter(|r| !r.sent) else {
                    return;
                };
                let scope = if req.migrated {
                    t(
                        "已导出并在目标浏览器核对的原件",
                        "exported originals verified in the destination",
                    )
                } else {
                    t("仅审阅标记移除的原件", "only originals marked for removal")
                };
                let detail = format!(
                    "{} · {} · {scope}\n{}",
                    req.profile_label(),
                    req.count,
                    t(
                        "仅限已授权的原配置。若仍在同步或未核实备份，请取消。",
                        "Only the authorizing profile. Cancel if syncing or backup is uncertain."
                    )
                );
                let answer = window.prompt(
                    gpui::PromptLevel::Warning,
                    t("确认从浏览器移除原件？", "Remove browser originals?"),
                    Some(&detail),
                    &[t("取消", "Cancel"), t("确认移除原件", "Remove originals")],
                    cx,
                );
                self.prompting = true;
                cx.spawn_in(window, async move |this, cx| {
                    let confirmed = matches!(answer.await, Ok(1));
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.prompting = false;
                        if confirmed && this.last_exported == this.decisions {
                            if let (Some(req), Some(doc), Some(audit)) =
                                (&mut this.cleanup_request, &this.doc, &this.export_receipt)
                            {
                                let result = req.confirm(doc, audit);
                                this.diagnostics.record(if result.is_ok() {
                                    "cleanup.confirmed"
                                } else {
                                    "cleanup.confirmation_blocked"
                                });
                                this.message = match result {
                                    Ok(()) => copy::tr(
                                        l,
                                        "已发送确认，请保持浏览器扩展打开。",
                                        "Sent. Keep the browser extension open.",
                                    )
                                    .into(),
                                    Err(e) => format!(
                                        "{}: {e:#}",
                                        copy::tr(
                                            l,
                                            "未发送，请核对助手授权和文件",
                                            "Not sent; check authorization and files"
                                        )
                                    ),
                                };
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => return,
        }
        cx.notify();
    }
}

use aio_agent::{AgentCommand, ConfigKey, SlashCommandInfo};
use aio_workbench::{CommandOutcome, SessionCommand};
use gpui::{
    Context, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::modals::{form_input, modal_shadow};
use crate::app_view::{ActiveModal, AioApp};
use crate::theme::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandDialog {
    Options(ConfigKey),
    FullAccess(String),
    Feedback,
    Speed,
}

fn presentation(action: AgentCommand) -> (IconName, &'static str) {
    match action {
        AgentCommand::Side => (
            IconName::MessagesSquare,
            "从当前上下文发起侧边聊天，可返回原会话",
        ),
        AgentCommand::Fork => (IconName::GitFork, "从当前会话创建独立分支"),
        AgentCommand::Compact => (IconName::Shrink, "压缩当前会话上下文"),
        AgentCommand::Feedback => (
            IconName::MessageSquareWarning,
            "向 Codex 提交反馈，发送前确认",
        ),
        AgentCommand::Share => (IconName::Share2, "复制聊天文字快照链接，仅限本机"),
        AgentCommand::Init => (
            IconName::FilePlus,
            "起草生成 AGENTS.md 的请求，发送前可编辑",
        ),
        AgentCommand::Archive => (IconName::Archive, "归档当前会话"),
        AgentCommand::Fast => (IconName::Zap, "调整当前会话速度，快速模式增加用量"),
        AgentCommand::Reasoning => (IconName::Brain, "选择推理强度"),
        AgentCommand::Model => (IconName::Cpu, "选择当前会话的模型"),
        AgentCommand::Permissions => (IconName::Shield, "选择执行权限模式"),
    }
}

pub fn agent_actions(actions: &[AgentCommand], fast: bool) -> Vec<SlashCommandInfo> {
    actions
        .iter()
        .map(|&action| {
            let desc = if action == AgentCommand::Fast && fast {
                "快速模式已开启，调整当前会话速度"
            } else {
                presentation(action).1
            };
            SlashCommandInfo {
                name: action.name().into(),
                description: desc.into(),
            }
        })
        .collect()
}

pub fn command_icon(name: &str, actions: &[AgentCommand]) -> IconName {
    match name {
        "new" => IconName::MessageSquarePlus,
        "diff" => IconName::FileDiff,
        "usage" => IconName::Gauge,
        "mcp" => IconName::Plug,
        "back" => IconName::ArrowLeft,
        _ if name.starts_with('$') => IconName::BookOpen,
        _ => actions
            .iter()
            .find(|a| a.name() == name)
            .map_or(IconName::Terminal, |&a| presentation(a).0),
    }
}

pub(crate) fn split_command(raw: &str) -> Option<(&str, &str)> {
    let raw = raw.trim().strip_prefix('/')?;
    let (name, argument) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    Some((name, argument.trim()))
}

impl AioApp {
    pub fn current_agent_actions(&self) -> &'static [AgentCommand] {
        self.service.provider(self.current_scope().0).commands()
    }

    pub fn try_agent_command(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((name, arg)) = split_command(raw) else {
            return false;
        };
        let actions = self.current_agent_actions();
        if actions.is_empty() {
            return false;
        }
        let Some(sid) = self.selected_session_id.clone() else {
            return false;
        };
        if name.eq_ignore_ascii_case("back")
            && arg.is_empty()
            && self.side_parents.contains_key(&sid)
        {
            self.clear_composer_after_meta(window, cx);
            self.return_to_parent(&sid, cx);
            return true;
        }
        let Some(cmd) = actions
            .iter()
            .find(|cmd| cmd.name().eq_ignore_ascii_case(name))
            .copied()
        else {
            self.show_toast(
                format!("未识别 /{name}，输入 / 查看可用指令。消息未发送。"),
                cx,
            );
            return true;
        };
        use AgentCommand::*;
        if !arg.is_empty() && !matches!(cmd, Feedback | Fast | Reasoning | Model | Permissions) {
            self.show_toast(format!("/{} 不接受参数", cmd.name()), cx);
            return true;
        }
        if cmd == Fast && !arg.is_empty() && !matches!(arg, "on" | "off") {
            self.show_toast("请输入 /fast on 或 /fast off", cx);
            return true;
        }
        if self.command_busy.contains(&sid) {
            self.show_toast("当前会话正在执行指令", cx);
            return true;
        }
        self.clear_composer_after_meta(window, cx);
        self.banner_message = None;
        match cmd {
            Init => {
                let prompt = "请检查当前项目的目录结构、构建和测试命令、代码规范，在项目根目录创建简洁的 AGENTS.md，供后续编码 Agent 使用。如果已经存在，请保留已有约定，只提出必要的增补建议，等我确认后再修改。";
                self.composer.update(cx, |st, cx| {
                    st.set_value(prompt, window, cx);
                    st.focus(window, cx);
                });
            }
            Feedback => {
                self.feedback_input
                    .update(cx, |st, cx| st.set_value(arg.to_owned(), window, cx));
                self.feedback_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                self.active_modal = Some(ActiveModal::SessionAction {
                    sid,
                    dialog: CommandDialog::Feedback,
                });
            }
            Fast if arg.is_empty() => {
                self.active_modal = Some(ActiveModal::SessionAction {
                    sid,
                    dialog: CommandDialog::Speed,
                });
            }
            Fast => self.run_command(sid, SessionCommand::Fast(arg == "on"), cx),
            Model | Permissions | Reasoning => {
                let key = match cmd {
                    Model => ConfigKey::Model,
                    Permissions => ConfigKey::Mode,
                    _ => ConfigKey::ThoughtLevel,
                };
                if arg.is_empty() {
                    self.active_modal = Some(ActiveModal::SessionAction {
                        sid,
                        dialog: CommandDialog::Options(key),
                    });
                } else if self.command_options(key).iter().any(|opt| opt.value == arg) {
                    self.set_config(key, arg.to_owned(), cx);
                } else {
                    self.composer
                        .update(cx, |st, cx| st.set_value(raw.to_owned(), window, cx));
                    self.show_toast(format!("无效选项，请输入 /{} 查看可用值", cmd.name()), cx);
                }
            }
            Archive => self.run_command(sid, SessionCommand::Archive(true), cx),
            Compact => self.run_command(sid, SessionCommand::Compact, cx),
            Side => self.run_command(sid, SessionCommand::Side, cx),
            Fork => self.run_command(sid, SessionCommand::Fork, cx),
            Share => self.run_command(sid, SessionCommand::Share, cx),
        }
        cx.notify();
        true
    }

    pub fn return_to_parent(&mut self, child: &str, cx: &mut Context<Self>) {
        if let Some(parent) = self.side_parents.get(child).cloned()
            && self
                .service
                .session_snapshot(&parent)
                .is_some_and(|s| !s.record.archived)
        {
            self.select_session(parent, cx);
        } else {
            self.show_toast("原会话已删除或归档", cx);
        }
    }

    pub fn run_command(&mut self, sid: String, command: SessionCommand, cx: &mut Context<Self>) {
        if !self.command_busy.insert(sid.clone()) {
            return;
        }
        let service = self.service.clone();
        let runtime = service.runtime().clone();
        let target = sid.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { service.execute_command(&target, command).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            let _ = this.update(cx, |this, cx| {
                this.command_busy.remove(&sid);
                let current = this.selected_session_id.as_ref() == Some(&sid);
                match result {
                    Ok(CommandOutcome::Created { session_id, side }) => {
                        if side {
                            this.side_parents.insert(session_id.clone(), sid);
                            this.save_ui_prefs();
                        }
                        if current && this.domain == crate::app_view::DomainTab::Agent {
                            this.select_session(session_id, cx);
                        }
                        this.show_toast(
                            if side {
                                "侧边聊天已创建，可用 /back 返回"
                            } else {
                                "已创建会话分支"
                            },
                            cx,
                        );
                    }
                    Ok(CommandOutcome::Archived(archived)) => {
                        if current && archived {
                            this.selected_session_id = None;
                            this.save_ui_prefs();
                        }
                        this.show_toast(
                            if archived {
                                "会话已归档"
                            } else {
                                "已取消归档"
                            },
                            cx,
                        );
                    }
                    Ok(CommandOutcome::Snapshot(link)) => {
                        this.copy_text_with_feedback(
                            "chat-snapshot",
                            link,
                            Some("已复制本机快照链接，未上传对话"),
                            cx,
                        );
                    }
                    Ok(CommandOutcome::Message(msg)) => this.show_toast(msg, cx),
                    Err(err) => this.show_toast(format!("指令执行失败 · {err}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn command_options(&self, key: ConfigKey) -> Vec<aio_agent::SelectOption> {
        let Some(snap) = self.current_snapshot() else {
            return vec![];
        };
        let defaults = self.service.provider(snap.record.agent_kind).options();
        let (options, fallback) = match key {
            ConfigKey::Mode => (snap.config.available_modes, defaults.available_modes),
            ConfigKey::ThoughtLevel => (
                snap.config.available_thought_levels,
                defaults.available_thought_levels,
            ),
            ConfigKey::Model => (snap.config.available_models, defaults.available_models),
        };
        if options.is_empty() {
            fallback
        } else {
            options
        }
    }

    pub fn render_command_dialog(
        &self,
        sid: String,
        dialog: CommandDialog,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut body = div().flex().flex_col().gap_3().p_4();
        let title = match dialog {
            CommandDialog::Feedback => {
                body=body.child(div().text_color(c(TEXT_SECONDARY)).child("确认后将发送反馈文字和会话 ID 给 Codex，不附加日志。请勿填写密钥或敏感信息。"))
                    .child(form_input(&self.feedback_input,false))
                    .child(div().flex().justify_end().gap_2()
                    .child(Button::new("cancel-feedback").small().ghost().label("取消").on_click(cx.listener(|this,_,_,cx|this.close_modal(cx))))
                    .child(Button::new("confirm-feedback").primary().small().label("发送反馈")
                        .on_click(cx.listener(move|this,_,_,cx|{
                            let reason=this.feedback_input.read(cx).value().trim().to_owned();
                            if reason.is_empty(){this.show_toast("请填写反馈内容",cx);return;}
                            this.close_modal(cx);
                            this.run_command(sid.clone(),SessionCommand::Feedback(reason),cx);
                        }))));
                "发送反馈"
            }
            CommandDialog::Speed => {
                body = body
                    .child(
                        div()
                            .text_color(c(TEXT_SECONDARY))
                            .child("快速模式会增加用量。只影响当前会话后续发送的消息。"),
                    )
                    .child(div().flex().gap_2().children(
                        [(false, "标准速度"), (true, "快速模式")].map(|(enabled, label)| {
                            let sid = sid.clone();
                            Button::new(label)
                                .small()
                                .outline()
                                .label(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_modal(cx);
                                    this.run_command(
                                        sid.clone(),
                                        SessionCommand::Fast(enabled),
                                        cx,
                                    );
                                }))
                        }),
                    ));
                "选择会话速度"
            }
            CommandDialog::FullAccess(value) => {
                let detail = self
                    .command_options(ConfigKey::Mode)
                    .into_iter()
                    .find(|option| option.value == value)
                    .and_then(|option| option.description)
                    .unwrap_or_else(|| "自动执行命令和修改文件".into());
                body = body
                    .child(
                        div()
                            .text_color(c(ACCENT_AMBER))
                            .child(format!("{detail}。仅在可信目录中启用。")),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel-access")
                                    .small()
                                    .ghost()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                Button::new("confirm-access")
                                    .small()
                                    .primary()
                                    .label("允许完全访问")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_modal(cx);
                                        this.service.spawn_set_config_option(
                                            sid.clone(),
                                            ConfigKey::Mode,
                                            value.clone(),
                                        );
                                    })),
                            ),
                    );
                "启用完全访问权限？"
            }
            CommandDialog::Options(key) => {
                let options = self.command_options(key);
                let current = self.current_snapshot().and_then(|s| match key {
                    ConfigKey::Model => s.config.model,
                    ConfigKey::Mode => s.config.mode,
                    ConfigKey::ThoughtLevel => s.config.thought_level,
                });
                body = body
                    .when(options.is_empty(), |d| {
                        d.child("当前没有可选项，请先连接会话。")
                    })
                    .child(
                        div()
                            .id("slash-command-options")
                            .max_h(px(290.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(options.into_iter().map(|opt| {
                                let selected = Some(&opt.value) == current.as_ref();
                                let value = opt.value;
                                let target = sid.clone();
                                Button::new(SharedString::from(format!("option-{value}")))
                                    .ghost()
                                    .small()
                                    .w_full()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .justify_between()
                                            .child(opt.name)
                                            .child(div().text_color(c(TEXT_SECONDARY)).child(
                                                if selected {
                                                    "✓".into()
                                                } else {
                                                    value.clone()
                                                },
                                            )),
                                    )
                                    .when_some(opt.description, |b, description| {
                                        b.tooltip(description)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_modal(cx);
                                        if this.selected_session_id.as_ref() == Some(&target) {
                                            this.set_config(key, value.clone(), cx);
                                        }
                                    }))
                            })),
                    );
                match key {
                    ConfigKey::Model => "选择模型",
                    ConfigKey::Mode => "执行权限模式",
                    ConfigKey::ThoughtLevel => "推理强度",
                }
            }
        };
        div()
            .w(px(ModalSize::Sm.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(title, None, "close-session-command", cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_arguments_keep_their_case_and_paths_are_not_commands() {
        assert_eq!(
            split_command(" /feedback  Keep Case  "),
            Some(("feedback", "Keep Case"))
        );
        assert_eq!(split_command("/fast\ton"), Some(("fast", "on")));
        assert_eq!(split_command("/compact"), Some(("compact", "")));
        for message in [
            "/",
            "/tmp/a.txt 请检查",
            "请帮忙 /init",
            "$skill",
            "//server/path",
        ] {
            assert_eq!(split_command(message), None);
        }
    }

    #[test]
    fn agent_menu_only_lists_supported_actions() {
        assert!(agent_actions(&[], false).is_empty());
        let actions = [AgentCommand::Side, AgentCommand::Fast];
        let list = agent_actions(&actions, true);
        assert_eq!(
            list.iter().map(|cmd| cmd.name.as_str()).collect::<Vec<_>>(),
            ["side", "fast"]
        );
        assert!(list[1].description.contains("已开启"));
    }
}

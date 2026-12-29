use aio_agent::{AgentCommand, SelectOption, SessionConfigState, choices};

pub const FULL_ACCESS: &str = "bypassPermissions";

/// `--permission-mode` choices of Claude Code 2.1. `bypassPermissions` is only accepted at
/// runtime when the process was launched with `--allow-dangerously-skip-permissions`.
pub const MODES: [(&str, &str, &str); 5] = [
    ("default", "请求批准", "编辑文件与执行命令前询问"),
    ("acceptEdits", "自动编辑", "自动批准文件修改，终端命令仍需确认"),
    ("plan", "规划模式", "仅分析与制定计划，不直接改动文件"),
    ("dontAsk", "拒绝敏感操作", "不弹窗询问，需要权限的操作直接拒绝"),
    (
        FULL_ACCESS,
        "完全访问权限",
        "跳过全部权限检查，可读写工作区外文件并联网",
    ),
];

/// `--model` aliases resolved by Claude Code itself. `default` follows the user's own
/// Claude Code configuration (`model` in settings.json or the `ANTHROPIC_MODEL` env var).
pub const MODELS: [(&str, &str); 5] = [
    ("default", "默认（跟随 Claude Code 配置）"),
    ("sonnet", "Sonnet"),
    ("opus", "Opus"),
    ("haiku", "Haiku"),
    ("opusplan", "Opus Plan"),
];

pub fn commands() -> &'static [AgentCommand] {
    use AgentCommand::*;
    &[Compact, Model, Permissions]
}

pub fn options() -> SessionConfigState {
    SessionConfigState {
        available_modes: choices(&MODES),
        available_models: MODELS
            .iter()
            .map(|(value, name)| SelectOption {
                value: (*value).into(),
                name: (*name).into(),
                description: None,
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_agent::AgentProvider;

    #[test]
    fn options_expose_modes_and_models_but_no_thought_levels() {
        let options = options();
        assert!(options.available_modes.iter().any(|m| m.value == FULL_ACCESS));
        assert!(options.available_models.iter().any(|m| m.value == "default"));
        // Effort is a spawn-time `--effort` flag in Claude Code; no runtime control exists.
        assert!(options.available_thought_levels.is_empty());
        let _ = crate::Claude.kind();
    }
}

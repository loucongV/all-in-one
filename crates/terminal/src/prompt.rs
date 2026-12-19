//! Prompt setup is confined to the new interactive shell. No input is sent to the PTY.
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

use crate::Shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStyle {
    #[default]
    Aio,
    Shell,
}

// Keep the script a separate argument, including when wsl.exe forwards it. Bash reads
// the rc file from a pipe before displaying its first prompt or reading any input.
const BASH_INIT: &str = r#"exec "$BASH" --rcfile <(printf "%s\n" "$1") -i"#;
const BASH_RC: &str = include_str!("prompt.bash");
const ZSH_INIT: &str = include_str!("prompt.zsh");
const FISH_INIT: &str = r#"
function fish_prompt
    set -l code $status
    printf '\e[1;94;40m AIO \e[0;37m %s ' (prompt_pwd)
    if test $code -eq 0
        printf '\e[32m>'
    else
        printf '\e[31m%d >' $code
    end
    printf '\e[0m '
end
function fish_right_prompt
end"#;
const POWERSHELL_INIT: &str = r#"function global:prompt {
    $ok = $?
    $esc = [char]27
    $dir = $executionContext.SessionState.Path.CurrentLocation.Path
    if ($dir -eq $HOME) { $dir = '~' }
    $marker = if ($ok) { "$esc[32m>" } else { "$esc[31m>" }
    "$esc[1;94;40m AIO $esc[0;37m $dir $marker$esc[0m "
}"#;
const POSIX_PROMPT: &str = "\x1b[1;94;40m AIO \x1b[0;37m ${PWD} \x1b[32m>\x1b[0m ";

// Let the target distribution choose the executable. Never substitute a host shell.
const WSL_INIT: &str = r#"
case "${SHELL##*/}" in
    bash) exec "$SHELL" -c "$1" aio "$2" ;;
    zsh) exec "$SHELL" -dfc "$3" aio "$SHELL" ;;
    fish) exec "$SHELL" -i -C "$4" ;;
    sh|dash) PS1="$5" exec "$SHELL" -i ;;
    *) exec "$SHELL" -i ;;
esac"#;

pub(super) fn configure(command: &mut CommandBuilder, shell: &Shell) {
    let Shell::Local(path) = shell else {
        command.args([
            "--exec",
            "/bin/sh",
            "-c",
            WSL_INIT,
            "aio",
            BASH_INIT,
            BASH_RC,
            ZSH_INIT,
            FISH_INIT,
            POSIX_PROMPT,
        ]);
        return;
    };
    match path.file_stem().and_then(|name| name.to_str()) {
        Some("bash") => command.args(["-c", BASH_INIT, "aio", BASH_RC]),
        Some("zsh") => {
            command.args(["-dfc", ZSH_INIT, "aio"]);
            command.arg(path);
        }
        Some("fish") => command.args(["-i", "-C", FISH_INIT]),
        Some("sh" | "dash") => command.env("PS1", POSIX_PROMPT),
        Some("pwsh" | "powershell") => {
            command.args(["-NoLogo", "-NoExit", "-Command", POWERSHELL_INIT])
        }
        // Windows interop does not carry the WSL process's PROMPT environment variable.
        Some("cmd") => command.args([
            "/k",
            "prompt",
            "$E[1;94;40m$SAIO$S$E[0;37m$S$P$S$E[32m$G$E[0m$S",
        ]),
        _ => {}
    }
}

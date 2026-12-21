//! Shell integration is scoped to the new child process. No input is sent to its PTY.
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

use crate::Shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStyle {
    // The old default was saved automatically even when users never changed it.
    #[default]
    #[serde(alias = "aio")]
    Shell,
    Minimal,
}

// Pass the startup script as a separate argument, including through wsl.exe.
// The interactive Bash reads the rc file from a pipe before the first prompt.
const BASH_INIT: &str = r#"exec "$BASH" --rcfile <(printf "%s\n" "$1") -i"#;
const FISH_INIT: &str = r#"
function __aio_start --on-event fish_preexec
    printf '\e]133;C\a'
end
function __aio_finish --on-event fish_postexec
    printf '\e]133;D;%d\a' $status
end
if test @STYLE@ = minimal
    function fish_prompt
        set -l dir $PWD
        if test "$dir" = "$HOME"
            set dir '~'
        else if string match -q "$HOME/*" -- "$dir"
            set dir (string replace "$HOME" '~' -- "$dir")
        end
        printf '\e[34m%s \e[32m❯\e[0m ' "$dir"
    end
    function fish_right_prompt
    end
end"#;
const POWERSHELL_INIT: &str = r#"
$global:__aioNativePrompt = $function:prompt
if (Test-Path Function:PSConsoleHostReadLine) {
    $global:__aioReadLine = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__aioReadLine
        if (![string]::IsNullOrWhiteSpace($line)) {
            [Console]::Write(('{0}]133;C{1}' -f [char]27, [char]7))
        }
        return $line
    }
}
function global:prompt {
    $ok = $?
    $esc = [char]27
    [Console]::Write(('{0}]133;D;{1}{2}' -f $esc, [int](!$ok), [char]7))
    if ('@STYLE@' -eq 'shell') { return & $global:__aioNativePrompt }
    $dir = $executionContext.SessionState.Path.CurrentLocation.Path
    if ($dir -eq $HOME) { $dir = '~' }
    "$esc[34m$dir $esc[32m❯$esc[0m "
}"#;
const POSIX_MINIMAL: &str = "\x1b[34m${PWD} \x1b[32m❯\x1b[0m ";

// Let the target distribution choose the executable. Never substitute a host shell.
const WSL_INIT: &str = r#"
case "${SHELL##*/}" in
    bash) exec "$SHELL" -c "$1" aio "$2" ;;
    zsh) exec "$SHELL" -dfc "$3" aio "$SHELL" ;;
    fish) exec "$SHELL" -i -C "$4" ;;
    sh|dash) if [ -n "$5" ]; then export PS1="$5"; fi ;;
esac
exec "$SHELL" -i"#;

fn posix_script(script: &str, mode: &str) -> String {
    // Strip Windows CRLF line endings (e.g. from `git checkout` on Windows CI) so POSIX shells
    // inside WSL/Linux never fail with `syntax error near unexpected token $'{\r''`.
    script.replace("\r\n", "\n").replace("@STYLE@", mode)
}

pub(super) fn configure(command: &mut CommandBuilder, shell: &Shell, style: PromptStyle) {
    let mode = match style {
        PromptStyle::Shell => "shell",
        PromptStyle::Minimal => "minimal",
    };
    let init = |script: &str| script.replace("@STYLE@", mode);
    let wsl_init = posix_script(WSL_INIT, mode);
    let bash_init = posix_script(BASH_INIT, mode);
    let bash = || posix_script(include_str!("prompt.bash"), mode);
    let zsh = || posix_script(include_str!("prompt.zsh"), mode);
    let fish = || posix_script(FISH_INIT, mode);
    let Shell::Local(path) = shell else {
        command.args([
            "--exec",
            "/bin/sh",
            "-c",
            &wsl_init,
            "aio",
            &bash_init,
            &bash(),
            &zsh(),
            &fish(),
            if style == PromptStyle::Minimal {
                POSIX_MINIMAL
            } else {
                ""
            },
        ]);
        return;
    };
    match path.file_stem().and_then(|name| name.to_str()) {
        Some("bash") => command.args(["-c", &bash_init, "aio", &bash()]),
        Some("zsh") => {
            command.args(["-dfc", &zsh(), "aio"]);
            command.arg(path);
        }
        Some("fish") => command.args(["-i", "-C", &fish()]),
        Some("sh" | "dash") if style == PromptStyle::Minimal => command.env("PS1", POSIX_MINIMAL),
        Some("pwsh" | "powershell") => {
            command.args(["-NoLogo", "-NoExit", "-Command", &init(POWERSHELL_INIT)])
        }
        Some("cmd") if style == PromptStyle::Minimal => {
            command.args(["/k", "prompt", "$E[34m$P$S$E[32m$G$E[0m$S"])
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_prompt_scripts_strip_crlf_for_wsl_bash() {
        let crlf_sample = "__aio_minimal() {\r\n  echo @STYLE@\r\n}\r\n";
        let normalized = posix_script(crlf_sample, "minimal");
        assert!(!normalized.contains('\r'));
        assert_eq!(normalized, "__aio_minimal() {\n  echo minimal\n}\n");

        for script in [
            WSL_INIT,
            BASH_INIT,
            include_str!("prompt.bash"),
            include_str!("prompt.zsh"),
            FISH_INIT,
        ] {
            assert!(!posix_script(script, "shell").contains('\r'));
        }
    }
}

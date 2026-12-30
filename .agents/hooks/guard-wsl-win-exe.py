#!/usr/bin/env python3
"""Antigravity PreToolUse guard for WSL -> Windows interop & GPUI D3D11 shaders.

Prevents two recurring workflow failures in this workspace:
1. Invoking Windows `.exe` binaries (e.g. `powershell.exe`, `tasklist.exe`, `cmd.exe`)
   from WSL without closing stdin (`</dev/null`) or without `-InputFormat None` for
   PowerShell, which causes the tool call to hang indefinitely waiting on stdin EOF.
2. Running `cargo xwin build` for `aio-app` without `GPUI_SHADERS_DIR` when precompiled
   D3D11 shaders are needed, which produces a headless binary that fails to open GPUI.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import sys
from pathlib import Path

WRAPPER_COMMANDS = {
    "env",
    "timeout",
    "setsid",
    "nohup",
    "exec",
    "command",
    "nice",
    "ionice",
    "time",
    "sudo",
}
SHELL_COMMANDS = {"bash", "sh", "zsh", "dash"}
POWERSHELL_BINS = {"powershell.exe", "pwsh.exe"}
STDIN_SENSITIVE_WIN_BINS = POWERSHELL_BINS | {
    "cmd.exe",
    "tasklist.exe",
    "taskkill.exe",
    "wmic.exe",
    "reg.exe",
    "sc.exe",
    "netstat.exe",
    "where.exe",
    "whoami.exe",
    "certutil.exe",
    "clip.exe",
}
ENV_ASSIGN_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=.*$")


def is_wsl() -> bool:
    if os.environ.get("AIO_HOOK_FORCE_WSL") == "1":
        return True
    try:
        return "microsoft" in Path("/proc/version").read_text(encoding="utf-8", errors="ignore").lower()
    except OSError:
        return False


def split_top_level_segments(cmd: str) -> list[tuple[str, bool]]:
    """Splits a shell command line into `(segment, piped_in)` respecting quotes."""
    segments: list[tuple[str, bool]] = []
    buf: list[str] = []
    in_single = False
    in_double = False
    escaped = False
    piped_in = False
    i = 0
    n = len(cmd)

    def flush(next_piped: bool) -> None:
        nonlocal piped_in
        seg = "".join(buf).strip()
        buf.clear()
        if seg:
            segments.append((seg, piped_in))
        piped_in = next_piped

    while i < n:
        ch = cmd[i]
        if escaped:
            buf.append(ch)
            escaped = False
            i += 1
            continue
        if ch == "\\" and not in_single:
            buf.append(ch)
            escaped = True
            i += 1
            continue
        if ch == "'" and not in_double:
            in_single = not in_single
            buf.append(ch)
            i += 1
            continue
        if ch == '"' and not in_single:
            in_double = not in_double
            buf.append(ch)
            i += 1
            continue

        if not in_single and not in_double:
            two = cmd[i : i + 2]
            if two in ("&&", "||"):
                flush(False)
                i += 2
                continue
            if ch in (";", "\n"):
                flush(False)
                i += 1
                continue
            if ch == "|":
                # `|&` also pipes stdout+stderr into next command
                flush(True)
                i += 2 if two == "|&" else 1
                continue

        buf.append(ch)
        i += 1

    flush(False)
    return segments


def has_stdin_redirection(segment: str) -> bool:
    # Matches `</dev/null`, `< /dev/null`, `0</dev/null`, `<<<`, `<<`, `<file`
    return bool(re.search(r"(?:^|[\s;|&])(?:0?<(?:/dev/null|\s*/dev/null|<<?|[^\s>&]))", segment))


def tokenize_segment(segment: str) -> list[str]:
    try:
        return shlex.split(segment, posix=True)
    except ValueError:
        return segment.split()


def extract_executable_and_args(tokens: list[str]) -> tuple[str, list[str], dict[str, str]]:
    """Skips leading env assignments and wrapper binaries to find the actual command."""
    env_vars: dict[str, str] = {}
    i = 0
    n = len(tokens)
    while i < n:
        tok = tokens[i]
        if tok in ("(", "{", "!", "if", "then", "else", "elif", "do", "while", "until"):
            i += 1
            continue
        if ENV_ASSIGN_RE.match(tok):
            k, v = tok.split("=", 1)
            env_vars[k] = v
            i += 1
            continue
        base = os.path.basename(tok).lower()
        if base in WRAPPER_COMMANDS:
            i += 1
            # Skip wrapper flags and timeout duration token
            while i < n and tokens[i].startswith("-"):
                flag = tokens[i]
                i += 1
                if base == "timeout" and flag in ("-k", "--kill-after", "-s", "--signal") and i < n:
                    i += 1
                elif base == "env" and flag in ("-u", "--unset", "-C", "--chdir") and i < n:
                    i += 1
            if base == "timeout" and i < n and re.match(r"^\d+(\.\d+)?[smhd]?$", tokens[i]):
                i += 1
            continue
        return tok, tokens[i + 1 :], env_vars
    return "", [], env_vars


def has_powershell_input_format_none(args: list[str]) -> bool:
    for idx, arg in enumerate(args):
        low = arg.lower()
        if low in ("-inputformat:none", "/inputformat:none"):
            return True
        if low in ("-inputformat", "-i", "/inputformat") and idx + 1 < len(args):
            if args[idx + 1].lower() == "none":
                return True
    return False


def check_command_line(command_line: str, cwd: str, outer_has_stdin: bool = False) -> str | None:
    if not command_line.strip():
        return None

    env_exported_shaders = "GPUI_SHADERS_DIR=" in command_line

    for segment, piped_in in split_top_level_segments(command_line):
        seg_has_stdin = outer_has_stdin or piped_in or has_stdin_redirection(segment)
        tokens = tokenize_segment(segment)
        exe, args, env_vars = extract_executable_and_args(tokens)
        if not exe:
            continue

        base = os.path.basename(exe).lower()

        # Recursively check `bash -c '...'` / `sh -c '...'`
        if base in SHELL_COMMANDS:
            for idx, arg in enumerate(args):
                if arg in ("-c", "-lc", "-ec", "-ceu") and idx + 1 < len(args):
                    nested = check_command_line(args[idx + 1], cwd, outer_has_stdin=seg_has_stdin)
                    if nested:
                        return nested
                    break
            continue

        # Guard 1: WSL invoking Windows `.exe` binaries without closing stdin / InputFormat None
        if base in STDIN_SENSITIVE_WIN_BINS or base.endswith(".exe"):
            if base in POWERSHELL_BINS:
                missing: list[str] = []
                if not seg_has_stdin:
                    missing.append("关闭 stdin（追加 </dev/null）")
                if not piped_in and not has_powershell_input_format_none(args):
                    missing.append("传入 -InputFormat None")
                if missing:
                    return (
                        f"WSL 调用 {base} 缺少：{' 与 '.join(missing)}，在非交互管道下极易无限挂起。"
                        "请补齐 `-NoProfile -NonInteractive -InputFormat None ... </dev/null`；"
                        "若用于检查或启停 Windows DEV 应用，请直接运行 `./scripts/dev-win.sh --status` / `--logs` / `--no-build`。"
                    )
            elif not seg_has_stdin:
                return (
                    f"WSL 调用 Windows 可执行文件 `{base}` 未关闭 stdin（缺少 `</dev/null`），容易在互操作管道上挂起。"
                    f"请为该命令追加 `</dev/null`（检查 DEV 进程优先使用 `./scripts/dev-win.sh --status`）。"
                )

        # Guard 2: Raw `cargo xwin build` for aio-app without GPUI_SHADERS_DIR
        if base == "cargo" and len(args) >= 2 and args[0] == "xwin" and args[1] == "build":
            if "GPUI_SHADERS_DIR" not in env_vars and not env_exported_shaders:
                shaders_dir = Path(cwd) / "target/x86_64-pc-windows-msvc/gpui-shaders"
                if (shaders_dir / "quad_ps.cso").is_file() or (Path(cwd) / "scripts/dev-win.sh").is_file():
                    return (
                        "检测到裸跑 `cargo xwin build` 未设置 `GPUI_SHADERS_DIR`，会导致 `gpui_renderer_d3d11` 缺失编译好的 D3D11 着色器，Windows 启动后无法打开窗口。"
                        "请改用 `./scripts/dev-win.sh`（或 `--build-only`），或显式设置 `GPUI_SHADERS_DIR=\"$PWD/target/x86_64-pc-windows-msvc/gpui-shaders\"`。"
                    )

    return None


def main() -> int:
    raw = sys.stdin.read()
    if not raw.strip():
        print(json.dumps({"decision": "allow"}))
        return 0
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError:
        print(json.dumps({"decision": "allow"}))
        return 0

    if not is_wsl():
        print(json.dumps({"decision": "allow"}))
        return 0

    tool_call = payload.get("toolCall") or {}
    args = tool_call.get("args") or {}
    cmd = args.get("CommandLine") or args.get("commandLine") or ""
    cwd = payload.get("cwd") or os.getcwd()

    reason = check_command_line(cmd, cwd)
    if reason:
        print(json.dumps({"decision": "deny", "reason": reason}, ensure_ascii=False))
    else:
        print(json.dumps({"decision": "allow"}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

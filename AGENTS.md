# All-in-One (AIO) 项目开发规范（Agent 必读）

## 1. 常用构建与验证命令
- **Clippy（零警告红线）**：
  ```bash
  export PATH="$HOME/.cargo/bin:$PATH"
  cargo clippy --locked --workspace --all-targets -- -D warnings
  ```
- **单元测试（隔离 `$HOME` 避免污染本机真实配置）**：
  ```bash
  export PATH="$HOME/.cargo/bin:$PATH"
  RUSTUP_HOME="$HOME/.rustup" CARGO_HOME="$HOME/.cargo" HOME=/tmp/aio-test-home \
    cargo test --locked -p aio-app
  ```
- **Windows 交叉编译与 DEV 启动（必须携带 D3D11 着色器目录）**：
  - 优先直接使用 `./scripts/dev-win.sh`（自动预编译并注入 `GPUI_SHADERS_DIR`，并在启动后校验真实 GPUI 窗口打开与 `dev-stderr.log`）：
    - 编译并启动/重启 DEV：`./scripts/dev-win.sh </dev/null`
    - 仅编译 Windows 产物：`./scripts/dev-win.sh --build-only </dev/null`
    - 仅重拷并重启上次产物：`./scripts/dev-win.sh --no-build </dev/null`
    - 查看 DEV 进程状态与日志：`./scripts/dev-win.sh --status </dev/null`
    - 仅查看日志：`./scripts/dev-win.sh --logs </dev/null`
    - 仅停止 DEV：`./scripts/dev-win.sh --stop </dev/null`
  - **严禁裸跑 `cargo xwin build -p aio-app --target x86_64-pc-windows-msvc` 而不设置 `GPUI_SHADERS_DIR`**（会导致 `gpui_renderer_d3d11` 缺失编译好的 `.cso` 着色器，`aio-dev.exe` 启动后无法打开窗口）。若单独运行 `cargo xwin build`，必须显式带上：
    `GPUI_SHADERS_DIR="$PWD/target/x86_64-pc-windows-msvc/gpui-shaders"`。

## 2. WSL 调用 Windows 可执行文件防挂起红线（极重要）
在 WSL 非交互式子进程中调用 Windows `.exe`（尤其是 `powershell.exe` / `pwsh.exe` / `cmd.exe` / `tasklist.exe` / `taskkill.exe`）时，若继承了未关闭的管道 stdin，进程会无限挂起等待 EOF：
1. **查看/启停 DEV 应用一律使用 `./scripts/dev-win.sh --status / --logs / --stop / --no-build`**，禁止手写裸 `powershell.exe Get-Process` 等排查命令。
2. **任何从 WSL 调起的 Windows `.exe` 必须满足**：
   - 关闭标准输入：`</dev/null`（或通过管道/`<<<`/`<<` 显式提供有限输入）；
   - 调用 `powershell.exe` / `pwsh.exe` 且不读 stdin 时，**必须**带上 `-NoProfile -NonInteractive -InputFormat None`；
   - 建议加 `timeout 20s` 防止 Windows 互操作异常卡死。
3. **Rust 代码中非交互调用 `powershell.exe`** 必须同时设置 `.stdin(Stdio::null())`（或走 `ExecutionEnv::exec*`）并传入 `"-NoProfile", "-NonInteractive", "-InputFormat", "None"`。

## 3. Git 协作约定
- 默认在当前特性/修复分支开发、提交并推送；禁止直接提交、推送或代合并到 `main` / `master`。
- 每次提交前先核对 `git diff --stat`，确保 Clippy 零警告与相关单测通过。

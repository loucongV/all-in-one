<div align="center">

<img src="crates/app/assets/icons/aio.png" alt="All-in-One Logo" width="88" height="88" />

# All-in-One (`aio`)

**原生 Rust + GPUI 一体化 AI 工程工作台**

将 **多智能体协作、代码阅读与 Git/构建、原生终端与 SSH/SFTP、SQL/Redis 数据库、加密凭据与本地知识库** 融为一体。

[![CI](https://github.com/loucongV/all-in-one/actions/workflows/ci.yml/badge.svg)](https://github.com/loucongV/all-in-one/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/loucongV/all-in-one?style=flat-square)](https://github.com/loucongV/all-in-one/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-34D399?style=flat-square)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%20GPUI%200.3-F97316?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20Windows%20%7C%20macOS-38BDF8?style=flat-square)](#下载与安装)

简体中文 · [English](README_EN.md) · [更新日志](CHANGELOG.md) · [UI 设计规范](docs/UI-SYSTEM.md) · [贡献指南](CONTRIBUTING.md)

</div>

---

## 核心特性

### 1. 多智能体协作工作台（Agent Workbench）
- **多协议原生接入**：同时支持 **Antigravity（`agy` ACP）**、**OpenAI Codex（`codex` App Server）**、**Claude Code（`claude` 双向 stream-json）** 与 **Kimi Code（`kimi` ACP）**，实时流式输出、思考过程与工具调用时间线、权限审批以及上下文/配额遥测一目了然。
- **原位切换与跨 Agent 上下文交接**：在同一会话中无损切换 Agent（支持快速秒切与自动生成交接摘要），并支持新建或复用 **Git Worktree** 实现多任务隔离。
- **总控 Bot 抽屉 & 微信远程控制**：任意工作域随时按 `Ctrl+Shift+B`（macOS `⌘⇧B`）唤出右侧总控 Bot；支持微信扫码绑定、手机端远程下发指令与带编号防误触的权限审批。
- **内置本地 MCP Server**：统一向接入的智能体暴露工作区工具能力。

### 2. 代码工作台（Code Workbench）
- **OpenIDEA 内核 + Tree-sitter + LSP**：零侵入式后台索引（缓存位于应用数据目录，不污染项目仓库），支持语法高亮、跳转定义/引用、悬停提示、**Search Everywhere（双击 `Shift`）** 与 **HTTP Endpoint 路由直跳（`Ctrl+\`）**。
- **分栏编辑与统一 Markdown 体验**：支持主/分栏独立标签组、Markdown 源码与富文本预览统一体验，划选代码或文档均可直接弹出气泡一键引用到 AI 会话。
- **可视化 Git 与多语言构建**：内置 Diff 审阅、暂存/提交/拉取/推送、分支管理、虚拟滚动提交日志，以及 Maven / Gradle / Cargo / Go / Node / Python 一键构建与报错定位。

### 3. 原生终端、主机监控 & SSH / SFTP
- **GPU 加速终端**：基于 `alacritty_terminal` + `portable-pty`，支持多标签、任意方向嵌套分屏、本地与 **Windows / WSL 透明穿透**。
- **主机库、实时监控 & 内置 SFTP**：统一管理 SSH 主机与标签分组，支持远端 Linux 服务器 CPU / 内存 / 磁盘 / 网络 / NVIDIA GPU / 华为昇腾 NPU 实时监控面板，以及底部/右侧可停靠 SFTP 文件管理；点击顶栏产品图标可随时查看本机实时负载。

### 4. SQL & Redis 数据库工作台
- **多引擎支持**：**MySQL、PostgreSQL、TiDB、ClickHouse、SQLite** 与 **Redis（单机 / 集群 / TLS）**，配备各引擎专属图标与三级联菜单。
- **高密度工程体验**：百万级结果集虚拟滚动、多行框选与 `Ctrl+C` 多格式提取（`TSV` / `CSV` / `SQL Inserts` / `SQL Updates` / `WHERE`）及异步导出、表结构与 DDL 浏览、SQL 执行历史，以及为标注 `生产` / `prod` 的连接自动开启写操作二次确认。

### 5. 加密凭据库 & 本地知识库（Vault + LLM Wiki）
- **凭据安全隔离**：所有密码与密钥均由系统密钥链（macOS Keychain / Windows 凭据管理器 / Linux Secret Service）或 WSL2 Windows DPAPI 保护，绝不明文落盘 SQLite。
- **全局速查与本地 Wiki**：随时按 `Ctrl+Shift+K`（macOS `⌘⇧K`）秒搜凭据、带变量模板的常用命令与知识文档；支持本地 Markdown Wiki、SQLite FTS5 全文检索、双向链接与明文密钥检查。

### 6. 双主题设计体系
- 内置 **Vibrancy Obsidian（深色）** 与 **Neutral Alabaster（护眼浅色）** 双主题悬浮圆角岛屿架构与 7 档语义排版体系，支持实时界面缩放（`Ctrl+=` / `Ctrl+-` / `Ctrl+0`）与全局快捷键速查（`Ctrl+/`）。详情参见 [docs/UI-SYSTEM.md](docs/UI-SYSTEM.md)。

---

## 下载与安装

前往 [GitHub Releases](https://github.com/loucongV/all-in-one/releases) 下载对应平台的预编译安装包（均附带 `SHA256SUMS.txt` 校验文件）：

| 平台 | 架构 | 安装包 | 说明 |
| :--- | :--- | :--- | :--- |
| **Windows** | `x86_64` | `All-in-One-1.0.1-windows-x86_64-setup.exe` | Inno Setup 用户级安装程序（免管理员权限，支持原地升级） |
| **Windows** | `x86_64` | `All-in-One-1.0.1-windows-x86_64-portable.zip` | 绿色便携包，解压即运行 `aio.exe` |
| **macOS** | Apple Silicon (`arm64`) | `All-in-One-1.0.1-macos-arm64.dmg` | 拖拽 `All-in-One.app` 到 `Applications` |
| **macOS** | Intel (`x86_64`) | `All-in-One-1.0.1-macos-x86_64.dmg` | 拖拽 `All-in-One.app` 到 `Applications` |
| **Linux** | `x86_64` | `all-in-one_1.0.1_amd64.deb` | Debian / Ubuntu 系：`sudo apt install ./all-in-one_1.0.1_amd64.deb` |
| **Linux** | `x86_64` | `All-in-One-1.0.1-linux-x86_64.tar.gz` | 通用便携包，内含 `aio` 二进制、`.desktop` 与图标 |

> **macOS 首次打开提示**：开源版本目前采用本地 ad-hoc 签名、未经 Apple 公证。若系统提示「已损坏」或「无法验证开发者」，在终端执行一次以下命令即可正常打开：
> ```bash
> xattr -dr com.apple.quarantine /Applications/All-in-One.app
> ```

> **Linux 运行依赖**：桌面环境需具备 Wayland 或 X11 运行时、Vulkan/GPU 驱动及 `libdbus-1-3`、`libxkbcommon0`、`libfontconfig1`。

---

## 从源码构建

### 环境要求
- **Rust**：Stable 工具链（Edition 2024，推荐 Rust 1.87+）
- **Linux（Ubuntu / Debian）**：
  ```bash
  sudo apt-get update && sudo apt-get install -y \
    pkg-config cmake build-essential \
    libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libfontconfig1-dev libfreetype6-dev libasound2-dev libvulkan-dev
  ```
- **macOS**：安装 Xcode Command Line Tools（`xcode-select --install`）
- **Windows**：安装 Visual Studio 2022 Build Tools（C++ 桌面开发 / MSVC x64）

### 编译与运行
```bash
git clone https://github.com/loucongV/all-in-one.git
cd all-in-one

# 开发模式运行
cargo run -p aio-app

# 构建 Release 二进制
cargo build --release --locked -p aio-app

# 运行全工作区 Lint 与测试
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## 仓库架构

```text
all-in-one/
├── crates/
│   ├── app/          # GPUI 原生桌面应用界面、主题系统与各工作域视图
│   ├── workbench/    # 会话编排、持久化、跨 Agent 交接、MCP Server、远程审批与 Wiki/Vault
│   ├── agent/        # 智能体统一抽象与 JSON-RPC stdio 传输层
│   ├── agent-agy/    # Antigravity CLI (ACP) 适配器与配额探测
│   ├── agent-codex/  # OpenAI Codex CLI (App Server) 适配器与配额探测
│   ├── agent-acp/    # ACP (Agent Client Protocol) 共享客户端与协议解析
│   ├── agent-claude/ # Claude Code CLI (双向 stream-json) 适配器与会话探测
│   ├── agent-kimi/   # Kimi Code CLI (ACP) 适配器与配置探测
│   ├── code/         # 基于 OpenIDEA 内核的索引、LSP、Git、构建与 HTTP 路由扫描
│   ├── db/           # SQL (MySQL/PG/TiDB/ClickHouse/SQLite) 与 Redis 驱动及凭据存储
│   ├── terminal/     # 基于 alacritty_terminal + portable-pty 的终端与分屏状态机
│   └── platform/     # SQLite 存储、系统密钥链/DPAPI、WSL 路径映射、SSH/SFTP
├── packaging/        # Linux (.desktop)、macOS (Info.plist)、Windows (Inno Setup) 打包配置
├── docs/             # UI 设计系统规范与规划文档
└── .github/          # 三端 CI 测试与多平台 Release 自动发布流水线
```

---

## 安全与隐私

- 所有 Agent CLI、终端、SSH、数据库连接与本地 Wiki 均在**本机直接运行**，不经过任何第三方中转服务器。
- 凭据统一托管至操作系统原生密钥链或 WSL2 DPAPI；数据库与知识库详情见 [SECURITY.md](SECURITY.md)。

---

## 开源协议与致谢

本项目基于 [MIT License](LICENSE) 开源。

本项目使用了 [OpenIDEA](https://github.com/l0ng-ai/openidea)、[GPUI](https://www.gpui.rs/)、`gpui-component`、`alacritty_terminal`、`tree-sitter` 与 [Nerd Fonts](https://www.nerdfonts.com/) 等优秀开源项目；完整的第三方版权与 Apache-2.0 声明及商标免责声明详见 [NOTICE](NOTICE)。

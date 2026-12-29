<div align="center">

<img src="crates/app/assets/icons/aio.png" alt="All-in-One Logo" width="88" height="88" />

# All-in-One (`aio`)

**Native Rust + GPUI All-in-One AI Engineering Workbench**

Unifying **multi-agent collaboration, code intelligence & Git/build tooling, GPU-accelerated terminals & SSH/SFTP, SQL/Redis databases, and a local encrypted vault + Wiki** in a single native desktop app.

[![CI](https://github.com/loucongV/all-in-one/actions/workflows/ci.yml/badge.svg)](https://github.com/loucongV/all-in-one/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/loucongV/all-in-one?style=flat-square)](https://github.com/loucongV/all-in-one/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-34D399?style=flat-square)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%20GPUI%200.3-F97316?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20Windows%20%7C%20macOS-38BDF8?style=flat-square)](#installation)

[简体中文](README.md) · English · [Changelog](CHANGELOG.md) · [UI Design System](docs/UI-SYSTEM.md) · [Contributing](CONTRIBUTING.md)

</div>

---

## Key Features

### 1. Multi-Agent Collaboration Workbench
- **Native Multi-Protocol Integration**: Supports **Antigravity (`agy` ACP)**, **OpenAI Codex (`codex` App Server)**, **Claude Code (`claude` bidirectional stream-json)** and **Kimi Code (`kimi` ACP)** with live streaming, tool execution timelines, interactive permission approvals, and real-time context & quota telemetry.
- **In-Place Agent Switching & Context Handoff**: Switch agents inside an active conversation (instant switch or AI-generated handoff summary) with optional **Git Worktree** creation and reuse.
- **Side-by-Side Bot Dock & WeChat Remote Control**: Toggle the global Bot dock anywhere (`Ctrl+Shift+B` / `⌘⇧B`); pair via QR code for mobile messaging and unambiguous code-targeted permission approvals.
- **Built-in Local MCP Server**: Exposes workspace capabilities to connected agents locally.

### 2. Code Intelligence Workbench
- **OpenIDEA Core + Tree-sitter + LSP**: Non-invasive background workspace indexing (cached outside your repository), Tree-sitter syntax highlighting, LSP hover/definition/references, **Search Everywhere (`Shift×2`)**, and **HTTP Endpoint routing (`Ctrl+\`)**.
- **Split Panes & Unified Markdown**: Independent primary/split tab groups, unified Markdown editor/preview, and selection popovers to quote code or docs directly into any AI session.
- **Visual Git & Multi-Language Build Runner**: Side-by-side/unified Diff, stage/commit/pull/push, branch switcher, virtualized commit log, and build runner for Maven, Gradle, Cargo, Go, Node, and Python.

### 3. Native Terminal, Host Telemetry & SSH / SFTP
- **GPU-Accelerated Terminal**: Built on `alacritty_terminal` + `portable-pty` with multi-tab layouts, arbitrary nested splits, and transparent **Local & Windows/WSL** execution.
- **SSH Host Library, Live Telemetry & SFTP**: Organize SSH hosts with tags, inspect real-time remote Linux CPU / memory / disk / network / NVIDIA GPU / Huawei Ascend NPU metrics inline, browse/transfer files over dockable SFTP, and click the top-bar brand icon anytime for a compact local machine load popover.

### 4. SQL & Redis Database Workbench
- **Multi-Engine Support**: **MySQL, PostgreSQL, TiDB, ClickHouse, SQLite**, and **Redis** (Standalone & Cluster, with TLS), with dedicated engine icons and cascading context menus.
- **Engineering Ergonomics**: Virtualized result grids, multi-row selection with `Ctrl+C` data extractors (`TSV` / `CSV` / `SQL Inserts` / `SQL Updates` / `WHERE`) and async file export, schema & DDL viewer, SQL execution history, and mandatory write confirmation for connections tagged `prod` / `生产`.

### 5. Encrypted Vault & Local LLM Wiki
- **OS-Backed Secret Isolation**: Passwords and tokens are persisted exclusively in the OS keyring (macOS Keychain, Windows Credential Manager, Linux Secret Service) or Windows DPAPI on WSL2—never plaintext SQLite.
- **Quick Launcher & Local Wiki**: Press `Ctrl+Shift+K` (`⌘⇧K`) to search secrets, parameterized command templates, and Markdown Wiki docs with SQLite FTS5 search, backlinks, and plaintext secret linting.

### 6. Dual-Theme Design System
- Crafted **Vibrancy Obsidian (Dark)** and **Neutral Alabaster (Eye-Comfort Light)** floating-island themes with a 7-tier semantic typography scale, live UI zoom (`Ctrl+=` / `Ctrl+-` / `Ctrl+0`), and a searchable keyboard shortcuts catalog (`Ctrl+/`). See [docs/UI-SYSTEM.md](docs/UI-SYSTEM.md).

---

## Installation

Download pre-built packages from [GitHub Releases](https://github.com/loucongV/all-in-one/releases) (verified with `SHA256SUMS.txt`):

| Platform | Arch | Package | Notes |
| :--- | :--- | :--- | :--- |
| **Windows** | `x86_64` | `All-in-One-1.0.1-windows-x86_64-setup.exe` | Per-user Inno Setup installer (no admin required, in-place upgrades) |
| **Windows** | `x86_64` | `All-in-One-1.0.1-windows-x86_64-portable.zip` | Portable zip containing `aio.exe` |
| **macOS** | Apple Silicon (`arm64`) | `All-in-One-1.0.1-macos-arm64.dmg` | Drag `All-in-One.app` to `Applications` |
| **macOS** | Intel (`x86_64`) | `All-in-One-1.0.1-macos-x86_64.dmg` | Drag `All-in-One.app` to `Applications` |
| **Linux** | `x86_64` | `all-in-one_1.0.1_amd64.deb` | Debian / Ubuntu: `sudo apt install ./all-in-one_1.0.1_amd64.deb` |
| **Linux** | `x86_64` | `All-in-One-1.0.1-linux-x86_64.tar.gz` | Portable archive with `aio`, `.desktop` entry, and icon |

> **macOS Gatekeeper Note**: Community builds are ad-hoc signed and not yet Apple-notarized. On first launch, clear the quarantine attribute if macOS warns about an unidentified developer:
> ```bash
> xattr -dr com.apple.quarantine /Applications/All-in-One.app
> ```

---

## Building from Source

### Prerequisites
- **Rust**: Stable toolchain (Edition 2024, Rust 1.87+ recommended)
- **Linux (Ubuntu / Debian)**:
  ```bash
  sudo apt-get update && sudo apt-get install -y \
    pkg-config cmake build-essential \
    libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libfontconfig1-dev libfreetype6-dev libasound2-dev libvulkan-dev
  ```
- **macOS**: Xcode Command Line Tools (`xcode-select --install`)
- **Windows**: Visual Studio 2022 Build Tools (Desktop development with C++ / MSVC x64)

### Build & Test
```bash
git clone https://github.com/loucongV/all-in-one.git
cd all-in-one

# Run in debug mode
cargo run -p aio-app

# Build release binary
cargo build --release --locked -p aio-app

# Run workspace lint & tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## Workspace Architecture

```text
all-in-one/
├── crates/
│   ├── app/          # Native GPUI desktop UI, dual-theme system & workbench views
│   ├── workbench/    # Session orchestration, persistence, handoff, MCP server, remote & Wiki/Vault
│   ├── agent/        # Agent trait abstractions & JSON-RPC stdio transport
│   ├── agent-agy/    # Antigravity CLI (ACP) adapter & quota discovery
│   ├── agent-codex/  # OpenAI Codex CLI (App Server) adapter & quota discovery
│   ├── agent-acp/    # Shared ACP (Agent Client Protocol) client & protocol parsing
│   ├── agent-claude/ # Claude Code CLI (bidirectional stream-json) adapter & session discovery
│   ├── agent-kimi/   # Kimi Code CLI (ACP) adapter & config discovery
│   ├── code/         # OpenIDEA-backed indexing, LSP, Git, Build runner & HTTP endpoint scanner
│   ├── db/           # SQL (MySQL/PG/TiDB/ClickHouse/SQLite) & Redis drivers + secret store
│   ├── terminal/     # alacritty_terminal + portable-pty terminal & split-pane engine
│   └── platform/     # SQLite store, OS keyring/DPAPI, WSL path mapping & SSH/SFTP
├── packaging/        # Linux (.desktop), macOS (Info.plist), Windows (Inno Setup) assets
├── docs/             # UI design system specification & roadmap
└── .github/          # Cross-platform CI & multi-OS GitHub Release workflows
```

---

## Security & Privacy

All agent CLIs, terminals, SSH sessions, database connections, and Wiki indexes run locally on your machine. See [SECURITY.md](SECURITY.md) for credential isolation details and vulnerability reporting.

---

## License & Acknowledgments

Licensed under the [MIT License](LICENSE).

Built with [OpenIDEA](https://github.com/l0ng-ai/openidea), [GPUI](https://www.gpui.rs/), `gpui-component`, `alacritty_terminal`, `tree-sitter`, and [Nerd Fonts](https://www.nerdfonts.com/). See [NOTICE](NOTICE) for full third-party attributions and trademark notices.

# Changelog

All notable changes to **All-in-One (`aio`)** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-24

First stable desktop release — a complete native Rust + GPUI architectural rewrite uniting AI agents, code intelligence, terminals, SSH/SFTP, databases, and a local encrypted vault in one workbench.

### Added
- **Multi-Agent Workbench**:
  - Native integration with **Antigravity (`agy` ACP)** and **OpenAI Codex (`codex` App Server)** with live streaming, tool execution timelines, permission approvals, and real-time context & quota telemetry.
  - **In-place agent switching & cross-agent context handoff** (fast switch / automatic summary handoff) with optional **Git Worktree** creation and reuse.
  - **Side-by-side Bot Dock & WeChat Remote Control**: QR-code pairing, mobile remote messaging, and targeted permission approval with unambiguous disambiguation codes.
  - **Built-in Local MCP Server** for exposing workspace tools to connected agents.
- **Code Intelligence Workbench**:
  - Powered by OpenIDEA core crates (`ide-index`, `ide-lsp`, `ide-syntax`, `ide-search`, `ide-vfs`) with Tree-sitter syntax highlighting, LSP hover/definition/references, **Search Everywhere (`Shift×2`)**, and **HTTP Endpoint route indexing**.
  - Primary + split editor panes, unified Markdown source/preview view with selection-to-session quoting, visual **Git Diff / Stage / Commit / Branch / Log**, and **Build Runner** (Maven, Gradle, Cargo, Go, Node, Python).
- **Native Terminal & SSH / SFTP**:
  - GPU-accelerated terminal powered by `alacritty_terminal` + `portable-pty`, supporting tabs, arbitrary nested splits, Local & WSL environments, host library, dockable **SFTP browser**, and selection-to-AI troubleshooting.
- **SQL & Redis Database Workbench**:
  - Support for **MySQL, PostgreSQL, TiDB, ClickHouse, SQLite**, and **Redis** (Standalone & Cluster) with SSH jump-host tunneling, virtualized result grids, DDL/schema inspection, query history, and production write-operation confirmation guards.
- **Encrypted Vault & Local LLM Wiki**:
  - OS Keychain (macOS/Linux/Windows) and WSL DPAPI secret isolation, parameterized command templates, `Ctrl+Shift+K` quick launcher, masked AI references, and a local Markdown Wiki with SQLite FTS5 full-text search and backlinks.
- **Dual-Theme Design System & Cross-Platform Packaging**:
  - **Graphite Dark** and **Pure Light** themes with floating rounded islands, adaptive display scaling, keyboard shortcut catalog (`Ctrl+/`), and native macOS / Linux / Windows builds.

## [0.1.0] - 2026-11-25

- Initial open-source Go TUI prototype (`aio` daemon + Bubble Tea terminal UI + LAN web bridge).

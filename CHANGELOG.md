# Changelog

All notable changes to **All-in-One (`aio`)** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.1] - 2026-12-26

全面升级双主题视觉与排版体系，新增主机实时监控仪表盘与本机负载弹层，重构 SQL/Redis 数据工作台交互，并完成多轮性能、并发与跨平台稳定性加固。

### Added
- **双主题视觉重构与护眼浅色主题**：
  - 推出 **Vibrancy Obsidian（深色）** 与 **Neutral Alabaster（护眼浅色）** 双岛屿悬浮界面，采用四阶明度层级、微弱顶部高光棱线与低眩光石膏白配色，大幅降低长时间阅读与编码视觉疲劳。
  - 建立 7 档成对语义排版体系（`Micro` / `Caption` / `Nav` / `Ui` / `Body` / `Subtitle` / `Title`，中文最低 `12px` 下限）与固定 `16px` 逻辑基线，提供设置页字号预设与精细步进调节。
- **实时资源监控（主机库 & 本机负载）**：
  - **SSH 主机实时监控面板**：主机库新增内联监控视图，支持单条轻量脚本采集远端 Linux 主机 CPU、内存、磁盘、网络吞吐、Top 进程，以及 **NVIDIA GPU** 与 **华为昇腾 Ascend NPU（910B/310P）** 显存/算力/温度指标，配备环形仪表与面积折线图。
  - **本机负载快速弹层**：点击顶栏品牌图标即可在左上角唤出紧凑本机负载弹层（基于 `sysinfo` 跨三端原生采集 CPU、内存、网络与磁盘实时状态，支持自动轮询与点击外部关闭）。
- **SQL & Redis 工作台交互升级**：
  - 数据源树新增各引擎专属矢量图标（MySQL / TiDB / PostgreSQL / ClickHouse / SQLite / Redis）与三级联右键菜单，统一为二级弹窗表单。
  - 查询结果表支持类似 DataGrip / IDEA 的多行框选与 `Ctrl+C` 复制，新增数据提取格式切换器（`TSV` / `CSV` / `SQL Inserts` / `SQL Updates` / `WHERE Clause`）与按选定格式异步导出文件，回车即可直接查询。
- **用量与配额可视化升级**：
  - 重构用量与配额弹窗，按当前启用智能体展示 5 小时 / 每周配额环形图、今日与近 7 天柱状图，以及 51 周 Token 活跃热力图。

### Changed
- **全工作域交互一致性统一**：
  - 统一工作区 / 终端 / 知识库 / Bot 右侧 AI 助手分栏默认宽度、拖拽分隔槽与顶栏控制风格；统一左侧边栏收起入口至顶栏，移除冗余刷新按钮与冗余静态文案。
  - 统一所有模态弹窗、设置项分组卡片、开关、筛选框、标签与底部提示条样式，提示条移至顶部并支持瞬时淡出。
  - 对话时间线将智能体标识置顶于执行过程上方，中断轮次时准确区分已连接手动中断与断线重连提示；支持附件图片预览。

### Fixed & Performance
- **并发与生命周期加固**：
  - 构建输出改用有界环形缓冲与 `Notify` 唤醒，防止海量构建日志阻塞 UI 线程，取消构建时同步终止管道读任务；SSH 指标采集改为 `tokio::join!` 结构化并发，超时无游离任务泄漏。
  - 修复终端 PTY 尺寸合并器在亚字符重绘时绕过 80ms 防抖的问题，并联动外层分栏/侧栏拖拽状态实现释放即刷出。
  - 修复 SQL 表数据远端排序重载后排序箭头丢失、多请求乱序回包与配置持久化竞态；消除 `WorkbenchService::spawn_save_ui_prefs` 并发写 SQLite 乱序覆盖。
  - 修复 Git Diff「打开源文件」行号偏移 1 行问题，下沉 Git 回滚/撤销块与 Vault 知识库写盘及文件重载至后台线程，消除 UI 线程磁盘阻塞。
  - 修复 Agent 时间线内联图片异步探测完成后缺失 `remeasure_items` 与 `RefCell` 跨更新借用风险；优化流式渲染与虚拟列表增量同步，显著降低高频刷屏 CPU 占用。
  - 修复 macOS 用户使用非 POSIX 登录 Shell（如 `fish` / `nu`）时工具链探测与构建脚本执行失败的问题。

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

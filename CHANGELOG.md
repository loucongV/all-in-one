# Changelog

All notable changes to **All-in-One (`aio`)** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Claude Code 与 Kimi Code 原生接入**：
  - 新增 Claude Code（`claude`）适配器：每个会话一个 `claude -p` 进程，走双向 `stream-json`（含 token 级增量、`stdio` 权限审批、运行时 `set_model` / `set_permission_mode`），支持 `/compact`、原生日志会话列表与删除、`~/.claude.json` 与项目 `.mcp.json` 的 MCP 探测；新会话在首轮后由 `system/init` 回填原生会话 ID 以便后续恢复。
  - 新增 Kimi Code（`kimi`）适配器：基于 ACP（`kimi acp`），支持模型 / 思考强度 / 模式（含 `yolo` 全权限）运行时切换、`/compact`、会话 fork 与删除，探测 `mcp.json` 三层配置与登录状态。
  - 将 Agy 适配器中的 ACP 客户端与协议解析抽离为共享 crate `agent-acp`，Agy 与 Kimi 共用。
- **MCP 与 Skills 管理扩展至 Claude Code / Kimi Code**：Claude 写入 `~/.claude.json` / 项目 `.mcp.json`（显式 `type`，保留其余状态与文件权限），Kimi 写入 `~/.kimi-code/mcp.json` / 项目 `.kimi-code/mcp.json`（`enabled` 开关）；Skills 目录分别为 `~/.claude/skills`、`~/.kimi-code/skills`。共享的 `.mcp.json` 在多 Agent 同时生效时不再被 Agy 的遗留清理误删。
- 设置、引导页与 Bot MCP 工具（`aio_create_session` / `aio_switch_agent`）均可选择 Claude Code 与 Kimi；一键安装与登录命令按官方脚本补齐（`claude.ai/install.sh`、`code.kimi.ai/kimi-code/install.sh`，`claude auth login`、`kimi login`）。

## [1.0.3] - 2026-12-29

### Added
- **项目级 MCP 自动注入**：打开会话时自动加载项目目录下的 MCP 配置（兼容 Agy、Codex 与 Git Worktree）；外部克隆仓库首次加载时会弹窗确认信任。
- **HTTP MCP OAuth 登录与检测**：设置页支持一键打开浏览器完成 HTTP MCP 的 OAuth 授权，登录一次后 Agy 与 Codex 共用，支持自动刷新令牌、取消授权与实时连通性检测。
- **凭据托管执行**：在对话中 `@主机`、`@数据库`、`@密钥库` 时不再将明文密码传给模型，改为本机直接执行 SSH 命令、数据库查询或通过环境变量运行脚本。
- **项目自由排序**：侧边栏项目支持拖拽排序，也支持在菜单中上移、下移或移至顶部。

### Changed
- 移除项目置顶标记，所有项目按自定义顺序统一排列。

### Fixed
- 修复 Windows 到 WSL 环境下 `NO_PROXY` 环境变量大小写冲突导致内网域名仍走代理的问题，兼容 `*.domain` 通配符与 SOCKS5 代理。
- 修复删除会话弹窗中选项说明文字超出边界的问题。
- 修复部分场景下连接失败或配置切换时的进程残留与稳定性问题。

## [1.0.2] - 2026-12-28

新增内置需求池（To-Do）与会话转沉淀工作流、设置页原生 MCP 与 Skills 双端管理、全局/单智能体网络代理配置、全场景原生 Mermaid 图表渲染，以及队列实时插话、微信图片回复、原生会话同步清理与多轮架构/并发/安全加固。

### Added
- **需求池（To-Do）与对话沉淀工作流**：
  - 全域顶栏随时唤出轻量需求池抽屉，普通会话默认挂载 `aio_todo_*` MCP 工具，支持 Agent 经对话自动入池，也支持通过居中弹窗手动新建、编辑、分屏预览、筛选优先级/状态与多选批量派发至现存或新建会话。
  - 聊天时间线支持单轮或多选多轮问答一键由当前 Agent 重写综合「转需求」与「转知识库（支持后台自动聚类）」，输入框支持 `@` 引用需求卡片并点击弹窗预览全类型上下文标签。
- **MCP 与 Skills 可视化管理（Agy & Codex 双端同步）**：
  - 设置页新增独立「MCP 与 Skills」模块，支持按本机 / WSL 与全局 / 项目作用域切换，直接无损读写 Agy（`mcp_config.json`）与 Codex（`config.toml`）原生配置及 `SKILL.md` 目录。
  - 新增统一固定高度的居中弹窗：MCP 支持可视化表单（`stdio` / `Streamable HTTP`）与 `mcpServers` JSON 片段快速导入无缝切换、启停与删除；Skill 支持在线编辑、实时 Markdown 预览、附属脚本迁移与双端同步。
- **全局与单 Agent 网络代理配置**：
  - 支持在设置页配置全局网络代理（跟随系统 / 自定义代理 / 强制直连）、WSL 独立代理地址、免代理列表（自动保护 `localhost` / `127.0.0.1` / `::1` 本地 MCP 通信）以及单 Agent 覆盖策略，并内嵌一键自动读取系统代理（支持本机与 WSL）。
  - 代理配置统一注入对话连接、CLI 探测、配额刷新、一键安装（含 Windows PowerShell 5.1 `.NET WebProxy` 凭据适配与 POSIX 登录 Shell 防覆盖）与登录全链路。
- **全场景原生 Mermaid 图表渲染**：
  - 引入纯 Rust 原生 Mermaid 渲染管线并接入聊天时间线、知识库、Vault、代码预览、检视面板、Markdown 编辑器与需求弹窗全部 7 处 Markdown 视图，支持深浅双主题联动、缩放/适应、图表与源码切换及一键复制。
- **队列实时插话与交互升级**：
  - 接入 Codex `turn/steer` 实时插话能力，实现运行中分裂发送按钮与默认发送方式持久化（`Enter` / `Alt+M`），待发送队列支持拖拽重排序与单条提前插话；当智能体回复包含交互式多选提问时自动暂停排队消息发送并展示状态提示。
- **项目与工作台增强**：
  - 支持项目置顶并持久化排序；项目目录选择器支持新建、重命名、删除目录与文件，Windows 本机选择器新增盘符快捷切换条与裸盘符归一化（`D:` → `D:\`）。
  - 删除会话弹窗支持默认勾选同步清理底层 Agy / Codex 原生会话（自动排除多会话共享线程），释放磁盘空间。
  - Bot 跨项目调度默认优先复用现存会话并继承 Bot 当前权限模式，平滑升级默认 `AGENTS.md`；微信 Bot 回复支持加密上传并发送图片。
  - 知识库阅读与编辑新增专属标题区、Markdown 链接与 `[[双链]]` 跳转预览；用量弹窗近 7 天柱状图与 51 周热力图支持逐日 Hover 展示明细。

### Changed
- **界面一致性与聚焦体验优化**：
  - 统一工作区右侧最多两分栏互斥规则，收敛设置页冗长说明为悬停提示图标（`ⓘ`），统一弹窗底栏按钮风格与固定高度消除切换抖动。
  - 抽取公共 `DirBrowserView` 组件统一「添加项目」与「打开工作区」弹窗交互，精简需求卡片与回复底部操作栏间距。

### Fixed & Performance
- **多轮架构、并发与安全审视加固**：
  - 修复 Mermaid 在 GPUI 内部的 4x 双重光栅化与缓存淘汰未释放 GPU 纹理的显存泄漏问题，增加 `catch_unwind` 隔离防止畸形图表导致界面崩溃。
  - 修复 Skill 跨智能体迁移/重命名同步可能误删附属文件的问题，MCP 启停与编辑改为原地无损更新（保留 `bearer_token_env_var` 等原生高级字段）并采用原子文件写入与并发序列化锁。
  - 收紧交互选项识别规则，避免普通编号报告、Markdown 引用链接 `[1]: ...` 及参考文献被误判为选项并阻塞队列；修复 Agy 在默认插话模式下回车导致排队逆序的问题。
  - 修复 Windows 窗口最大化后无法点击/双击还原、标题栏三键需双击才生效、知识库文档顶栏重复 hover 触发 GPUI 闪退等问题。
  - 修复会话删除未等待子进程退出导致的文件锁竞争与失效目录清理失败；代理 Toast 与安装命令全面脱敏避免凭据暴露，并修复代理变更后的旧探测结果竞态覆写。
  - 新增按日增量 Token 账本（`token_usage_daily`，SQLite v8 迁移并无损回填存量数据），修复复用跨天长会话时所有历史 Token 随 `updated_at` 整体归入当天、以及删除会话或中途切换 Agent 导致历史统计失真的问题。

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
  - 对话时间线将智能体标识置顶于执行过程上方，同轮次内的思考、过渡文案与工具步骤统一收拢至「图标下方、最终回复上方」，中断轮次时准确区分已连接手动中断与断线重连提示；支持附件图片预览。

### Fixed & Performance
- **并发、跨平台与生命周期加固**：
  - 修复 macOS 打包因未启用 `gpui_platform` 的 `font-kit` 特性导致所有界面文字无法渲染的问题，并在 macOS 下保留原生 `.SystemUIFont` 与 `SF Mono` / `Menlo` 等宽字体适配。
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

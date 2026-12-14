# All-in-One (`aio`) Roadmap

本文档记录 `aio` 的公开演进规划与各阶段目标。欢迎在 [GitHub Issues](https://github.com/loucongV/all-in-one/issues) 提出建议或认领任务。

---

## v0.1.0（已发布 Pre-release）

- [x] 多 Agent 统一编排（Claude Code / Codex CLI / Antigravity / Cursor CLI / Kimi Code / OpenCode）与后台常驻 Daemon
- [x] 单仓 & 多仓组合 Git Worktree 隔离、横向 Diff 与 GitHub 风格一键采纳（Squash / Merge / Rebase）
- [x] 原生 Hooks + OSC 标题 + 屏幕状态兜底的多源精准状态监控
- [x] 统一控制中心（`,`）：CLI 三层探测与一键安装、Magpie 集成、按 Agent 分流代理、多池实时额度监控
- [x] 局域网手机扫码同步（HTTP/HTTPS 自签 TLS、语音输入、设备 Session 踢出管理、Android/iPhone 全屏）
- [x] `tmux` / MobaXterm / SSH 256 色自适应、VT 宽字符换行与 `CSI u` 兼容修复
- [x] 版本号元数据注入、`aio stop-daemon` 活跃会话保护与 GitHub Actions 自动发包

---

## v0.2.0（当前规划目标 — 旗舰工作台升级）

将以下 8 项核心能力按 4 个内部实施阶段逐步交付并合并至 `main`，全部完成后发布 `v0.2.0`：

### Phase 1：UI 视觉重塑、交互逻辑简化 & 生态配置统一（已完成）
- [x] **1. UI 视觉重塑、交互简化与各 SSH 终端深度适配**
  - **视觉与多主题**：全站统一现代圆角嵌标题边框（`╭─ 标题 ─╮`）、柔光选中态、弹窗背景暗化（Dim Backdrop）、运行态动态 Spinner；内置 `midnight`（精修深色）/ `catppuccin` / `tokyo-night` / `daylight`（浅色终端）/ `high-contrast`（SSH-16 色）5 套主题并支持实时切换持久化
  - **交互逻辑简化**：
    - 新建任务表单极简化（记住上次偏好 Sticky Defaults + 高级项折叠，回车秒开）与 `aio .` 一键打开当前目录
    - 上下文动态可点击键帽底栏（随选中项目/任务/Agent 变化，支持鼠标直接点击）
    - `Tab` 一键切焦点（左侧树 ↔ 右侧终端）、侧边栏 `/` 模糊筛选、可打字搜索的命令面板（`Ctrl+K` / `?`）、弹窗鼠标点选与危险单键防误触
  - **SSH 终端兼容与自检**：东亚模糊宽字符安全模式（`safe_ascii`），彻底适配 MobaXterm / Xshell / FinalShell / PuTTY / WindTerm / iTerm2 / WezTerm / `tmux`；新增 `aio doctor` 一键终端诊断命令
- [x] **2. Magpie 可视化配置向导**
  - 直接集成 Magpie CLI，提供 11 个国内/全球常用供应商模板（DeepSeek / OpenRouter / 硅基流动 / 火山方舟 / Kimi / 智谱 / 通义千问 / Anthropic / OpenAI / Gemini / 自定义中转站）与一键连通性测试
  - 支持可视化绑定各 Agent 默认路由模型，新建任务/追加 Agent 升级为**下拉模型选择器 + 常用 Preset 持久化**
  - 支持一键开关 Magpie 敏感凭据与个人信息自动脱敏（`redact` / `redactPersonal`）
- [x] **3. Skill & MCP 统一管理**
  - **Skill 统一库**：集中管理 `SKILL.md`（本地目录导入 / GitHub 仓库一键克隆导入 / 内置预览 / 启停开关），安全软链同步到 Claude / Codex / Agy / Cursor / OpenCode
  - **MCP 统一注册表**：内置常用模板与自定义 Stdio/HTTP/SSE 配置，自动按各 Agent 方言（JSON / Codex TOML 托管区块）无损同步并支持健康探测
  - 实时估算已启用 Skills + MCP 占用的基础 Context Token 开销

### Phase 2：类 iTerm2 多窗格自由分屏（已完成）
- [x] **4. 内置类 iTerm2 递归分屏工作区**
  - 右侧工作区支持二叉树递归水平（`|` 左右）/ 垂直（`-` 上下）切分，不依赖宿主终端
  - 支持 **Agent + Shell 同屏**、**多 Shell 同屏**（Daemon 支持同目录多实例持久化 Shell）、**双 Agent 同屏赛跑（`V`）**
  - 鼠标点击直切焦点与独立滚轮回看、`Alt+方向键` 窗格间跳转、激活窗格亮色边框、`[/]` 调整比例、`Shift+Z` 单窗格临时最大化/还原、`Shift+X` 关闭窗格

### Phase 3：类 IDEA 代码变更审阅 & 公共资料库（已完成）
- [x] **5. 类 IDEA 代码变更查看（Review 闭环）**
  - TUI 升级为左侧可折叠变更文件树（`M`/`A`/`D`/`R` + `+N/-M`，支持鼠标点击）+ 右侧 **Side-by-Side 左右双栏对比**（`s` 切换 Unified），支持双栏行号、行内词级差异高亮与 Hunk 跳转（`[/]`）
  - 支持按 `c` 填写**评审意见直发对应 Agent 终端修改**，以及按 `Shift+R`（3 秒二次确认防误触）单文件快速回滚（Revert）
  - 新增按 `o` 一键启动本地浏览器富 Diff 视图（类 IDEA / GitHub 宽屏双栏 Diff，支持搜索、切换双栏/单栏与行内评审意见回发 Agent）
- [x] **6. 公共资料库管理**
  - 全局维护公共资料库列表（本地目录 + 远程 Git 仓库浅克隆与一键拉取同步）
  - 支持项目级一键挂载/卸载，自动创建 `.aio-docs/<id>` 只读软链并写入 `.git/info/exclude`（零 Git 污染，`git status` 保持干净）
  - 支持 TUI 内置文档浏览列表 + Markdown 预览直接翻阅

### Phase 4：多 Agent 深度接力 & 消耗统计（已完成）
- [x] **7. 跨 Agent 接力摘要（Handoff）**
  - 按 `Shift+H` 一键汇总前序 Agent 的 Git 改动统计、分支提交与终端最新结论，内置「无缝继续实现 / 交叉 Code Review / 排障与测试验收」3 套角色模板，支持自动复用共享 Worktree 启动下个 Agent 或直接注入同任务已有会话（也支持 `y` 一键复制摘要）
- [x] **8. 消耗与活跃统计面板**
  - 按 `Shift+S`（或 `,` → `s`）查看总览 KPI、近 7 天会话活跃柱状图、按 Agent 品牌色分布、按项目任务/耗时明细，以及联动 `magpie usage` 的 Token 费用与实时额度池视图

---

## Backlog（v0.3.0+ / 社区共建）

- [ ] **数据库连接中心 & 只读 DB MCP**：统一管理项目数据库连接、内嵌拉起轻量数据库 TUI（如 `lazysql` / `usql`），并支持一键生成只读权限 Database MCP 给 Agent 排障查库
- [ ] **外部通知与 Webhook 推送**：macOS / Linux 桌面系统通知，以及飞书 / 钉钉 / 企业微信 / Telegram / Slack Webhook 推送
- [ ] **自动验收门禁（Verify Gate）**：按 `.aio.toml` 定义的测试/Lint 命令自动验收 Agent 改动，失败时自动将报错喂回给 Agent 修复
- [ ] **跨机器 SSH 远程 Daemon 聚合（按需）**：在本地单一 TUI 中同时连接多台远程开发机的 `aio daemon`
- [ ] **自定义 Agent Adapter 插件**：通过 TOML 配置接入任意新的 CLI Coding Agent

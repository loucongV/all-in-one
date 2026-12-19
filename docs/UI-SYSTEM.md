# All-in-One UI Design System

## Single Source of Truth
- **Design Tokens**: `crates/app/src/theme.rs`（唯一配色、语义状态与数值格式化真源，禁止视图文件散写硬编码颜色）
- **Workspace Shell & Views**: `crates/app/src/views/`（`chrome.rs`, `sidebar.rs`, `agent_stage.rs`, `inspector.rs`）

## Visual Language (Carbon Neutral Industrial Workbench)
- **Surfaces**: 纯中性炭黑灰阶（无重蓝色底噪），按层级递进：`BG_CANVAS (#0E0F12)` < `BG_CHROME (#121316)` < `BG_PANEL (#15161A)` < `BG_CARD (#1C1E23)` < `BG_HOVER (#23262D)`。
- **Borders**: 统一 `1px` 细分割线（`BORDER_SUBTLE #24262C`、`BORDER_STRONG #31353F`）。
- **Semantic Accents**（克制使用，仅承载状态与主操作）：
  - `ACCENT_BLUE (#3B82F6)`：当前选中、活跃开关、主按钮、计数徽标
  - `ACCENT_GREEN (#22C55E)`：已连接 / 运行正常 / Diff 新增
  - `ACCENT_AMBER (#EAB308)`：待审批 / Worktree 环境标签 / 变更修改
  - `ACCENT_RED (#EF4444)`：错误 / 拒绝 / Diff 删除
- **Chrome Rhythm**：
  - 顶栏标题与全局搜索（`Ctrl+K`）：`38px`
  - 左侧图标导航栏（Activity Rail）：`46px`（仅承载业务域与搜索/设置）
  - 项目侧栏与主区分隔线：默认隐藏折叠把手，Hover 分隔线浮现（支持 `Ctrl+B`）
  - 会话子工具条：`34px`（Agent 视图不叠多余标签栏；未来终端 / SSH / SQL 多连接域再按需展示主区标签条）
  - 右侧检视面板：默认收起，通过底部状态栏右侧（`预览` / `Diff` / `遥测`）或点击文件/图片自动展开
  - 底部状态栏：`26px`
- **Modal Size Tiers（`theme::ModalSize`）**：
  - `Sm`（`480px`）：轻量确认、重命名、单字段弹窗
  - `Md`（`640px`）：标准表单与命令面板（如新建会话、`Ctrl+K`）
  - `Lg`（`780px`）：含目录浏览、列表选择或多栏配置的内容型弹窗（如添加项目、导入历史对话、多仓 Worktree、未来 SSH/SQL 配置）
- **Modal Form & Stability Rules**：
  - 全弹窗保持单色克制：选中态采用 `BG_ACTIVE` + `TEXT_MUTED` 细描边 + 勾选图标，仅右下角主提交按钮保留单一品牌强调色。
  - 输入框统一封装为 `34px` 炭黑输入容器（`Input::small().appearance(false)`）。
  - 列表型弹窗（导入历史对话、命令面板、目录浏览）固定主体高度，加载态骨架占位、空态与最终列表态尺寸完全一致、零跳动。

## Agent 接入

- 配置中心位于设置页，入口为侧栏设置、命令面板和标题栏账户胶囊。左侧展示支持的 Agent、协议、版本、状态和启用开关，右侧展示当前 Agent 的接入参数及只读原生资产。实现位于 `crates/app/src/views/settings.rs`。
- 启用和设为默认即时生效。默认 Agent 必须已启用，停用前先切换默认项。CLI 路径及新会话参数通过「保存配置」提交，Local 和每个 WSL 发行版分别保存路径。路径留空自动探测，显式路径失败时保留输入并显示错误。
- 新建和导入的选择器只列已启用项，每次打开选中全局默认值。切换历史来源后清空旧列表。会话归属固定，停用后保留本地记录。仅在启用多个 Agent 时附加列表和顶栏名称标识。
- 原生账户、配额、MCP 和 Skills 按 Agent 与项目环境隔离。设置页只展示摘要，不展示 MCP 环境变量、启动参数或连接 URL。`/usage`、`/mcp` 和遥测面板沿用当前会话的探测结果。

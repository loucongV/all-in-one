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

- 配置中心位于设置页，入口为侧栏设置、命令面板和标题栏账户胶囊。左侧列表宽 222px，首行放品牌图标、名称和启用开关，次行左侧显示连接状态，右侧显示「默认」或「设为默认」。停用项不显示默认操作。设置、新建、导入和遥测面板共用 [Antigravity](https://antigravity.google/) 与 [Codex](https://chatgpt.com/codex) 的图标，资源随应用打包。
- 右侧标题区只显示名称、协议、版本和运行环境。每个 Agent 的「常规设置」和「环境与用量」分开展示，切换页签保留表单草稿。实现位于 `crates/app/src/views/settings.rs`。
- 启用和设为默认即时生效，切换默认项保留当前编辑对象及表单草稿。默认 Agent 必须已启用，停用前先切换默认项。「常规设置」中的 CLI 路径、权限与审批、模型和推理强度通过「保存更改」提交。「撤销更改」还原已保存的值。新会话默认值仅用于新建会话。
- 打开设置时自动探测已启用的 Agent，启用或保存路径变更后只探测对应的 Agent。探测失败或未登录时在提示旁提供「重试」。手动刷新图标位于「环境与用量」的配额卡片内。停用的 Agent 只查找路径，不启动 CLI。
- CLI 路径默认显示自动探测结果。点击路径或「修改…」打开当前环境的可执行文件选择器，从当前文件所在目录或用户目录开始。支持按名称筛选、方向键导航、回车选择和 Esc 取消。长路径中间省略，悬停显示完整值。
- Local 和每个 WSL 发行版分别保存路径。指定路径失效时保留选择并显示错误。「恢复自动探测」清除手动指定的路径，保存后生效。
- 新建和导入的选择器只列已启用项，每次打开选中全局默认值。切换历史来源后清空旧列表。会话归属固定，停用后保留本地记录。仅在启用多个 Agent 时附加列表和顶栏名称标识。
- 「环境与用量」集中展示只读的原生配置目录、账户、配额、MCP、Skills 与斜杠命令，按 Agent 与项目环境隔离。设置页只展示摘要，不展示 MCP 环境变量、启动参数或连接 URL。`/usage`、`/mcp` 和遥测面板沿用当前会话的探测结果。

## 会话指令

在输入框输入 `/` 查看当前 Agent 支持的操作和 Skills。方向键移动选择，Tab 只补全文字，回车或点击执行选中项。所有 Agent 均可用 `/usage`、`/mcp`、`/diff` 和 `/new`。Codex 另支持以下操作。

- `/side` 基于当前上下文创建独立会话，点击「返回原会话」或输入 `/back` 返回。`/fork` 创建普通会话分支。两者都沿用原会话的模型、审批模式和推理强度。
- `/compact` 压缩上下文并保留界面历史。`/archive` 归档当前会话，有原生记录时同步 Codex。可在归档列表中恢复。
- `/share` 在 `~/aio-exports` 生成仅含用户和助手正文的文本快照，复制本机 `file://` 链接。快照不上传，正文中已有的敏感文字会原样保留。
- `/init` 将起草 AGENTS.md 的请求填入输入框，编辑后自行发送。`/feedback` 经确认后提交反馈文字及会话 ID，不附加日志。
- `/model`、`/reasoning` 和 `/permissions` 分别打开当前会话的模型、推理强度和执行权限选项。`/fast` 可选择标准或快速模式，也可直接输入 `/fast on` 或 `/fast off`。快速模式仅限支持的模型，会增加用量。
- Codex 的「禁止提权申请」保留沙箱。「完全访问权限」同时关闭沙箱和逐项审批，切换当前会话时需确认。退出完全访问时恢复原有受限沙箱。若会话起初已完全开放，则恢复为禁止联网的工作区写入沙箱。设置中的默认权限只影响新会话。

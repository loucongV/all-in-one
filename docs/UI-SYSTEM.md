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
  - 统一工作区标签条：`34px`
  - 左侧图标导航栏（Activity Rail）：`46px`
  - 会话子工具条：`34px`
  - 底部状态栏：`26px`
- **Modal Size Tiers（`theme::ModalSize`）**：
  - `Sm`（`480px`）：轻量确认、重命名、单字段弹窗
  - `Md`（`640px`）：标准表单与命令面板（如新建会话、`Ctrl+K`）
  - `Lg`（`780px`）：含目录浏览、列表选择或多栏配置的内容型弹窗（如添加工作空间、导入历史对话、未来 SSH/SQL 配置）

# AIO 前端 UI 设计基准与组件索引

本文档是 `desktop/src/` 的**唯一界面设计基准**，防止跨会话开发中新老样式割裂或回退。

## 1. 单一真源：公共 UI 原语（新增/改版优先复用）

统一从 `desktop/src/components/ui` 导入，禁止在业务页面里手写重复弹窗壳、原生 `<select>` 或自定义按钮色值：

| 原语 | 导出路径 | 用途与规范 |
| --- | --- | --- |
| `Modal` | `components/ui` | 统一磨砂弹窗（`.aio-modal`）、Esc 关闭、标题栏与底部操作栏 |
| `Button` | `components/ui` | `variant`: `primary` / `secondary` / `ghost` / `danger`；`size`: `xs` / `sm` / `md`；支持 `loading` |
| `TextInput` / `TextArea` / `FieldLabel` | `components/ui` | 统一高度、9px 圆角、`.aio-input` 焦点态与主题变量 |
| `SelectField` | `components/ui` | 基于 Headless UI 的可访问下拉选择器（禁止新增原生 `<select>`） |
| `SegmentedControl` | `components/ui` | 单选分段切换（`.aio-segment-btn`），用于工作模式、视图/状态切换 |
| `Badge` | `components/ui` | 状态胶囊（`neutral` / `accent` / `success` / `warning` / `danger`） |
| `EmptyState` | `components/ui` | 虚线边框空态提示容器 |

## 2. 语义 Design Tokens（禁止硬编码色值）

默认主题（Apple Light 定义于 `desktop/src/theme/presets.ts`，兜底变量在 `desktop/src/index.css`）使用以下变量：
- **表面层级**：`--bg-shell`（外框）→ `--bg-canvas`（主画布）→ `--bg-panel`（面板）→ `--bg-elevated`（弹窗/浮层）→ `--bg-surface`（次级卡片）
- **交互状态**：`--bg-hover`、`--bg-active`、`--accent`、`--accent-soft`、`--accent-border`
- **文字层级**：`--text-primary`、`--text-secondary`、`--text-muted`
- **边框与阴影**：`--border-subtle`、`--border-strong`、`--border-active`、`--highlight-top`、`--modal-shadow`、`--composer-shadow`
- **主按钮**：`--btn-primary-bg`、`--btn-primary-bg-hover`、`--btn-primary-fg`
- **布局尺寸与分栏原语**：`--panel-header-height`（`40px`，主画布所有并排面板顶栏统一高度，确保横向底边线严格对齐）；分栏拖拽与边栏伸缩统一复用 `.aio-resize-gutter`（`.aio-resize-gutter-col` / `.aio-resize-gutter-row`）与 `.aio-edge-toggle`

## 3. 样板组件（Canonical）vs 待迁移旧组件（Legacy）

- **最新基准样板（新功能请参考这些文件）**：
  - `desktop/src/components/ui/*`（基础原语定义）
  - `desktop/src/components/ProjectTeamModal.tsx`（弹窗 + 表单 + 分段切换 + 规范展示样板）
  - `desktop/src/components/ProjectBoardView.tsx`（多视图面板 + 记忆/分工卡片样板）
  - `desktop/src/modes/agent/RoomComposer.tsx`（输入框与发送区样板）
- **历史旧样式组件（Legacy — 禁止照抄其内联样式或裸 `<select>`）**：
  - `desktop/src/components/AgentModals.tsx`
  - `desktop/src/components/ControlCenterModal.tsx`
  - `desktop/src/components/AdoptModal.tsx`
  - `desktop/src/components/HandoffModal.tsx`
  - `desktop/src/components/TeamSettings.tsx`

## 4. 视觉优化闭环约定（防回退铁律）

1. **先下沉再局部**：对按钮、弹窗、输入框、标签、间距、主题色做优化时，直接改 `components/ui/` 或 `desktop/src/index.css` Token，不要只在单个业务组件里覆盖 className。
2. **迁移即更新清单**：把旧页面迁移到 `components/ui/` 后，顺手将其从上方「Legacy」列表移至「Canonical」。
3. **提交前跑检查**：执行 `cd desktop && pnpm check:ui && pnpm build`，确认 `components/ui/` 与 Canonical 组件无裸 `<select>` 和硬编码色值回归。

## 5. 切换会话

侧栏选择会话时恢复该会话的面板布局。只有明确跳转到聊天、代码或终端的操作才指定聚焦面板。终端复用原有进程和分屏，代码与文档保留选中项和阅读位置，返回时重新读取文件。状态仅在当前窗口内保留，同一项目下的会话也需相互独立。

在 `desktop/` 下运行 `node scripts/check-session-restore.mjs`，检查会话隔离和终端延迟启动。

## 6. 未完成的 Agent 回复

当 `turn_complete.status` 为 `incomplete`，对话保留本轮进度和工具记录。持久化消息通过 `incomplete_reason` 显示警告标签和原因，工具调用次数只表示记录数。最新的普通对话回复满足 `can_resume` 且原成员空闲、没有待发消息时，展示「继续执行」。工作项和只读讨论沿用各自流程。

在 `desktop/` 下运行 `node scripts/check-incomplete-turn.mjs`，检查流式状态、历史消息和续接对象。

## 7. 成员上下文

同一对话中的 agy 成员沿用已绑定的原生会话。成员菜单和用量详情仅为 Codex 提供原地压缩入口。上下文读 `context_tokens`，累计用量读 `total_tokens`。agy 的上下文按最近一次模型调用估算，缺少窗口容量时只展示数量，不推算百分比。

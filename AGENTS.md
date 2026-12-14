# All-in-One (AIO) 项目规范

本项目是 Go Daemon + React/Electron Web 工作台构成的多 Agent 协作开发平台。修改代码前先核对本文件与相关专项文档。

## 核心架构与目录
- `cmd/aio/`：CLI 入口（`daemon`、`web`、`reload-daemon`、`doctor`、`version`）。
- `internal/daemon/`：核心服务、HTTP/WS API、房间编排、共享记忆、项目规范注入、协作与热更新。
- `internal/protocol/`：前后端与 Daemon 契约类型（改字段须同步 `desktop/src/types.ts` 与 `desktop/src/services/daemon.ts`）。
- `internal/memory/`：四层共享记忆持久化（`~/.aio/memories.json`）。
- `desktop/src/`：React 19 + TypeScript + Tailwind CSS v4 前端工作台。

## 前端 UI 红线（必读）
- **改动或新增任何前端界面前，必须先读 [`docs/UI-SYSTEM.md`](docs/UI-SYSTEM.md)**。
- 弹窗、按钮、输入框、下拉选择器、状态标签、分段切换、空态一律复用 `desktop/src/components/ui/` 原语，禁止新增裸 `<select>` 或散落硬编码色值。
- 禁止照抄 `docs/UI-SYSTEM.md` 中标记为 Legacy 的旧组件样式；通用视觉优化必须下沉到 `components/ui/` 或 `desktop/src/index.css` 语义 Token，并同步更新 `docs/UI-SYSTEM.md`。

## 验证命令
- Go 后端：`gofmt -l internal/ cmd/`、`go vet ./...`、`go test -race -count=1 ./...`
- 前端：`cd desktop && pnpm check:ui && pnpm build`
- 联合构建与前端热更新：`make build-web`（热更新前端可用 `make web-hot`；无损重启后端用 `./aio reload-daemon`）

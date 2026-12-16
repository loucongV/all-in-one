# All-in-One (AIO)

All-in-One (AIO) 是一个面向多 CLI Coding Agent 的本地一体化工作台，重点适配 **Codex (`codex app-server`)** 与 **Antigravity (`agy acp`)** 全量能力，并支持 Claude Code 等多引擎协同、多仓库 Git Worktree、Turn 级快照回滚、子 Agent 编排、Diff/PR 评审与远程访问。

> **开源声明 / Attribution & Trademark Notice**
>
> All-in-One (AIO) is an independent, unofficial derivative project built on the MIT-licensed source code of T3 Code (upstream commit `e783df70`). It is **not** affiliated with, endorsed by, or maintained by T3 Tools, Inc.
>
> Original copyright and MIT license terms are preserved in [LICENSE](./LICENSE). All T3 Code trademarks, wordmarks, logos, and brand assets have been replaced with AIO branding.

## 核心增强（相对上游基线）

- **Antigravity 默认实例直接复用本机 `agy` CLI 登录态**：默认实例直接读取本机 `~/.gemini` 与 `antigravity-cli` 凭证、技能、MCP 与配额，无需在设置页二次登录；新增多账号实例或非个人 Google 账号模式仍保留独立 profile 隔离。
- **开箱即用 Codex + Antigravity**：完整支持 Codex `app-server` 与 Antigravity `acp` 原生协议交互（模型/思考深度/权限模式/斜杠命令/子 Agent/上下文压缩/用量统计）。

## 开发启动

依赖工具链：Vite+ (`vp`)、Node.js `26.14.0`、pnpm `12.26.0`（可通过 `vp env` 管理，不侵入全局 Node 版本）。

```bash
# 安装依赖
vp env exec --node 26.14.0 --package-manager pnpm@12.26.0 pnpm install --frozen-lockfile

# 启动本地开发服务（Web + Server）
vp env exec --node 26.14.0 --package-manager pnpm@12.26.0 vp run dev

# 如从 Windows 浏览器访问 WSL2 中的服务，可允许对应 Origin：
T3CODE_DEV_ALLOWED_ORIGINS="http://localhost:5733,http://127.0.0.1:5733" \
  vp env exec --node 26.14.0 --package-manager pnpm@12.26.0 vp run dev
```

## 许可协议

本项目源码遵循 [MIT License](./LICENSE)。

# AIO 功能待办

## 已在 `v1.0.1` 完成

- [x] **双主题视觉与 7 档语义排版升级**：Vibrancy Obsidian × Neutral Alabaster 护眼浅色主题、统一浮层/表单/弹窗原语与右侧 AI 分栏体系。
- [x] **实时资源监控**：主机库内置远端 Linux 服务器实时监控面板（CPU / 内存 / 磁盘 / 网络 / Top 进程 / NVIDIA GPU / 华为昇腾 NPU），以及顶栏本机负载实时弹层。
- [x] **SQL 结果提取与交互升级**：引擎专属图标、三级联菜单、多行框选 `Ctrl+C` 多格式提取（TSV / CSV / SQL Inserts / Updates / WHERE）与异步导出。

## 已在 `v1.0.0` 完成

- [x] **SQL & Redis 数据库工作台**：支持 MySQL、PostgreSQL、TiDB、ClickHouse、SQLite 与 Redis（单机/集群），内置结果集虚拟滚动、DDL 查看与生产写操作二次确认。

## 后续规划（未排期）

以下是待讨论的后续演进方向，顺序不代表优先级：

- [ ] 在当前 SSH 终端内嵌**服务器实时监控停靠面板**（可与底部/右侧 SFTP 同时显示或切换）。
- [ ] 支持**多主机批量执行与广播输入**，向选定的主机批量发送命令或同步终端输入。
- [ ] 在 SSH 工作区查看和管理远端 **Docker 容器**。
- [ ] macOS Apple Developer ID 签名与公证、Windows Authenticode 代码签名自动化。

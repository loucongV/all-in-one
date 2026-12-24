# AIO 功能待办

## 已在 `v1.0.0` 完成

- [x] **SQL & Redis 数据库工作台**：支持 MySQL、PostgreSQL、TiDB、ClickHouse、SQLite 与 Redis（单机/集群），内置结果集虚拟滚动、DDL 查看、SSH 跳板机复用与生产写操作二次确认。

## 后续规划（未排期）

以下是待讨论的后续演进方向，顺序不代表优先级：

- [ ] 在当前 SSH 终端按需开启**服务器实时监控**，查看系统概况、CPU、内存、网络、磁盘和进程排行。监控面板跟随当前主机，可与底部 SFTP 同时显示，或与右侧 SFTP 切换。
- [ ] 支持**多主机批量执行与广播输入**，向选定的主机批量发送命令或同步终端输入。
- [ ] 在 SSH 工作区查看和管理远端 **Docker 容器**。
- [ ] macOS Apple Developer ID 签名与公证、Windows Authenticode 代码签名自动化。

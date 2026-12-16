# GemLatch v0.8.0

GemLatch v0.8.0 introduces the **Reverse MCP Hub** architecture, **Snapshot TTL Retention**, and **Dynamic Read-Only Mounts**, eliminating per-workstation public tunnels while tightening operational hygiene across Linux, Windows, and macOS.

## English

- **Reverse MCP Hub over Full-Duplex WebSocket (`--connect-broker`).** Workstations behind NAT/CGNAT now connect outbound to the central Chrome Broker over WebSocket (`GET /broker/v1/agent/ws`) and serve Gemini Web through a single unified public MCP URL (`POST /mcp/<hub_key>` or `POST /mcp/<hub_key>/<client_id>`). Dual-key isolation keeps `broker.token` (workstation registration) strictly separate from `hub-mcp.key` (Gemini Web ingress), with automatic reconnect backoff, heartbeats, and session-affinity routing.
- **Snapshot TTL Retention (`--snapshot-retention-hours`).** Automatically prunes `.mcp-trash` rollback snapshots older than 72 hours by default (`0` disables age-based pruning), working alongside the 20-snapshot count cap while pinning any snapshot with a pending `restore.json` recovery journal.
- **Dynamic Read-Only Mounts (`/local/read-roots`).** Add or remove read-only reference directories at runtime via loopback-only `GET/POST /local/read-roots` and `DELETE /local/read-roots/{alias}` without restarting the gateway, reusing full `SandboxPath` validation and rejecting attempts to unmount static CLI/allowlist mounts (`409 Conflict`).
- **Setup Studio & `config import` Hub Closure.** `gemlatch setup` now generates and exports `hub-mcp.key` (`0600`), provides one-click copy for the unified `@gemlatch` MCP URL, displays live `connected_agents` in broker health checks, and supports `connect_broker` in `PairingBundle` / `gemlatch config import` without writing `hub-mcp.key` to workstation `config.toml`.

## 简体中文

GemLatch v0.8.0 正式推出 **Reverse MCP Hub（全双工 WebSocket 反向 MCP 网关）**、**快照 TTL 自动清理** 与 **运行时动态只读挂载**，彻底免去每台开发机单独维护公网隧道的运维负担。

- **全双工 WebSocket 反向 MCP Hub（`--connect-broker`）。** NAT 后的开发机通过出站 WebSocket（`GET /broker/v1/agent/ws`）反向注册至中心 Chrome Broker，Gemini Web 只需配置一个统一公网 MCP 入口（`POST /mcp/<hub_key>` 或 `POST /mcp/<hub_key>/<client_id>`）即可透明路由至目标开发机；严格隔离开发机注册令牌（`broker.token`）与 Gemini Web 入口密钥（`hub-mcp.key`），内置指数退避重连、心跳保活与会话亲和路由。
- **快照 TTL 自动清理（`--snapshot-retention-hours`）。** 默认自动清理超过 72 小时的 `.mcp-trash` 回滚快照（设为 `0` 关闭按时间清理），与既有 20 份数量上限并行生效，并自动锁定存在未完成恢复日志（`restore.json`）的快照防止误删。
- **运行时动态只读挂载（`/local/read-roots`）。** 新增仅限本机回环访问的 `GET/POST /local/read-roots` 与 `DELETE /local/read-roots/{alias}`，免重启热增删只读参考目录，复用完整 `SandboxPath` 安全校验并保护静态 CLI/allowlist 挂载（返回 `409 Conflict`）。
- **Setup Studio 与 `config import` 反向 Hub 配置闭环。** `gemlatch setup` 支持生成并导出 `0600` 权限的 `hub-mcp.key`、一键复制统一 `@gemlatch` MCP URL、实时查看 Broker 在线节点（`connected_agents`），并支持在配对码与 `gemlatch config import` 中下发 `connect_broker` 配置（不向开发机持久化 `hub-mcp.key`，维持双密钥隔离）。

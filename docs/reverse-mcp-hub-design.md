# GemLatch Remote v0.8.0 架构设计：Reverse MCP Hub 与 OS 级沙盒增强

> 编制日期：2026-12-16  
> 适用仓库：`workautomate/gemlatchremote`（基于 `v0.7.0` 远程 Chrome Broker 架构演进）  
> 核心灵感：借鉴官方 Gemini Desktop App（`GeminiConnector.exe`）的 **控制面 / 执行面分离 + 反向长连接穿透 + OS 级强沙盒 + 写前快照 TTL** 范式，全部使用开放标准 MCP 协议与纯 Rust 单二进制实现。

---

## 1. 背景与待解决的痛点

在 `v0.7.0` 中，`gemlatchremote` 已经完成了 Chrome 宿主机与开发机的解耦，但 Mode 2（`delegate` 闭环委派）在多开发机场景下仍存在三项运维摩擦：

1. **双隧道部署负担**：Chrome 宿主机已部署 `cloudflared` / `Caddy` 暴露 `broker`（`:3007`），但**每台内网开发机仍需单独运行一根 `cloudflared` 或 `ngrok` 隧道**将本机 `:3006` 暴露到公网供 Gemini Web 回调。
2. **多机 `@AppName` 维护成本**：每新增或切换一台开发机（笔记本 / WSL / 公司内网机 / ARM64 云主机），都要在 Gemini Web Developer Mode 里单独注册或修改 Custom MCP App URL。
3. **应用层围栏边界**：现有 `SandboxPath` 与 `allowlist.toml` 属于应用层校验；在开启 `--enable-shell-exec` 或执行受允许的 `python` / `node` 脚本时，子进程仍受限于操作系统当前用户权限，缺乏 Windows OS 级强隔离。

### 设计目标

- **开发机零公网隧道、零端口暴露**：开发机以纯内网出站方式主动连接 Broker（`wss://.../broker/v1/agent-ws` 全双工 WebSocket），由 Broker 统一承接 Gemini Web 云端 MCP 回调并反向路由回开发机。
- **Gemini Web 只需配置一个固定 `@gemlatch`**：单 `@AppName` 自动跟随当前持有 Chrome 槽位的开发机，同时保留按 `client_id` 显式路由以支持多机并发。
- **零重写现有 MCP 引擎 + Binary 零膨胀传输**：采用 **HTTP-over-WebSocket 多路复用**（`axum/ws` + `tokio-tungstenite/rustls-tls-webpki-roots`），控制消息走 JSON Text 帧，请求/响应正文走原生 **Binary 帧**（零 Base64 膨胀与逐块 HTTP 开销），完整透传 `rmcp` Streamable HTTP（含 `Mcp-Session-Id` 与 SSE `text/event-stream`），开发机 `AgentTools`、脱敏、CAS 补丁、Worktree 与验收门零改动。
- **维持既有安全与单二进制红线**：代码不出开发机、CDP 锁死宿主机 `127.0.0.1:9222`、不引入重型三方依赖，面向资源充足的专用 Chrome 宿主机（Windows PC / 2C16G+ Linux 服务器）与多开发机并发场景设计。

---

## 2. 总体架构拓扑

```text
开发机 A / B / N（纯内网，零公网隧道）                  专用宿主机 / 公网入口（唯一 HTTPS 域名）
┌────────────────────────────────────────┐            ┌──────────────────────────────────────────────┐
│ AI Coding Agent (Claude/Codex/Cursor)  │            │  cloudflared / Caddy (TLS 终结，443)          │
│   │ gemlatch delegate --broker-url ... │            │   ├── /broker/v1/*  (Bearer + CF Access)     │
│   ▼                                    │            │   └── /mcp/*        (独立 hub_mcp_key)        │
│ gemlatch 本地网关 (127.0.0.1:3006)     │            └───────────────────────┬──────────────────────┘
│   ├── Local Task Bus / Worktree / 验收 │                                    │
│   ├── rmcp Streamable HTTP (/mcp/...)  │                                    ▼
│   └── AgentTunnel 协程 (--connect-broker)           ┌──────────────────────────────────────────────┐
│          │                             │            │ gemlatch broker (127.0.0.1:3007)             │
│          │ ① 主动出站 WSS 反向长连接    │            │   ├── Chrome CDP 槽位队列 / 冷却表            │
│          │    (RegisterDevice + 心跳)  ├───────────▶│   ├── AgentRegistry (在线开发机连接池)         │
│          │                             │            │   ├── Reverse MCP Router                     │
│          ◀── ② 反向透传 MCP JSON-RPC ──┤            │   │     • /mcp/<hub_key> → 活跃槽位归属机     │
│          │     与 SSE 流式响应          │            │   │     • /mcp/by-client/<id>/<hub_key>      │
└──────────┴─────────────────────────────┘            │   └── 本机回环 CDP (127.0.0.1:9222) → Chrome   │
                                                      └───────────────────────▲──────────────────────┘
                                                                              │ ③ 唯一固定 @gemlatch
                                                                      Gemini Web 云端
```

### 安全边界（Fail-Closed）

1. **双密钥隔离**：
   - `broker_token`（原有 43 字符 256-bit 密钥）：仅用于开发机管理 `/broker/v1/*` 与建立反向 `agent-ws`。
   - `hub_mcp_key`（独立 43 字符 256-bit 密钥，存 `.runtime/hub-mcp.key`，`0600` 权限）：仅用于 Gemini Web 回调 `/mcp/<hub_mcp_key>`。即使 MCP URL 泄漏，攻击者也无法接管 Broker 槽位或注册伪造开发机。
2. **开发机侧路径白名单硬锁**：
   - 开发机 `AgentTunnel` 收到反向请求后，**忽略远端传入的任意路径**，强制改写为本机回环 `http://127.0.0.1:<local_port>/mcp/<local_secret_key>`，绝不转发至 `/local/*`、`/health` 或其他本地端口。
3. **只读控制面不可被远端触达**：
   - `/local/*`（任务提交、工作区热切、快照恢复）继续严格执行 `local_only` 回环中间件，不经过反向隧道暴露。

---

## 3. Reverse MCP Tunnel 协议设计（`/broker/v1/agent-ws` 全双工 WebSocket）

### 3.1 连接建立与设备注册（对应 `RegisterDevice`）

1. **握手鉴权**：
   - 端点：`GET /broker/v1/agent-ws`（`WebSocketUpgrade`，单帧上限 `4 MiB`）。
   - 复用现有 `require_bearer` 中间件（常量时间比对 `Authorization: Bearer <broker_token>` + IP 级防爆破 `429` 封禁 + 可选 Cloudflare Access Service Token 请求头）。
2. **注册首帧（`Hello` / `Welcome`）**：
   - 握手成功后，开发机必须在 `5s` 内发送第一条 `Message::Text` JSON 帧：
   ```json
   {
     "type": "hello",
     "protocol_version": 1,
     "client_id": "dev-laptop",
     "mention": "dev-laptop",
     "workspace_hint": "gemlatch",
     "version": "0.7.0",
     "max_inflight": 64
   }
   ```
   - Broker 校验 `protocol_version == 1` 与 `client_id` 合法性（`1..=128` 字节，仅允许 ASCII 字母/数字/`-`/`_`/`.`），回复 `Welcome` 帧：
   ```json
   {
     "type": "welcome",
     "protocol_version": 1,
     "connection_id": "conn_...",
     "client_id": "dev-laptop",
     "heartbeat_interval_sec": 20,
     "max_inflight": 64,
     "max_body_bytes": 16777216
   }
   ```
3. **同 `client_id` 重连顶替策略**：
   - 若 `AgentRegistry` 中已存在同 `client_id` 的连接，新连接原子替换路由表项并立即关闭旧下行队列（触发旧连接发送 `Close`），旧连接上未完成的请求立即向调用方返回 `503 Service Unavailable`，且旧连接清理时不会误删新连接。

### 3.2 多路复用帧格式（Text 控制帧 + Binary 数据帧）

单条全双工 WebSocket 连接承载并发 HTTP/SSE 事务，以随机 `req_id`（`req_<16-char>`）关联请求与响应：
- **控制帧（`Message::Text` JSON）**：`hello`、`welcome`、`req_start`、`req_cancel`、`resp_start`、`resp_error`。
- **数据帧（`Message::Binary`，零 Base64 开销）**：`[4-byte big-endian meta_len][UTF-8 JSON BinaryChunkMeta { kind: "req_body" | "resp_body", req_id, eof }][raw body bytes]`，默认单块 `1 MiB`（单帧上限 `4 MiB`，总请求体上限 `16 MiB`）。
- **保活**：Broker 每 `20s` 发送原生 WebSocket `Ping`，任意侧 `60s` 无帧交互判定对端掉线并立即清理路由与在途请求。

### 3.3 多开发机路由规则（单 `@gemlatch` + 显式前缀双模式）

Broker 暴露两组公开 MCP 入口（均要求路径携带 `hub_mcp_key` 并通过常量时间校验，自动附加 `X-Accel-Buffering: no` 防止 Caddy / Cloudflare 缓冲 SSE）：

1. **模式 A：单 `@gemlatch` 动态槽位路由（推荐默认）**
   - 入口：`ANY /mcp/{hub_mcp_key}`
   - 路由优先级：
     1. **粘性会话优先**：若请求带 `Mcp-Session-Id` 且命中 Broker 内存中的 `mcp_session_routes[session_id] -> client_id`（TTL `30m`，每次请求续期），直接发往对应开发机，保证多轮工具调用不串机。
     2. **活跃槽位绑定**：对于新的 `initialize` 请求（无 `Mcp-Session-Id`），若当前 `max_concurrency == 1` 且存在活跃的 `delegate` 会话（`ActiveSession.client_id`），直接绑定到该 `client_id` 并记录 `mcp_session_routes`。
     3. **单在线兜底 / 默认开发机**：若无活跃 `delegate` 会话（例如用户在 Gemini Web 手工 `@gemlatch` 聊天），当在线开发机恰好只有 1 台时自动路由到该机；多台在线时回落到 `broker.toml` 配置的 `default_mcp_client_id`；均未命中则返回 `503 Service Unavailable`（清晰提示当前在线 `client_id` 列表）。
2. **模式 B：显式设备前缀路由（多机并发零歧义）**
   - 入口：`ANY /mcp/by-client/{client_id}/{hub_mcp_key}`
   - 直接按 `client_id` 查 `AgentRegistry`，不依赖槽位绑定，适合 `max_concurrency > 1` 或长期固定绑定某台主机的场景。

---

## 4. 关键可靠性与资源约束设计

| 风险点 | 防护设计 |
| :--- | :--- |
| **Cloudflare Tunnel 100s 空闲断连** | 1) WS 控制通道每 `20s` 发送 Ping/Pong；2) 对 `text/event-stream` 长响应，Hub 每 `15s` 无数据块时自动注入 SSE 注释帧 `: keepalive\n\n`，防止长耗时 `scoped_exec`（如 `cargo test`）被边缘网关掐断。 |
| **流控与防慢消费者积压** | 1) 每个 `AgentConnection` 写队列使用有界通道 `mpsc::channel(256)`（防异常断连内存泄漏）；2) 单机最大并发 `max_inflight = 64`（可配置）；3) 请求体上限 `16 MiB`（对齐 `MAX_MCP_BODY_BYTES`），单帧上限 `4 MiB`；4) 响应流直接通过 Axum `Body::from_stream` 零等待透传，降低首字节延迟。 |
| **开发机网络闪断 / 休眠唤醒** | 开发机 `AgentTunnel` 内置指数退避 + ±30% 抖动自动重连（`1s → 2s → 4s → ... → 30s`），支持主地址 `broker_url` 与 `broker_fallback_url` 自动切换，重连后无需重启本地 `gemlatch` 网关。 |
| **本机重启或切换工作区** | `gemlatch` 本地网关支持 `/local/workspace` 热切，且 `AgentTunnel` 只代理到 `127.0.0.1:<port>`，工作区切换对反向隧道完全透明；隧道掉线不阻塞本机 CLI 与本地任务总线。 |
| **可观测性与诊断** | 1) `GET /broker/v1/health` 新增 `connected_agents: Vec<ConnectedAgentSummary>`（`client_id`、`connected_since_unix`、`last_pong_unix`、`inflight`）；2) `gemlatch doctor` 新增 `reverse_mcp_hub` 检查项，验证本机 `client_id` 是否在线注册。 |

---

## 5. 配套战术增强（源自 `GeminiConnector` 拆解）

### 5.1 快照时间过期清理（`retention_hours`）与动态只读挂载

1. **快照 TTL 回收（`src/snapshot.rs`）**：
   - 新增 `--snapshot-retention-hours`（默认 `72`，`0` 表示禁用按时清理，仍受现有字节预算上限约束）。
   - 清理逻辑复用现有安全门禁：**绝不删除仍被未完成补偿恢复（pending restore）或活跃受管任务引用的快照**。
2. **运行时动态增删只读目录（`src/main/server.rs`）**：
   - 在仅回环的 `/local/*` 控制面新增 `POST /local/read-roots`（挂载临时只读目录，带可选 `alias`）与 `DELETE /local/read-roots/{alias}`（卸载）。
   - 复用 `SandboxPath` 既有校验（拒收不存在目录、符号链接逃逸、敏感系统根与受保护控制目录），无需重启网关即可临时给 Gemini 开放参考仓库或日志目录。

### 5.2 Windows 原生 `AppContainer` 强沙盒（Opt-in）

针对 Windows 上开启 `--enable-shell-exec` 或白名单脚本执行时的 OS 级隔离短板，新增 Opt-in 标志 `--windows-appcontainer`（默认关闭，仅 Windows 生效，复用已在 `Cargo.toml` 中的 `windows-sys`）：

1. **Profile 创建**：启动时通过 `CreateAppContainerProfile` 创建独立低权限容器（如 `GemLatch.Sandbox.<workspace_hash>`），获取其 `PSID`。
2. **最小目录 ACL 授权**：通过 `SetNamedSecurityInfoW` 仅向该 AppContainer SID 授予：
   - `--root`：读写执行（允许构建与测试）
   - `--read-root`：只读
   - 显式排除 `.runtime/`、`allowlist.toml`、`secret.key`、`broker.token`（独立 Deny ACE 或置于容器外）。
3. **进程创建绑定**：在 `src/process.rs` 中通过 `InitializeProcThreadAttributeList` + `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` 拉起受控子进程，并继续纳入现有 `JobObject`（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）防止孤儿进程残留。
4. **回退与边界**：AppContainer 下默认禁止出站网络（无 `internetClient` capability），仅在显式配置 `--appcontainer-allow-network` 时放开；若宿主权限不足创建 Profile，启动阶段即 fail-closed 报错而非静默降级为无沙盒执行。

---

## 6. 模块改动清单与 Cargo 依赖评估

### 依赖变化（遵循 `dependency_policy.py`）
- `Cargo.toml`：仅将 `axum = "0.8.9"` 调整为 `axum = { version = "0.8.9", features = ["ws"] }`（`axum` 内置 WebSocket 复用已在依赖树中的 `tokio-tungstenite` / `tungstenite`，**不引入新的外部三方框架**）。
- 开发机侧 WS 客户端直接使用现有 `tokio-tungstenite` + `rustls`（或 `reqwest` 已有 TLS 配置）支持 `wss://`。

### 代码结构规划

| 模块 / 文件 | 类型 | 职责 |
| :--- | :--- | :--- |
| `src/broker/tunnel.rs` | 新增 | Reverse MCP 帧类型定义、`AgentRegistry`、多路复用分发器、SSE 流式透传与 `keepalive` 注入、`mcp_session_routes` 粘性映射 |
| `src/broker/agent_tunnel.rs` | 新增 | 开发机侧出站 WSS 反向代理客户端（自动重连、请求转发至本机 `127.0.0.1:<port>/mcp/<local_key>`、取消传播） |
| `src/broker/server.rs` | 修改 | 挂载 `/broker/v1/agent-ws`、`/mcp/{hub_key}`、`/mcp/by-client/{client_id}/{hub_key}`；生成/加载 `hub-mcp.key`；`BrokerHealthResponse` 增加 `connected_agents` |
| `src/broker/protocol.rs` | 修改 | 新增 `ConnectedAgentSummary`，扩展 `BrokerHealthResponse`（向后兼容 `#[serde(default)]`） |
| `src/main/cli.rs` & `src/main.rs` | 修改 | 网关主命令新增 `--connect-broker` / `--broker-url` / `--broker-fallback-url` / `--broker-token-file` / `--client-id` 与 `--snapshot-retention-hours`、`--windows-appcontainer` |
| `src/main/setup_ui.rs` | 修改 | `gemlatch setup` 与 `gemlatch config import` 支持展示唯一公网 `@gemlatch` MCP URL 并一键同步开发机反向隧道配置 |
| `src/snapshot.rs` | 修改 | 增加按 `retention_hours` 清理过期快照逻辑（保护 pending restore 引用） |
| `src/process.rs` | 修改 | Windows 分支新增 Opt-in `AppContainer` 启动路径 |

---

## 7. 分阶段实施路线与验收标准

### M1：Reverse MCP Hub 核心闭环（最高优先级）
- 实现 `src/broker/tunnel.rs`、`src/broker/agent_tunnel.rs` 及 Broker 路由与双密钥鉴权。
- 跑通“开发机无隧道 `--connect-broker` → Broker 统一 `/mcp/<hub_key>` → 槽位归属自动路由 → 流式 SSE 工具执行 → 断线重连”。
- **验收标准**：新增本地回环端到端集成测试，覆盖 JSON-RPC 普通调用、SSE 分块流式返回、大请求体分片、`req_cancel` 中途取消、同 `client_id` 重连顶替、`hub_mcp_key` 错误返回 `401`、非法路径无法越权触达 `/local/*`。

### M2：配置闭环与运维补强
- 将 Reverse MCP Hub 接入 `gemlatch setup`（Web 配置中心一键复制唯一的 `@gemlatch` URL）、`gemlatch config import` 与 `gemlatch doctor`。
- 落地快照 `retention_hours` 自动清理与 `/local/read-roots` 动态挂载。
- **验收标准**：`tests/http_smoke.py` 补齐 Hub MCP 路由与 `/broker/v1/health` `connected_agents` 冒烟校验。

### M3：Windows `AppContainer` 强沙盒
- 在 `src/process.rs` 落地 `--windows-appcontainer`，补齐 Windows GitHub Actions 专项测试（验证工作区内读写成功、工作区外与 `.runtime/` 访问被 OS 拒绝）。

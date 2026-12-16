# GemLatch 分布式改造方案：专用 Chrome Broker 架构设计（方案二）

## 1. 背景与目标

原版 GemLatch（`v0.6.7`）的子代理委派模式（`--enable-delegate`）要求**宿主 AI Coding Agent、本地 MCP 网关、Chrome CDP（`127.0.0.1:9222`）三者运行在同一台电脑**上。核心限制来自四处同机强约束：

1. `src/local_http.rs`：`request_raw` 写死连接 `127.0.0.1`，且 `validate_loopback_host` 拒绝非回环主机。
2. `src/cdp.rs`：`validate_loopback_ws` 强制要求 `ws://127.0.0.1` 或 `ws://localhost`。
3. `src/gemini_dom.rs`：`attach_files` 通过 `DOM.setFileInputFiles` 传入本地磁盘路径，要求文件位于 Chrome 所在主机。
4. `src/main/auth.rs`：`/local/*` 任务总线接口拒绝非回环来源与代理头。

### 改造目标
* **浏览器集中托管**：Chrome 与 CDP 仅运行在一台专用服务器（Chrome Host，如带图形界面/noVNC 的 Linux 或 Windows 主机），CDP 端口 **继续仅监听 `127.0.0.1:9222`，绝不暴露到网络**。
* **开发机零浏览器依赖**：任意开发机（Windows / macOS / Linux / WSL / 远程开发机）只需运行本地 AI Coding Agent 与精简的 `gemlatch` 网关，通过 `--broker-url` 接入专用 Chrome Broker。
* **多机安全共享**：由 Chrome Broker 统一管理全局执行槽位（FIFO 互斥队列）、跨机模型限流冷却、远程附件安全中转与人工审批提醒。
* **单二进制原生 HTTPS/WSS**：自 `v0.7.0` 起 `BrokerClient` 迁移至内置 `reqwest`（`rustls` + HTTP/2 连接池，零外部 `curl`/OpenSSL 依赖）；自 `v0.8.0` 起新增全双工 WebSocket **Reverse MCP Hub**（开发机零公网隧道，详见 [Reverse MCP Hub 架构设计](./reverse-mcp-hub-design.md)）。

---

## 2. 系统拓扑与职责划分

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ 开发机 A / B / N（任意 OS，无需安装 Chrome）                                    │
│  [Claude Code / Cursor / Antigravity]                                        │
│       │  gemlatch delegate --broker-url <broker-host>:3007 ...               │
│       ▼                                                                      │
│  [gemlatch 本地网关 (127.0.0.1:3006)]                                        │
│    • Local Task Bus（单机任务状态 / 验收命令 / 隔离 git worktree / 快照回滚）   │
│    • MCP 工具面（8~12 个沙箱工具，不接触远程 Broker 凭证）                      │
└───────┬──────────────────────────────────────────────────────▲───────────────┘
        │ ① 内网私网 (Tailscale/WireGuard)                      │ ④ 官方 MCP 回调
        │    HTTP + Bearer 256-bit Token                       │    POST /<pc>/mcp/<key>
        ▼                                                      │
┌───────────────────────────────────────┐         ┌────────────┴───────────────┐
│ 专用 Chrome 服务器（Chrome Host）       │         │ 公网 HTTPS 入口（可选统一） │
│  [gemlatch broker (<broker-ip>:3007)] │         │  Caddy / Cloudflare Tunnel │
│    • 全局 FIFO 槽位锁与排队            │         │  /pc-a/mcp/* → pc-a:3006   │
│    • 全局模型限流冷却表                │         │  /pc-b/mcp/* → pc-b:3006   │
│    • 临时附件安全落盘(0600)与即用即删   │         └────────────▲───────────────┘
│    • Webhook/飞书人工介入通知          │                      │
│       │ ② 本机回环 CDP (127.0.0.1:9222)│                      │
│       ▼                               │                      │
│  [Chrome (已登录个人 Gemini 账号)] ────┼──────────────────────┘
│    • 英文界面 / Developer Mode         │ ③ Gemini Web 发起官方 MCP 工具调用
│    • 多开发机各自注册 @pc-a / @pc-b    │
└───────────────────────────────────────┘
```

### 安全边界原则
1. **代码不出开发机**：Chrome Broker 不接触任何开发机的源代码、Git 仓库或 `.mcp-trash` 快照，只接收最小触发信息（`@mention`、模型门禁、可选附件字节、非敏感触发指令）。同时开发机 `shell_exec` / `exec` 子进程会自动剥离 `GEMLATCH_*TOKEN*`、`*SECRET*`、`*KEY*` 与 `GEMLATCH_BROKER_URL` 环境变量。
2. **CDP 不出服务器**：`src/cdp.rs` 的 `validate_loopback_ws` 保持不动，CDP 仍严格锁死在 Chrome 服务器的 `127.0.0.1:9222`。
3. **HTTPS 反代与防爆破鉴权**：Broker 默认绑定 `127.0.0.1:3007`，由本机 **`cloudflared`** 或 **`Caddy`** 终结 TLS/HTTPS 并放行 `/broker/v1/*`（启用 Reverse MCP Hub 时同时放行 `/mcp/*`）。`/broker/v1/*` 强制校验 `Authorization: Bearer <43-char-256bit-key>`（常量时间比对），并按 `CF-Connecting-IP` / `X-Forwarded-For` / `ConnectInfo` 做 IP 级防爆破封禁（60s 内失败 10 次封禁 5 分钟返回 `429`）；`/mcp/*` 使用独立的 `.runtime/hub-mcp.key` 实现双密钥隔离。开发机客户端使用内置 `reqwest`（`rustls` + HTTP/2 连接池）原生支持 `https://` 与 Cloudflare Access Service Token。

---

## 3. Chrome Broker HTTP API 契约（`/broker/v1/*`）

所有 `/broker/v1/*` 接口均校验 `Authorization: Bearer <token>`，请求体上限 `32 MiB`（兼容最大 `20 MiB` 附件经 Base64 编码后约 `27 MiB`）。

| 方法与路径 | 用途 | 关键请求/响应字段 |
|---|---|---|
| `GET /broker/v1/health` | 存活探针（Liveness）与容量检查 | 返回 `ok`, `version`, `cdp_port`, `cdp_reachable`, `active_sessions`, `max_concurrency`, `queue_depth`, `cooldowns`, `connected_agents` |
| `GET /broker/v1/ready` | 就绪探针（Readiness） | 同上；本机 Chrome CDP 可达时返回 `200 OK`，不可达时返回 `503 Service Unavailable`，供看门狗与反代精准判活 |
| `POST /broker/v1/sessions` | 申请浏览器槽位并发送触发词 | 入参：`client_id`, `task_id`, `mention`, `trigger_text`, `continue_chat`, `chat_url`, `ui_mode`, `web_tool`, `web_model_candidates`, `attachments[]`, `queue_wait_sec`, `ttl_sec`；出参：`session_id`, `target_id`, `chat_url`, `ui_mode`, `web_model`, `baseline_replies`, `blocked` |
| `GET /broker/v1/sessions/{id}/probe` | 轮询页面状态（供开发机 watchdog 并行监听） | 查询参数：`include_reply=true\|false`, `deep_research=true\|false`；返回 `PageProbe` + 可选 `last_reply` + `blocked_reason` |
| `POST /broker/v1/sessions/{id}/nudge` | 发送一次跟进催促消息 | 入参：`text`；返回 `{ ok: true }` |
| `POST /broker/v1/sessions/{id}/confirm-research` | 确认 Deep Research 研究方案（点击 `Start research`） | 无入参；返回 `{ clicked: true\|false }` |
| `GET /broker/v1/sessions/{id}/images` | 在 Chrome 会话上下文内提取生成图片字节 | 无入参；返回 `{ session_id, images: [{ mime_type, width, height, data_base64 }] }` |
| `DELETE /broker/v1/sessions/{id}` | 释放槽位并按需关闭新开标签页 | 查询参数：`close_tab=true\|false`；立即唤醒排队中的下一个开发机 |
| `GET /broker/v1/cooldowns` | 获取跨机全局模型冷却表 | 返回 `{ cooldowns: { "<model>": { until_unix, reason } } }` |
| `POST /broker/v1/cooldowns` | 上报模型限流冷却 | 入参：`model`, `retry_after_sec`, `reason` |
| `POST /broker/v1/log-level` | 运行时免重启热切换 Broker 日志级别 | 入参：`{ level }`；返回 `{ ok: true, level }` |
| `GET /broker/v1/agent-ws` | Reverse MCP Hub 开发机出站全双工 WebSocket 隧道 | 详见 [Reverse MCP Hub 架构设计](./reverse-mcp-hub-design.md) |

### 状态码语义
* `200 OK` / `201 Created`：成功执行。
* `401 Unauthorized`：Bearer Token 缺失或校验失败。
* `404 Not Found`：会话不存在或已超时回收。
* `409 Conflict`：槽位被占用且超过 `queue_wait_sec` 排队等待超时（对应退出码 `11`）。
* `413 Payload Too Large`：附件总大小超限（> `20 MiB` 原始字节或 > `32 MiB` 请求体）。
* `422 Unprocessable Entity`：UI 模式或模型门禁不匹配（对应退出码 `13`）。
* `429 Too Many Requests`：所选模型全部处于全局冷却期，附带 `retry_after_sec`（对应退出码 `15`）。
* `503 Service Unavailable`：Chrome 服务器本机 CDP 不可达（对应退出码 `12`）。

---

## 4. 关键工程细节

### 4.1 全局槽位互斥、防断连泄漏与防死锁（Lease TTL）
* Broker 内部维护 `tokio::sync::Semaphore(max_concurrency)`（默认 `1`，防止多个任务互相抢占 Chrome 前台焦点）与活跃会话表 `sessions`。
* `handle_acquire_session` 使用 RAII `TabGuard` 托管新开标签页：即使客户端在 `setup_session_on_tab` 期间断连导致 Future 被 Axum 取消，也会在 `Drop` 时自动异步关闭孤立标签页（仅在成功入表或遇到 `ApprovalCard` 需人工审批时 disarm）。对于全新标签页（`continue_chat=false`），若发送前遭遇瞬时 `cdp_unavailable` / `dom_error` / `send_failed`，Broker 会自动关闭坏标签页并带随机抖动退避后换新标签页重试 1 次；选完 UI 模式与 Web 模型后亦会执行发送前 `probe_unblocked_page` 回读校验防止静默降级。
* 每个会话携带 `ttl_sec`（默认 `600s`），开发机每次调用 `/probe` 会自动续期。开发机 `BrowserBackend` 与远端 `watchdog` 对瞬时网络错误、超时及 `cloudflared`/`Caddy` 常见网关抖动（HTTP `502/503/504/520..=524`）采用指数退避 + ±30% 随机抖动重试（单次 `probe` 最多 4 次重试，watchdog 主循环额外容忍连续 3 次瞬时探测失败）；同时支持首动超时（`GEMLATCH_FIRST_ACTIVITY_TIMEOUT_SEC`，默认 `45s`）、停滞超时（`GEMLATCH_STALL_TIMEOUT_SEC`，默认 `120s`）与 Gemini Web 可见错误横幅识别。若开发机彻底断网或崩溃，后台 reaper 每 `10s` 扫描过期会话并自动释放槽位、关闭孤立标签页并清理 `notified_blocks` 去重记录。

### 4.2 跨机 `--attach` 附件中转
1. 开发机本地先用现有 `resolve_attachments` 按本地 `AttachmentPolicy` 和 `Redactor` 完成安全校验（防穿越、防敏感文件、单文件 ≤ `20 MiB`）。
2. 开发机读取文件字节并 Base64 编码，仅传 `filename`（剥离路径仅留安全 basename）与 `content_base64`。
3. Broker 收到后在 `0700` 权限的临时目录落盘为 `0600` 临时文件，调用现有 `gemini_dom::attach_files`，无论成功或失败均在 RAII `Drop` Guard 中立即删除临时文件。

### 4.3 人工审批（Allow/Deny / CAPTCHA / 登录）通知
* Broker 侧支持 `--notify-webhook <URL>`（可选，对接飞书 / 企业微信 / 钉钉 / Gotify / 自建通知）与 `--novnc-url <URL>`。
* 当 `probe` 检测到 `approval_card_visible`、`login_redirect` 或 `captcha_required` 时：
  1. 返回 `blocked` 状态给开发机（开发机按原逻辑进入等待或退出码 `4`）；
  2. Broker 异步触发一次去重 Webhook 告警，提示“哪个开发机（`client_id` / `mention`）在等审批”，并附带一键跳转的 noVNC/RDP 地址。

### 4.4 统一公网 MCP 入口（推荐 Caddy + Tailscale 配置）
开发机无需各自运行 `ngrok` / `cloudflared`，在公网 VPS 上配置一份 Caddy 路由即可（只放行 `/mcp/*`，阻止外部触及 `/local/*`）：

```caddyfile
mcp.example.com {
    # 开发机 A（内网地址 pc-a.tailnet:3006）
    handle_path /pc-a/* {
        @mcp path /mcp/*
        handle @mcp {
            reverse_proxy pc-a.tailnet:3006
        }
        respond 404
    }

    # 开发机 B（内网地址 pc-b.tailnet:3006）
    handle_path /pc-b/* {
        @mcp path /mcp/*
        handle @mcp {
            reverse_proxy pc-b.tailnet:3006
        }
        respond 404
    }
}
```

---

## 5. 实现状态说明

本设计文档所述 Phase 1–3 均已全部实现并合并至 `main`（`v0.7.0` 起升级为原生 `reqwest` rustls HTTP/2，`v0.8.0` 进一步引入全双工 WebSocket Reverse MCP Hub，`v0.8.1` 新增专用 Chrome 多 Profile 扫描与交互选择）。以下为初始分阶段改造记录供架构溯源：

### Phase 1：新增解耦模块（本分支已落盘，零修改主线现有代码）
* `src/broker/mod.rs`：模块导出与配置结构体 `BrokerConfig` / `RemoteBrokerConfig`。
* `src/broker/protocol.rs`：Broker 服务端与客户端共享的完整强类型 JSON 协议定义。
* `src/broker/client.rs`：纯 Rust HTTP/1.1 远程 Broker 客户端（支持任意内网 `host:port` + Bearer Token + 超时控制，不触碰 `local_http.rs` 回环红线）。
* `src/broker/server.rs`：Axum Broker 服务端（Bearer 常量时间鉴权、全局 FIFO 槽位队列、会话 TTL 自动回收、临时附件安全落盘与 RAII 清理、本机回环 CDP 驱动、跨机模型冷却表）。
* `src/delegate/browser_backend.rs`：统一 `BrowserBackend` 抽象层（`LocalCdp` / `RemoteBroker`），隔离页面生命周期操作。

### Phase 2：最小化接线（拉回本地带 Rust 1.96+ 编译环境的机器执行并验证）
1. `src/lib.rs`：导出 `pub mod broker;`。
2. `src/main/cli.rs`：
   * `Commands` 新增 `Broker(BrokerArgs)`（`--bind`、`--cdp-port`、`--token-file`、`--state-dir`、`--selectors`、`--max-concurrency`、`--notify-webhook`、`--novnc-url`）。
   * `DelegateArgs` 与 `DoctorArgs` 新增 `--broker-url`（环境变量 `GEMLATCH_BROKER_URL`）与 `--broker-token` / `--broker-token-file`（环境变量 `GEMLATCH_BROKER_TOKEN`）。
3. `src/main.rs`：路由 `Commands::Broker` 到 `gemlatch::broker::run_broker_server`，并将 `broker_url`/`broker_token` 注入 `DelegateOptions`。
4. `src/delegate/mod.rs` & `src/delegate/watchdog.rs`：
   * `DelegateOptions` 增加 `pub broker_url: Option<String>`、`pub broker_token: Option<String>`、`pub client_id: Option<String>`。
   * 当 `opts.broker_url.is_some()` 时，`prepare_delegate` 跳过本地 `list_targets(opts.cdp_port)`，改为调用 `BrokerClient::health()` 与 `BrokerClient::cooldowns()`；`execute_prepared` 使用 `BrowserBackend::Remote(...)` 驱动页面并在结束/出错时确保 `release()`。
5. `src/delegate/doctor/checks.rs`：`gemlatch doctor --broker-url ...` 检查远端 Broker 健康度与 Chrome CDP 状态。

### Phase 3：本地验证与测试矩阵
* `cargo check --all-targets` 与 `cargo test`（确保原有所有单元测试 100% 通过）。
* 新增 Broker 集成测试（Mock CDP WebSocket + `BrokerServer` + `BrokerClient`）：
  * Bearer Token 鉴权拒绝（401）与放行（200）；
  * 双客户端并发申请槽位的 FIFO 排队与超时返回 409；
  * 附件 Base64 上传落盘 `0600` 及请求结束后自动清理验证；
  * 会话 TTL 过期自动回收槽位验证。
* 端到端联调：Chrome 服务器运行 `gemlatch broker`，Windows/Linux 开发机运行 `gemlatch` 网关 + `gemlatch delegate --broker-url ...` 跑通 `recon`、`build` 与 `--attach` 任务。

# gemlatch 项目交接

## 项目定位
- 仓库来源：上游 `https://github.com/DicSeek/gemlatch`（`upstream`，`v0.6.7`，GPL-3.0-only），二次开发主仓库 `https://github.com/workautomate/gemlatchremote`（`origin`，私有仓库）。
- 核心改造（已合并至 `main`）：实现**专用 Chrome Broker 分布式架构**，将 Chrome CDP（`127.0.0.1:9222`）集中托管在专用 Chrome 服务器，任意开发机无需安装 Chrome 即可通过 `--broker-url` 接入并共享浏览器槽位。

## 关键目录与新增模块
- `src/broker/{mod,protocol,client,server}.rs`：`gemlatch broker` 服务端（常量时间 Bearer 鉴权、全局 FIFO 槽位互斥与 RAII 排队计数、孤立会话 TTL 自动回收、跨机模型冷却表与冷却过滤、临时附件 `0600` 落盘与 Drop 清理、标签页失败自动回收与 `--continue` 复用、人工阻塞去重 Webhook 告警）、纯 Rust HTTP/1.1 远程客户端（含截断体校验）及单元/集成测试。
- `src/delegate/browser_backend.rs`：本地 CDP / 远端 Broker 统一抽象层与错误码映射。
- `src/delegate/watchdog.rs` & `src/delegate/batch.rs`：完整接通 `delegate` 与 `delegate-batch` 远端模式（含会话持久化、`novnc_url` 透传、只读 Nonce 催促、写任务 Nudge 与 `CompletedUnreported`/sentinel 兜底）。
- `src/delegate/doctor/{mod,checks}.rs`：支持 `gemlatch doctor --broker-url ...` 远端 Broker 与 Chrome Host CDP 诊断。
- `docs/remote-broker-design.md`：架构设计文档与 `/broker/v1/*` 协议契约。
- `docs/remote-broker-guide.md`：完整中文部署与使用说明文档。
- `.github/workflows/ci.yml`：支持 `main` / `feat/*` 与 `workflow_dispatch` 触发，自动执行全套质量门禁并产出 `windows-x86_64`、`linux-x86_64`（musl 静态）、`macos-aarch64` 三平台编译产物。

## 仓库分工与上游同步策略
- `upstream`（`https://github.com/DicSeek/gemlatch`）：保持与原版 `gemlatch` 同步，定期检查上游更新，择优合入至本仓库。
- `origin`（`https://github.com/workautomate/gemlatchremote`）：二次开发主仓库，所有远程 Chrome Broker 与增强修复均维护于此。
- 服务端暴露聚焦 **`cloudflared`（Cloudflare Tunnel）** 与 **`Caddy`** 两种 HTTPS 反代方式，Broker 默认绑定 `127.0.0.1:3007`。

## 当前状态
- **已完成（2026-12-14）**：
  - 完成全部 10 个 Dependabot PR（`#1`–`#10`，含 `rmcp 3.13.0`、`tokio-tungstenite 0.30.0`、`windows-sys 0.101.0`、`jiff 1.1.1`、`rand 0.10.5` 及 GitHub Actions v7/v8 升级）Review 并合入 `main`。
  - 完成第一轮代码审计与修复并将 `feat/remote-chrome-broker` 合入 `main`。
- **已完成（2026-12-15，本地未提交，待用户确认后推送至 `origin/main` 触发 GitHub Actions 编译测试）**：
  - **Phase 1 — 借鉴 `gemini-mcp-bridge` 的浏览器自动化增强**：
    - `src/cdp.rs`：新增 `CdpClient::set_focus_emulation(bool)`（`Emulation.setFocusEmulationEnabled`）及单测。
    - `src/gemini_dom.rs`：在交互入口统一通过 `prepare_interactive_focus()` 启用后台焦点模拟；在 `DISABLED_OPTION_HELPER` 中过滤 `data-test-id` 含 `upsell` 的升级项；在分块 `Input.insertText` 后新增发送前长度完整性校验（空输入自动重聚焦重试一次，截断 fail-closed 报错）及单测。
    - `docs/internal/cdp-findings.md`：同步更新契约说明。
  - **Phase 2 — `gemlatchremote` 全项目安全性、稳定性与易用性全面修复（零新增 Cargo 依赖）**：
    - `src/broker/client.rs`：新增原生 `https://` 支持（经系统 `curl` + `0600` 临时 `-K` 配置文件传 Token + stdin 传 body）；修复 Chunked 解码按帧解析终止条件（避免正文含 `0\r\n\r\n` 被截断）；拒绝 URL/Token/`session_id` 中的控制字符与 CRLF 防头注入；补充单测。
    - `src/broker/server.rs`：新增 `TabGuard` RAII 防止 `acquire_session` 中途断连泄漏标签页；在 `require_bearer` 新增 IP 级防暴力破解限流（识别 `CF-Connecting-IP` / `X-Forwarded-For` / `ConnectInfo`，60s 失败 10 次封禁 5 分钟返回 `429`）及单测；启动时探测 CDP 可达性、告警非回环绑定与非法 Webhook URL；升级 `post_http_webhook` 原生支持 `https://`（经 `curl`）、校验 CRLF 并记录非 2xx/错误日志；会话释放与 reaper 清理 `notified_blocks`；锁获取改为 `unwrap_or_else(|e| e.into_inner())`。
    - `src/delegate/browser_backend.rs`：远端 `probe()` 针对瞬时 `Io`/`Timeout` 错误新增 250ms/500ms 两次退避重试。
    - `src/shell.rs` & `src/exec.rs`：子进程自动剥离 `GEMLATCH_*TOKEN*`、`*SECRET*`、`*KEY*` 与 `GEMLATCH_BROKER_URL` 环境变量。
    - `src/main/server.rs`：`RwLock`/`Mutex` 锁恢复改为 `unwrap_or_else(|e| e.into_inner())` 消除锁毒化 panic。
    - `src/main.rs`：新增 `~/.config/gemlatch/config.toml` 默认配置加载（优先级 `CLI > env > config.toml`，支持 `GEMLATCH_BROKER_TOKEN_FILE` 与 `~/` 展开）。
    - `src/main/cli.rs`、`src/install_rule.rs`、`examples/dispatch-delegate.{sh,ps1}`：新增 `--broker-url` / `--broker-token-file` / `--client-id` 透传与规则生成支持。
    - `scripts/start-chrome.sh`、`scripts/start-broker.sh`：补齐 Linux/macOS 启动脚本。
    - `docs/remote-broker-guide.md` & `docs/remote-broker-design.md`：聚焦 `cloudflared` 与 `Caddy` 反代方案、HTTPS Broker/Webhook 与 `config.toml` 同步更新。
- **已完成（2026-12-16，分支 `feat/reverse-mcp-hub`，本地待确认提交推送触发 CI）**：
  - **M1 — Reverse MCP Hub 核心闭环（原生全双工 WebSocket + Binary 帧）**：
    - `Cargo.toml`：启用 `axum = { version = "0.8.9", features = ["ws"] }` 与 `tokio-tungstenite = { version = "0.30", features = ["connect", "handshake", "rustls-tls-webpki-roots"] }`。
    - `.github/workflows/sync-lockfile.yml`（新增）：`workflow_dispatch` 自动运行 `cargo update --workspace`（及可选 `cargo fmt --all`）并回写 `Cargo.lock` 至当前分支，彻底解除 VPS 无 `cargo` 对依赖升级的限制。
    - `src/broker/tunnel.rs`：新增 `AgentRegistry`、全双工 WebSocket 多路复用器（Text JSON 控制帧 + Binary 零 Base64 数据帧 `[4-byte meta_len][JSON][raw bytes]`）、`20s` Ping / `60s` 断链探测、`Mcp-Session-Id` 30 分钟粘性会话路由、Mode A（`/mcp/{hub_key}`）与 Mode B（`/mcp/by-client/{client_id}/{hub_key}`）、`max_inflight = 64` 并发上限、连接替换防误删及单元测试。
    - `src/broker/agent_tunnel.rs`：新增开发机侧出站 WebSocket 隧道 `run_agent_tunnel`（`ws://` / `wss://` rustls + Cloudflare Access 请求头、指数退避 ±30% 抖动重连、严格硬锁本机回环 `http://127.0.0.1:<port>/mcp/<local_key>` 阻断 `/local/*`、Binary 流式回传）及单元测试。
    - `src/broker/{mod,protocol,client,server}.rs`：新增独立 `hub_mcp_key`（`.runtime/hub-mcp.key`，`0600` 权限，常量时间校验）、挂载 `/broker/v1/agent-ws`、`/mcp/{hub_key}`、`/mcp/by-client/{client_id}/{hub_key}`，将 `connected_agents` 纳入 `BrokerHealthResponse`，新增端到端回环集成测试 `reverse_mcp_hub_forwards_requests_end_to_end`。
    - `src/main/{cli.rs,../main.rs}`：主网关新增 `--connect-broker` / `--broker-url` / `--broker-fallback-url` / `--broker-token` / `--broker-token-file` / `--client-id` / `--mention`；`gemlatch broker` 新增 `--hub-mcp-key-file`。
    - `docs/reverse-mcp-hub-design.md`：同步更新为全双工 WebSocket + Binary 帧协议规范。
  - 注意：当前 VPS 仅 1GB 内存且未安装 `cargo`，变更 `Cargo.toml` 后可通过 `sync-lockfile.yml` 在 GitHub Actions 自动回写 `Cargo.lock`，再由 CI 执行编译与测试。
- **下一步**：
  - 提交并推送 `feat/reverse-mcp-hub` 至 `origin`，在 GitHub Actions 上先运行 `Sync Cargo.lock`（勾选 `run_fmt`），随后由 `CI` 跑完 `cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --locked` 与三平台构建。
- **阻塞项**：无。

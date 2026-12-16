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
- **已完成（2026-12-16，本地未提交，待用户确认后推送至 `origin/main` 触发 GitHub Actions 编译测试）**：
  - **Phase 3 — 生态调研能力补齐（零新增 Cargo 依赖）**：
    - **自定义 Gem 入口（`--gem <id|url>`）**：在 `src/gemini_dom.rs` 新增 `resolve_gemini_start_url` 严格校验 Gem ID / `https://gemini.google.com/gem/<id>` URL；在 `src/delegate/session.rs` 扩展 `is_specific_gemini_chat_url` 支持 `/gem/<id>/<chat_id>` 会话复用；全链路打通 `AcquireSessionRequest`、`gemlatch broker`、`delegate`、`delegate-batch`、`research`、`imagine`、`UserConfig` 及 `GEMLATCH_GEM` 环境变量。
    - **`imagine` 2x 原图升级与可选纯算法去水印**：升级 `src/gemini_dom.rs` `extract_generated_images_with_options`，默认将 Google CDN 预览 URL 重写为 `=s0` 抓取全尺寸/2x 原图（失败自动回落预览图与 canvas）；新增 `--strip-watermark`（opt-in）与 `--no-full-size`，在 Chrome `<canvas>` 内执行带相关性自检的 Reverse Alpha Blending 去水印；Broker 接口 `GET /broker/v1/sessions/{id}/images` 支持 `full_size` / `strip_watermark` 查询参数（向后兼容）。
    - **扩展 `WebToolKind` 与正交思考深度控制（`--thinking-depth standard|extended`）**：`WebToolKind` 新增 `CreateVideo`（Veo）与 `Canvas`；`DomSelectors` 新增向后兼容的 `thinking_depth_button`（支持 `selectors.toml` 覆写）；新增 `ensure_thinking_depth` 并接入 Broker、`delegate`、`delegate-batch`、`research`、`imagine` 与 `GEMLATCH_THINKING_DEPTH`；补充对应单元测试。
  - 注意：当前 VPS 仅 1GB 内存且未安装 `cargo`，所有 Rust 编译与测试均交由 GitHub Actions 执行。
- **下一步**：
  - 待用户确认后提交并推送本次改动至 `origin/main`，由 GitHub Actions 执行 `cargo fmt`、`clippy`、`cargo test` 与三平台构建。
- **阻塞项**：无。

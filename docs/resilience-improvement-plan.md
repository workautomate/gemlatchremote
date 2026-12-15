# GemLatchRemote 故障稳定性与 Windows 宿主机改进方案

> 制定日期：2026-12-15  
> 依据：结合全链路故障分析与 [GitHub 同类项目调研与稳定性复盘](./github-ecosystem-research.md)，面向“阶段一 Windows 本地 PC + `cloudflared` 宿主机、阶段二 2核 16G ARM64 Ubuntu 无桌面云主机”的演进路线制定。

## 1. 现状诊断与核心风险点

在现有远程 Broker 架构（`POST /broker/v1/sessions` 获取会话 → `GET /broker/v1/sessions/{id}/probe` 轮询 → `DELETE /broker/v1/sessions/{id}` 释放）基础上，跨公网与长期运行场景下仍存在以下 5 类高发稳定性缺口：

1. **跨网瞬时抖动容忍度不足**：客户端 `probe` 仅对 `Io`/`Timeout` 重试 2 次（固定 250ms/500ms，无抖动），不重试 `cloudflared`/`Caddy` 常见的 `502/503/504/520..524` 瞬时网关错误；`prepare_delegate` 的初始 `health` 探活更是零重试；远端 watchdog 循环中只要单次 `probe` 失败就会直接中止整个长任务。
2. **Broker 会话初始化缺少发送前门控回读与新标签页容错重试**：`setup_session_on_tab` 缺少本地模式已有的 `probe_unblocked_page` 发送前回读校验；全新标签页在页面水合/发送阶段若遇网络闪断，直接返回 `502`，未关闭坏标签页重试。
3. **Gemini Web 静默发送失败与生成停滞缺乏细粒度识别**：`PageProbe` 未捕获 Gemini Web 的可见错误横幅（如 `Something went wrong` / `出了点问题` / `network error`）；若消息发送后迟迟未触发生成，或生成中途彻底卡死，客户端会干等完整总超时（最长 600s）。
4. **缺少 Readiness 端点**：仅靠 `/broker/v1/health` 恒返 `200`，看门狗或反向代理无法直接通过 HTTP 状态码判断 Chrome CDP 是否就绪。
5. **Windows 宿主机脚本体系不完整**：现有 `scripts/start-chrome.ps1` 缺少防后台节流参数、缺少仅限专用 Profile 的僵尸进程/锁文件清理、缺少登录态自动轮询；缺少 `start-broker.ps1`、自愈看门狗 `watch-gemlatch.ps1` 以及开机自启脚本 `install-windows-task.ps1`。

## 2. 具体改进实施清单

### A. Rust 代码侧（零新增 Crate，保持 `Cargo.toml` / `Cargo.lock` 不变）

| 模块 | 文件 | 改动内容 |
| :--- | :--- | :--- |
| DOM 异常识别 | `src/gemini_dom.rs` | `PageProbe` 新增向后兼容字段 `transient_error: Option<String>`（`#[serde(default)]`），在 `probe_page_inner` 中检测非对话区可见错误横幅（英文/中文常见网络与服务错误） |
| 退避抖动与就绪探针 | `src/broker/client.rs` | 新增 `BrokerClientError::is_retryable()`（覆盖 `Io`、`Timeout` 及 `502/503/504/520..524`）、`retry_backoff_with_jitter(attempt, base_ms, cap_ms)`（指数退避 + ±30% 随机抖动）、以及 `BrokerClient::ready()`（调用 `GET /broker/v1/ready`） |
| Broker 就绪检查、门控回读与新标签重试 | `src/broker/server.rs` | 1) 新增 `GET /broker/v1/ready`（CDP 可达返 `200`，不可达返 `503`）；<br>2) `setup_session_on_tab` 增加发送前 `probe_unblocked_page` UI 模式与模型回读校验；<br>3) `handle_acquire_session` 对非 `continue_chat` 的全新标签页，在发送前遇瞬时错误时由 `TabGuard` 清理旧标签、退避抖动后自动换新标签页重试 1 次 |
| 客户端抖动容忍 | `src/delegate/browser_backend.rs` | `probe` 升级为最多 4 次带抖动指数退避重试（支持 `502/503/504/520..524`）；`nudge`、`report_rate_limit`、`release` 补充瞬时错误重试 |
| 远端 Watchdog 容错状态机 | `src/delegate/watchdog.rs` | 1) `prepare_delegate` 的 Broker `health` 探活增加最多 3 次带抖动重试；<br>2) `acquire_remote` 外层超时增加缓冲余量（`DEFAULT_QUEUE_WAIT_SEC + 90s`），避免与 Broker 内部超时等值竞争；<br>3) 远端循环容忍连续最多 3 次瞬时 `probe` 失败（总恢复窗口约 20–30s）才中止任务；<br>4) 引入**首动超时**（`GEMLATCH_FIRST_ACTIVITY_TIMEOUT_SEC`，默认 45s）与**停滞超时**（`GEMLATCH_STALL_TIMEOUT_SEC`，默认 120s）：若发送后迟迟未启动或出现可见 `transient_error` 且无回复，自动执行 1 次恢复性 `nudge` 补发；若生成中途出现错误横幅且停滞，快速中止并回报清晰原因 |

### B. Windows 宿主机脚本体系（`scripts/`，兼容 PowerShell 5.1 / 7）

1. **`scripts/start-chrome.ps1`**（增强）
   - 显式绑定 `--remote-debugging-address=127.0.0.1`；
   - 增加防后台节流参数：`--no-first-run`、`--no-default-browser-check`、`--disable-background-timer-throttling`、`--disable-renderer-backgrounding`、`--disable-backgrounding-occluded-windows`、`--disable-features=CalculateNativeWinOcclusion`；
   - 启动前若 CDP 不可达，通过 `Win32_Process` **仅匹配带专用 `-ProfileDir` 命令行参数的 `chrome.exe`** 清理僵尸进程（绝不误杀用户日常 Chrome），并清理残留 `SingletonLock` / `SingletonCookie` / `SingletonSocket` / `Lockfile`；
   - 增加 `-WaitForLogin` + `-LoginTimeoutSec`（默认 300s），每秒轮询 CDP 标签页状态，检测到进入已登录的 `gemini.google.com/app` 后立即返回就绪。
2. **`scripts/start-broker.ps1`**（新增）
   - 自动定位 `gemlatch.exe`，支持参数与环境变量配置，启动前探测 CDP 可达性（可选 `-AutoStartChrome` 自动拉起 Chrome），默认监听 `127.0.0.1:3007`。
3. **`scripts/watch-gemlatch.ps1`**（新增）
   - 统一看门狗，周期性守护 **Chrome CDP**、**GemLatch Broker** 以及可选的 **`cloudflared` Tunnel**；
   - 探活结合 `/broker/v1/health` 与 `/broker/v1/ready`：连续失败达到阈值（默认 3 次）才触发重启，且在重启 Chrome 前检查活跃会话数避免误杀正在运行的任务；
   - 重启采用指数退避 + 随机抖动（5s → 10s → 20s → 上限 60s），内置重启风暴熔断（10 分钟内超过 5 次进入 180s 冷却并支持可选 Webhook 告警）；
   - 日志写入 `%LOCALAPPDATA%\gemlatch\logs\watchdog.log` 并按 10MB 自动轮转（保留 5 份）。
4. **`scripts/install-windows-task.ps1`**（新增）
   - 一键注册或卸载（`-Uninstall`）Windows 计划任务，登录时后台静默运行 `watch-gemlatch.ps1`，并显式关闭计划任务默认的 3 天运行上限与电池供电限制。

## 3. 阶段二平滑演进规划（2核 16G ARM64 Ubuntu 无桌面云主机）

- **浏览器**：直接安装 Google 官方 Linux ARM64 稳定版 Chrome（`google-chrome-stable_current_arm64.deb`），避免 Ubuntu Snap 版 Chromium 权限与登录问题。
- **无桌面运行**：采用轻量 `Xvfb :99` 虚拟帧缓冲跑有头 Chrome + 持久化 `--user-data-dir`；仅首次登录或会话失效时通过本机回环 `x11vnc -localhost` + SSH 隧道人工完成认证。
- **二进制与反代**：在 2C16G ARM 主机本地编译或后续在 CI 补齐 `linux-aarch64` 构建；使用同一固定域名与 `broker_token` 切换 `cloudflared` 或 `Caddy` 指向，实现客户端零改动迁移。

## 4. 验证标准

- Rust 单元测试覆盖：`is_retryable`、`retry_backoff_with_jitter`、`/broker/v1/ready`（CDP 不可达返回 `503`）、`PageProbe.transient_error` 默认反序列化兼容性。
- PowerShell 脚本语法检查与参数完整性核对。
- GitHub Actions CI 全量 11 个任务（`fmt & clippy`、`MSRV 1.96`、`Dependency policy`、`JavaScript fixtures`、Ubuntu/macOS/Windows `cargo test` 及三平台二进制构建）全绿通过。

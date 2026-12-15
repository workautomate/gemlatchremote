# GitHub 同类项目调研与稳定性复盘

> 调研日期：2026-12-15  
> 目标：梳理 GitHub 上基于真实浏览器 / CDP 或 WebAPI 驱动 Gemini Web 的代表性项目与生产故障复盘，提炼可直接用于 `gemlatchremote` 的容错、重试、探活与 Windows/Linux 宿主机运维实践。

## 1. 代表性项目与故障案例对比

| 项目 / Issue | 技术路线 | 核心亮点 | 对 `gemlatchremote` 的启发 |
| :--- | :--- | :--- | :--- |
| [doggy8088/ask-bridge](https://github.com/doggy8088/ask-bridge) | 真实 Chrome + CDP（支持 Gemini / ChatGPT / Claude） | `login` 命令每秒自动轮询登录态；目标模型标签不可用时在发送前中止并列出可用选项；默认超时提升至 300s | Windows 启动脚本增加自动登录态轮询；Broker 侧在发送前严格校验模型选定结果 |
| [Zahed316/google-gemini-cli](https://github.com/Zahed316/google-gemini-cli) | 真实 Chrome + CDP（Gemini 专用） | 支持 `Xvfb` 虚拟显示与 `--headless=new` 双模式；遇 Google 验证时支持暂停等待人工过审；支持多 Profile 发现与 `--status --json` 自检 | 无桌面 ARM64 Ubuntu 规划优先采用 `Xvfb` 虚拟显示跑有头 Chrome，而非纯 headless |
| [ferrianes/gemini-mcp](https://github.com/ferrianes/gemini-mcp) | Brave / Chrome 独立 Profile + CDP | 强制隔离独立 Profile；自动探测已有 CDP 实例，无桌面 Linux 回退 `xvfb-run`；提供 `gemini_status` 与 `gemini_usage` 额度自检 | 坚持专用 `--user-data-dir` 隔离，看门狗精准识别专用进程避免误杀日常浏览器 |
| [Amm1rr/WebAI-to-API](https://github.com/amm1rr/webai-to-api) | Playwright / WebAPI 双后端 | 明确区分 `/health`（Liveness 存活）与 `/ready`（Readiness 就绪）以及 `/v1/auth/status`、`/v1/runtime/status`；提供 Windows PowerShell / Linux 安装与更新封装 | Broker 拆分 `/broker/v1/health` 与 `/broker/v1/ready`（CDP 不可达返回 `503`），方便看门狗与反代精准决策 |
| [Sophomoresty/gemini-search-mcp](https://github.com/Sophomoresty/gemini-search-mcp) & [minanagehsalalma/gemini-web-mcp](https://github.com/minanagehsalalma/gemini-web-mcp) | 混合直连（CycleTLS / 浏览器内 `fetch`）+ CDP 两阶段 Profile | 实测验证两阶段持久化 Profile（可见窗口完成首次登录/过 CAPTCHA → 复用持久化目录）比纯无头可靠得多，纯 headless 易触发 `/sorry/` | 坚持“首次人工可见登录 + 持久化 Profile 复用”；不引入脆弱的逆向 Cookie 直连通道 |
| [OpenClaw #136769](https://github.com/openclaw/openclaw/issues/136769) | 生产级浏览器代理 Bug 复盘 | 揭示**内外层等值超时竞争**：当外层客户端/代理超时与内层浏览器超时相等时，合法的慢响应会被外层吞掉并报成笼统超时 | 客户端 `acquire` / `probe` 超时必须比 Broker 内部等待超时多留明确缓冲余量 |
| [OmniRoute #16935](https://github.com/cheaper-inference/OmniRoute/issues/16935) | 生产级 Gemini Web 故障复盘 | 暴露四大高频坑：1) 深度思考模型实测耗时 131s+ 被 30s 截断；2) 选模型未做回读校验导致静默降级；3) 新调用错误关闭仍在活跃租约中的浏览器 | Broker 侧补齐发送前 UI 模式与模型回读校验；看门狗重启 Chrome 前感知 Broker 活跃会话租约 |

## 2. 最值得吸收的 6 条工程原则

1. **存活探针（Liveness）与就绪探针（Readiness）分离**  
   `/broker/v1/health` 返回 Broker 进程健康状态及活跃会话、队列深度与冷却表；新增 `/broker/v1/ready`，当本机 Chrome CDP 不可达时返回 `HTTP 503`，使 Windows 看门狗和 Caddy/运维脚本能一眼区分“Broker 挂了”还是“Chrome 挂了”。
2. **内外层超时错位（禁止等值超时）**  
   外层客户端调用 `acquire_session` 的超时必须严格大于 Broker 内部的 `queue_wait_sec` + 页面初始化 + 首次重试预算，防止出现 OpenClaw #136769 式的边界误杀。
3. **发送前严格校验模型与模式门控**  
   `gemlatch` 本地模式在选完 `--ui-mode` / `--web-model` 后会再次 `probe_unblocked_page` 确认生效，而远程 Broker 模式此前遗漏了这一步。补齐发送前回读校验，避免 OmniRoute #16935 式的“选了 Pro 却静默发给默认模型”。
4. **首动超时 + 停滞检测 + 页面错误横幅识别**  
   针对 Gemini Web 偶尔静默吞消息或生成中途卡死，不能只靠单一总超时（300s–600s）干等。需要在 DOM 探测中捕获可见错误提示横幅，并区分“发送后迟迟未启动（可安全补发一次）”与“已开始生成但长时间无进展（停滞告警/快速中止）”。
5. **跨网抖动退避重试 + 随机抖动（Full/Equal Jitter）**  
   穿过 `cloudflared` 或家庭宽带时，偶发 `502/503/504/520..524`、TLS 闪断或短时丢包属于常态。客户端对幂等探活（`health`、`probe`、`release`）和 Broker 对全新标签页的发送前瞬时故障应做带随机抖动的指数退避重试，避免瞬时抖动直接打断正在执行的长任务。
6. **活跃租约感知的宿主机看门狗 + 防后台节流**  
   Windows 下 Chrome 最小化或被遮挡后默认会节流后台标签页 JS 定时器，容易引发 CDP 轮询假超时；同时看门狗在重启 Chrome 时必须只匹配专用 `--user-data-dir` 进程树、要求连续多次探活失败、并参考 Broker 活跃会话状态，避免误杀日常 Chrome 或正在生成中的任务。

## 3. 明确不照搬的方向

- **逆向 Cookie / CycleTLS 无浏览器直连**（如 `gemini-web-mcp` 第一通道、`WebAI-to-API` 的 WebAPI 后端）：虽然省内存，但强依赖 Google 私有接口结构与 `__Secure-1PSIDTS` 刷新逻辑，风控与维护成本高。`gemlatchremote` 坚持真实 Chrome + CDP 路线，并保持零新增 Rust crate 依赖，便于后续与上游 `DicSeek/gemlatch` 持续同步。

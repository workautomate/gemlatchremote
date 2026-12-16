# GemLatch 服务端（Chrome 宿主机 / Broker）AI Agent 操作手册

> **文档定位**：本文档面向 AI Agent（Claude Code、Cursor、Antigravity、自定义自动化 Agent）及 Skill 编写者。它完整列出 **Chrome 宿主机侧** 的全部二进制参数、PowerShell/Bash 脚本参数、环境变量、`/broker/v1/*` HTTP 协议契约、反代规则、结构化日志系统与故障排查矩阵，确保 AI 仅凭本文档即可编写完整的运维 Skill 或调用手册，无需猜测任何参数或路径。

---

## 1. 架构角色与安全红线

### 1.1 职责边界

服务端（Chrome 宿主机）是专用于托管个人 Google 登录态 Chrome 与远程 CDP Broker 的常驻机器（Windows 10/11 桌面机或 Linux 主机）：

```text
开发机 (Windows/Linux/WSL，纯内网，无需公网隧道)
   │  HTTPS / WSS (cloudflared / Caddy) 或 LAN HTTP (CIDR 白名单)
   ▼
[反向代理: cloudflared / Caddy]  ── 放行 /broker/v1/* 与 /mcp/*，其余 404
   │  127.0.0.1:3007 (双密钥隔离：broker.token 管控制面 + hub-mcp.key 管 /mcp/*)
   ▼
[gemlatch broker]                ── 全局 FIFO 槽位 / AgentRegistry 反向隧道 / 模型冷却 / TTL 回收
   │  127.0.0.1:<cdp_port> (默认 9222，强制回环)
   ▼
[独立 --user-data-dir Chrome]    ── 支持多 Profile 扫描选择，保持登录 https://gemini.google.com/app
```

- **Broker 绝不接触开发机源码**：源码读取、修改、Git Worktree 隔离均发生在开发机本地的 `gemlatch` MCP 网关中；Broker 只负责向 Gemini Web 注入触发词、轮询状态、提取 Deep Research/生图结果。
- **强制回环 CDP**：Broker 与 Chrome 的 CDP 通信硬编码为 `127.0.0.1:<cdp_port>`，禁止向局域网或公网暴露 Chrome 调试端口。
- **人机协作红线**：Chrome 仅运行个人账号；遇到 Google 登录失效、CAPTCHA 验证码或 Gemini Web Allow/Deny 审批卡时，Broker 必须原样返回 `blocked` 状态并可选触发 Webhook，**严禁**尝试自动绕过登录或验证码。

---

## 2. 环境准备与关键文件路径

### 2.1 必备程序

| 组件 | 作用 | 获取方式 |
|---|---|---|
| `gemlatch.exe` / `gemlatch` | 远程 Chrome Broker 服务（单二进制，内置 `rustls` HTTP/2，零运行时依赖） | [GitHub Releases](https://github.com/workautomate/gemlatchremote/releases/latest)（`windows-x86_64` / `linux-x86_64` / `linux-aarch64` / `macos-aarch64`）或 `cargo build --release --locked`（Rust 1.96+） |
| Google Chrome / Chromium | 承载 Gemini Web 会话 | 官方安装包（宿主机使用独立 `--user-data-dir`，不与日常浏览器冲突） |
| `cloudflared`（可选，公网推荐） | 零公网 IP 暴露 HTTPS 入口 | Cloudflare 官方下载 |
| `Caddy`（可选，自建域名） | 自动 TLS 反向代理 | Caddy 官方下载 |

### 2.2 默认关键路径（Windows vs. Linux/macOS）

| 用途 | Windows 默认路径 | Linux / macOS 默认路径 | 权限/安全说明 |
|---|---|---|---|
| 独立 Chrome Profile | `%LOCALAPPDATA%\gemlatch-chrome-profile` | `$HOME/.gemlatch-chrome-profile` | 含 Google Cookie，严禁提交到 Git 或对外共享 |
| Broker Bearer Token | `<repo>\.runtime\broker.token` | `<repo>/.runtime/broker.token` | 首次启动自动生成 43 字符 256-bit URL-safe Base64；Unix `0600` |
| Reverse MCP Hub Key | `<repo>\.runtime\hub-mcp.key` | `<repo>/.runtime/hub-mcp.key` | 独立 43 字符 256-bit 密钥，仅用于 Gemini Web 回调 `/mcp/<hub_key>`（与 `broker.token` 双密钥隔离）；Unix `0600` |
| Broker 状态目录 | `<repo>\.runtime\broker` | `<repo>/.runtime/broker` | 存放 `cooldowns.json` 与临时附件目录 `attachments/<session_id>/`（Drop 自动删除） |
| Watchdog 与 Broker 日志目录 | `%LOCALAPPDATA%\gemlatch\logs\` | 自定义 `--log-file` 路径 | 包含 `watchdog.log`、`broker.log`（自动轮转 `.1`..`.5`）、`cloudflared-*.log` |
| 自定义 DOM 选择器（可选） | 任意 TOML 路径（`--selectors`） | 任意 TOML 路径（`--selectors`） | 覆盖内置 Gemini Web DOM 选择器，应对前端改版 |

---

## 3. `gemlatch broker` 完整 CLI 参考

> **可视化配置中心（推荐人类操作）**：在 Windows 或 Linux 宿主机上可直接运行 `gemlatch setup`（仅监听 `127.0.0.1:3008`），在浏览器中一键检测本机 Chrome / `cloudflared`、扫描并选择独立 `--user-data-dir` 下的 Chrome Profile（`POST /api/chrome-profiles`）、拉起调试浏览器验证 Gemini 登录、自定义 CDP 端口、配置 Cloudflare Tunnel（Dashboard Token / Named Tunnel `config.yml` / Quick Tunnel）与 Access Service Token、展示 Reverse MCP Hub 唯一 `@gemlatch` 公网 URL、导出 `broker.toml` 与服务脚本，并输出开发机单行配对命令（`gemlatch config import <gemlatch1:...>`）。

### 3.1 命令原型

```bash
gemlatch [全局日志参数] broker [Broker 专属参数]
```

### 3.2 Broker 专属参数表

| 参数 | 类型 | 默认值 | 对应环境变量 | 说明与约束 |
|---|---|---|---|---|
| `--config <PATH>` | `Option<PathBuf>` | 无 | `GEMLATCH_BROKER_CONFIG` | 声明式 `broker.toml` 配置文件路径（优先级：`CLI 参数 > 环境变量 > broker.toml > 内置默认值`）。推荐通过 `gemlatch setup` 自动生成，脚本层可通过 `-ConfigFile` / `BROKER_CONFIG` 透传。 |
| `--bind <IP:PORT>` | `SocketAddr` | `127.0.0.1:3007` | — | 监听地址。仅配合本机 `cloudflared`/`Caddy` 时保持 `127.0.0.1:3007`；若需局域网直连 + 本机隧道双活，设为 `0.0.0.0:3007` 并**务必**搭配 `--allow-cidrs`。 |
| `--allow-cidrs <CIDR,...>` | `Vec<String>`（逗号分隔或重复） | 空（不限直连 IP） | `GEMLATCH_BROKER_ALLOW_CIDRS` | 非回环直连白名单，如 `192.168.0.0/16,10.0.0.0/8`。回环地址（`127.0.0.1`/`::1`）始终放行。 |
| `--cdp-port <PORT>` | `u16` | `9222` | — | 本机 Chrome CDP 调试端口（仅连接 `127.0.0.1:<PORT>`）。若 9222 被其他工具占用，可改为任意未占用端口（如 `9333`），需与 Chrome 启动参数一致。 |
| `--token-file <PATH>` | `PathBuf` | `.runtime/broker.token` | — | 43 字符 256-bit Bearer Token 文件路径（用于 `/broker/v1/*` 与 `/broker/v1/agent-ws`）。不存在时原子创建（Unix `0600`）。 |
| `--hub-mcp-key-file <PATH>` | `PathBuf` | `.runtime/hub-mcp.key` | — | Reverse MCP Hub 独立 43 字符 256-bit 密钥路径（仅用于 Gemini Web 回调 `/mcp/{hub_key}` 与 `/mcp/by-client/{id}/{hub_key}`）。不存在时原子创建（Unix `0600`）。 |
| `--state-dir <PATH>` | `PathBuf` | `.runtime/broker` | — | 持久化跨机模型冷却表（`cooldowns.json`）及临时附件暂存目录（Unix `0700`）。 |
| `--selectors <PATH>` | `Option<PathBuf>` | 无（使用内置） | — | 可选 TOML 文件，覆盖内置 Gemini Web DOM 选择器。 |
| `--max-concurrency <N>` | `usize` | `1` | — | 最大并发浏览器会话槽位数（下限 1）。超出时新请求进入全局 FIFO 队列等待，超时返回 `409 Conflict`。 |
| `--default-ttl-sec <SEC>` | `u64` | `600` | — | 默认会话租约 TTL（秒）。开发机每次 `/probe` 会自动续租；若开发机崩溃失联，后台 Reaper 每 `10s` 扫描并自动回收孤立会话及标签页。 |
| `--notify-webhook <URL>` | `Option<String>` | 无 | — | 遇到人工介入事件（登录失效/CAPTCHA/审批卡/限流）时 POST JSON 告警的 `http://` 或 `https://` URL（禁止含控制字符，自动按 `session_id:kind` 去重）。 |
| `--novnc-url <URL>` | `Option<String>` | 无 | — | 附带在 `blocked` 响应与 Webhook 告警中的远程桌面链接（如 noVNC / RustDesk / RDP 提示），方便人工快速介入。 |

### 3.3 全局结构化日志参数（适用于 `broker` 及所有子命令）

| 参数 | 类型 | 默认值 | 环境变量 | `config.toml` 字段 | 说明 |
|---|---|---|---|---|---|
| `--log-level <LEVEL>` | `off\|error\|warn\|info\|debug\|trace` | `broker` 与 MCP 网关默认 `info`；短命令默认 `warn` | `GEMLATCH_LOG` | `log_level` | 日志级别。排查网络/鉴权/API 问题用 `debug`；排查每条 CDP WebSocket 指令耗时用 `trace`。 |
| `--log-file <PATH>` | `PathBuf` | 无（仅输出到 stderr） | `GEMLATCH_LOG_FILE` | `log_file` | 同步写入带大小轮转的日志文件（Unix `0600`），支持 `~/` 展开。 |
| `--log-max-mb <MB>` | `u64` | `10` | `GEMLATCH_LOG_MAX_MB` | `log_max_mb` | 单文件轮转阈值（MiB），保留 5 份历史文件（`.1`..`.5`）。设为 `0` 禁用轮转。 |

> **优先级规则**：`CLI 参数 > 环境变量 > config.toml > 内置默认值`。

### 3.4 `gemlatch chrome` 子命令（专用 `--user-data-dir` 多 Profile 发现与启动，`v0.8.1+`）

当专用 `--user-data-dir` 内登录了多个 Chrome Profile（如 `Default`、`Profile 1`、`Profile 2`）时，可直接用跨平台子命令扫描并选定启动目标：

```bash
# 列出专用目录下的全部 Chrome Profile（支持 text 表格与 json 机器可读输出）
gemlatch chrome profiles [--profile-dir <DIR>] [--format text|json]

# 按指定或交互式选择的 Profile 启动回环 CDP Chrome（自动传入 --profile-directory=<NAME>）
gemlatch chrome start [--cdp-port 9222] [--profile-dir <DIR>] [--profile <NAME>] [--pick] [--no-prompt] [--url <URL>] [--chrome-path <PATH>]
```

- **发现逻辑**：优先解析 `<profile-dir>/Local State` 的 `profile.info_cache` 与 `profile.last_used`（提取目录名、显示名称、Google 邮箱与上次使用标记），缺失或无法解析时自动回退扫描目录内的 `Default`、`Profile *` 及包含 `Preferences` 的子目录。
- **交互规则**：未传 `--profile` 且在交互终端（TTY）中发现 ≥2 个 Profile（或显式传 `--pick`）时，弹出编号列表供人工选择；传入 `--no-prompt` 或非交互环境下自动回退 `last_used` / `Default`；传入不存在的 `--profile` 时直接 fail-closed 报错并列出可用项。

---

## 4. 宿主机运维脚本全参数手册

### 4.1 Windows：`scripts/start-chrome.ps1`（PowerShell 5.1+）

启动独立 Profile、内置防 Windows 后台节流参数（`--disable-background-timer-throttling`、`--disable-renderer-backgrounding`、`--disable-backgrounding-occluded-windows`、`--disable-features=CalculateNativeWinOcclusion`）的回环 CDP Chrome。

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `-CdpPort` | `int` | `9222` | 监听的回环 CDP 端口（`127.0.0.1:<CdpPort>`） |
| `-ProfileDir` | `string` | `%LOCALAPPDATA%\gemlatch-chrome-profile` | 独立 Chrome `--user-data-dir` 目录 |
| `-ProfileName` | `string` | `''`（自动） | 指定 `--profile-directory`（如 `Default`、`Profile 1`）；非空时直接启动该 Profile，不弹交互菜单 |
| `-ListProfiles` | `switch` | `$false` | 仅扫描并列出 `-ProfileDir` 下的全部 Chrome Profile（名称、邮箱、上次使用标记）后退出 |
| `-PickProfile` | `switch` | `$false` | 强制在终端交互式编号选择 Profile（即使只有 1 个） |
| `-NonInteractive` | `switch` | `$false` | 禁用交互式提示（用于计划任务或看门狗无人值守场景，未传 `-ProfileName` 时自动使用上次使用或 `Default`） |
| `-Url` | `string` | `https://gemini.google.com/app` | 启动后自动打开的初始页面 |
| `-ChromePath` | `string` | 自动探测 | 手动指定 `chrome.exe` 完整路径（默认自动依次查找 `ProgramFiles`、`ProgramFiles(x86)`、`LOCALAPPDATA`） |
| `-ForceRestart` | `switch` | `$false` | 即使 CDP 已就绪也先精准清理该 Profile 下的旧 Chrome 进程后重启 |
| `-NoCleanupZombies` | `switch` | `$false` | 跳过启动前的精准僵尸进程与 `SingletonLock` 清理 |
| `-WaitForLogin` | `switch` | `$false` | 阻塞轮询 `/json/list`，直到检测到已登录 `gemini.google.com/app`（非 `accounts.google.com`）后返回 |
| `-LoginTimeoutSec` | `int` | `300` | `-WaitForLogin` 的最长等待秒数 |
| `-ReadyTimeoutSec` | `int` | `15` | 等待 Chrome CDP `/json/version` 就绪的超时秒数 |

### 4.2 Windows：`scripts/start-broker.ps1`（PowerShell 5.1+）

前台启动 `gemlatch.exe broker`，适合调试或单进程运行。

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `-BindAddr` | `string` | `127.0.0.1:3007` | 透传给 `--bind` |
| `-AllowCidrs` | `string` | `''` | 透传给 `--allow-cidrs`（逗号分隔） |
| `-CdpPort` | `int` | `9222` | 透传给 `--cdp-port` |
| `-TokenFile` | `string` | `<repo>\.runtime\broker.token` | 透传给 `--token-file` |
| `-StateDir` | `string` | `<repo>\.runtime\broker` | 透传给 `--state-dir` |
| `-MaxConcurrency` | `int` | `1` | 透传给 `--max-concurrency` |
| `-DefaultTtlSec` | `int` | `600` | 透传给 `--default-ttl-sec` |
| `-SelectorsFile` | `string` | `''` | 透传给 `--selectors` |
| `-NotifyWebhook` | `string` | `''` | 透传给 `--notify-webhook` |
| `-NovncUrl` | `string` | `''` | 透传给 `--novnc-url` |
| `-GemlatchBin` | `string` | 自动探测 | 指定 `gemlatch.exe` 路径（依次查 `PATH`、仓库根目录、`target\release\`） |
| `-LogLevel` | `string` | `'info'` | 透传给 `--log-level`（排查时改为 `'debug'` 或 `'trace'`） |
| `-LogFile` | `string` | `''` | 非空时透传给 `--log-file` 与 `--log-max-mb` |
| `-LogMaxMB` | `int` | `10` | 透传给 `--log-max-mb` |
| `-AutoStartChrome` | `switch` | `$false` | 检测到 CDP 不可达时自动调用 `start-chrome.ps1` |
| `-ProfileDir` | `string` | `%LOCALAPPDATA%\gemlatch-chrome-profile` | 与 `-AutoStartChrome` 联用时传给 `start-chrome.ps1` |
| `-ProfileName` | `string` | `''` | 与 `-AutoStartChrome` 联用时透传给 `start-chrome.ps1 -ProfileName` |
| `-ConfigFile` | `string` | `''` | 透传给 `gemlatch broker --config <broker.toml>` |

### 4.3 Windows：`scripts/watch-gemlatch.ps1`（生产推荐统一看门狗）

同时守护 **Chrome CDP + `gemlatch.exe broker` + 可选 `cloudflared`**，具备连续失败阈值、活跃租约感知（有任务执行时不误杀 Chrome）、指数退避抖动重启、重启风暴熔断及全组件日志轮转。

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `-BindAddr` | `string` | `127.0.0.1:3007` | Broker 监听地址 |
| `-AllowCidrs` | `string` | `''` | Broker 局域网直连 CIDR 白名单 |
| `-CdpPort` | `int` | `9222` | Chrome CDP 端口 |
| `-ProfileDir` | `string` | `%LOCALAPPDATA%\gemlatch-chrome-profile` | Chrome 独立 Profile 目录 |
| `-ProfileName` | `string` | `''` | 指定 Chrome `--profile-directory`，拉起 Chrome 时自动附加 `-NonInteractive` 防止后台阻塞 |
| `-TokenFile` | `string` | `<repo>\.runtime\broker.token` | Broker Token 路径 |
| `-StateDir` | `string` | `<repo>\.runtime\broker` | Broker 状态目录 |
| `-MaxConcurrency` | `int` | `1` | 最大并发会话数 |
| `-DefaultTtlSec` | `int` | `600` | 默认会话租约秒数 |
| `-GemlatchBin` | `string` | 自动探测 | `gemlatch.exe` 路径 |
| `-ChromePath` | `string` | 自动探测 | `chrome.exe` 路径 |
| `-NotifyWebhook` | `string` | `''` | 同时用于 Broker 人工告警与 Watchdog 熔断告警 |
| `-CloudflaredBin` | `string` | 自动探测 | `cloudflared.exe` 路径 |
| `-CloudflaredTunnelName` | `string` | `''` | 快捷参数，自动构造 `tunnel run <Name>` |
| `-CloudflaredArgs` | `string[]` | `@()` | 自定义 `cloudflared` 启动参数数组（优先于 `-CloudflaredTunnelName`） |
| `-CheckIntervalSec` | `int` | `15` | 健康巡检周期（秒） |
| `-FailThreshold` | `int` | `3` | 连续失败多少次后触发重启 |
| `-MaxRestartsPerWindow` | `int` | `5` | 滑动窗口内最大重启次数（触发风暴熔断） |
| `-RestartWindowSec` | `int` | `600` | 重启风暴滑动统计窗口（秒） |
| `-StormCooldownSec` | `int` | `180` | 触发熔断后的冷却休眠秒数 |
| `-LogDir` | `string` | `%LOCALAPPDATA%\gemlatch\logs` | 日志根目录（写入 `watchdog.log`、`broker.log`、`broker-stdout.log`、`broker-stderr.log`、`cloudflared-*.log`） |
| `-MaxLogMB` | `int` | `10` | `watchdog.log` 与 `broker.log` 的单文件轮转上限（MiB） |
| `-BrokerLogLevel` | `string` | `'info'` | 传给 `gemlatch.exe broker --log-level`（调试时可设为 `'debug'` 或 `'trace'`） |

### 4.4 Windows：`scripts/install-windows-task.ps1`（计划任务自启）

将 `watch-gemlatch.ps1` 注册为当前用户登录自动运行的隐藏计划任务，自动关闭 Windows 默认的 **3 天强制中止（`ExecutionTimeLimit = PT0S`）** 与 **电池供电暂停** 陷阱。

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `-TaskName` | `string` | `'GemLatchBrokerWatchdog'` | Windows 计划任务名称 |
| `-BindAddr` | `string` | `'127.0.0.1:3007'` | 转发给 `watch-gemlatch.ps1` |
| `-AllowCidrs` | `string` | `''` | 转发给 `watch-gemlatch.ps1` |
| `-CdpPort` | `int` | `9222` | 转发给 `watch-gemlatch.ps1` |
| `-ProfileDir` | `string` | `%LOCALAPPDATA%\gemlatch-chrome-profile` | 转发给 `watch-gemlatch.ps1` |
| `-ProfileName` | `string` | `''` | 转发给 `watch-gemlatch.ps1 -ProfileName` |
| `-GemlatchBin` | `string` | `''` | 转发给 `watch-gemlatch.ps1` |
| `-NotifyWebhook` | `string` | `''` | 转发给 `watch-gemlatch.ps1` |
| `-CloudflaredTunnelName` | `string` | `''` | 转发给 `watch-gemlatch.ps1` |
| `-BrokerLogLevel` | `string` | `'info'` | 转发给 `watch-gemlatch.ps1 -BrokerLogLevel` |
| `-Uninstall` | `switch` | `$false` | 停止并卸载该计划任务 |

### 4.5 Linux / macOS 脚本环境变量

- **`scripts/start-chrome.sh`**：支持环境变量 `CDP_PORT`（默认 `9222`）、`PROFILE_DIR`（默认 `$HOME/.gemlatch-chrome-profile`）、`PROFILE_NAME`（指定 `--profile-directory`）、`START_URL`（默认 `https://gemini.google.com/app`）、`CHROME_BIN`（自动探测）；并支持命令行选项 `--list-profiles`、`--pick`、`--profile <NAME>`、`--no-prompt`（发现多个 Profile 且在交互终端下默认提示选择）。
- **`scripts/start-broker.sh`**：`BROKER_CONFIG`（`--config`）、`BIND_ADDR`（`127.0.0.1:3007`）、`ALLOW_CIDRS`、`CDP_PORT`（`9222`）、`TOKEN_FILE`（`$REPO_ROOT/.runtime/broker.token`）、`HUB_MCP_KEY_FILE`（`$REPO_ROOT/.runtime/hub-mcp.key`）、`STATE_DIR`（`$REPO_ROOT/.runtime/broker`）、`MAX_CONCURRENCY`（`1`）、`DEFAULT_TTL_SEC`（`600`）、`NOTIFY_WEBHOOK`、`NOVNC_URL`、`SELECTORS_FILE`、`LOG_LEVEL`（`info`）、`LOG_FILE`、`LOG_MAX_MB`（`10`）、`GEMLATCH_BIN`。

---

## 5. 反向代理与网络拓扑配置

### 5.1 `cloudflared`（推荐：零公网 IP + HTTPS）

`~/.cloudflared/config.yml`（Windows：`%USERPROFILE%\.cloudflared\config.yml`）：

```yaml
tunnel: <YOUR_TUNNEL_ID>
credentials-file: C:\Users\<user>\.cloudflared\<YOUR_TUNNEL_ID>.json

ingress:
  - hostname: broker.example.com
    path: ^/broker/v1/.*$
    service: http://127.0.0.1:3007
  # 启用 Reverse MCP Hub（开发机 --connect-broker 免隧道）时同时放行 /mcp/*：
  - hostname: broker.example.com
    path: ^/mcp/.*$
    service: http://127.0.0.1:3007
  - service: http_status:404
```

### 5.2 `Caddy`（自建公网 HTTPS）

```caddyfile
broker.example.com {
    @allowed path /broker/v1/* /mcp/*
    handle @allowed {
        reverse_proxy 127.0.0.1:3007 {
            flush_interval -1
        }
    }
    handle {
        respond 404
    }
}
```

### 5.3 局域网直连 + Cloudflare 灾备双活（Windows 推荐）

当宿主机与主力开发机在同一局域网，且出差时仍需公网访问：

```powershell
.\scripts\watch-gemlatch.ps1 `
  -BindAddr "0.0.0.0:3007" `
  -AllowCidrs "192.168.0.0/16" `
  -CdpPort 9222 `
  -CloudflaredTunnelName "gemlatch-broker" `
  -BrokerLogLevel "info"
```

- 同局域网开发机直连 `http://<宿主机内网IP>:3007`（低延迟、大附件不走公网）。
- 本机 `cloudflared` 通过 `127.0.0.1:3007` 转发公网流量（回环始终放行，不受 `--allow-cidrs` 拦截）。

---

## 6. `/broker/v1/*` 完整 HTTP API 协议契约

所有端点均要求请求头 `Authorization: Bearer <43-char-token>`，响应均为 `application/json`。请求体硬上限 **32 MiB**（支持最多 **20 MiB** 原始附件 Base64 编码，最多 16 个附件）。

### 6.1 端点一览

| 方法与路径 | 用途 | 关键请求体 / Query | 关键响应字段 |
|---|---|---|---|
| `GET /broker/v1/health` | 进程存活与全局状态（始终 `200`） | 无 | `ok`, `version`, `cdp_port`, `cdp_reachable`, `max_concurrency`, `active_sessions[]`, `queue_depth`, `cooldowns`, `connected_agents[]` |
| `GET /broker/v1/ready` | 就绪探针（CDP 可达返回 `200`，不可达返回 `503`） | 无 | 同 `BrokerHealthResponse` |
| `POST /broker/v1/sessions` | 申请浏览器会话并发送首条 Prompt（含 FIFO 排队） | `AcquireSessionRequest`：`client_id`, `task_id`, `mention`, `trigger_text`, `continue_chat`, `chat_url`, `ui_mode`, `web_tool` (`deep_research`\|`create_image`), `web_model_candidates[]`, `attachments[{filename, content_base64}]`, `queue_wait_sec` (默认 120), `ttl_sec` (默认 600) | `session_id`, `target_id`, `chat_url`, `opened_new_tab`, `ui_mode`, `web_model`, `baseline_replies`, `blocked` |
| `GET /broker/v1/sessions/{id}/probe` | 轮询页面状态并自动续期租约 TTL | Query：`include_reply=true\|false`, `deep_research=true\|false` | `session_id`, `probe` (`PageProbe`), `last_reply`, `blocked` |
| `POST /broker/v1/sessions/{id}/nudge` | 向当前会话发送催促/补充指令 | `{"text": "..."}` | `{"ok": true}` |
| `POST /broker/v1/sessions/{id}/confirm-research` | 点击 Deep Research 的 `Start research` 按钮 | 无 | `{"clicked": true\|false}` |
| `GET /broker/v1/sessions/{id}/images` | 在 Chrome 会话内抓取生成图片字节（规避外链 403） | 无 | `{"session_id": "...", "images": [{mime_type, width, height, data_base64}]}` |
| `DELETE /broker/v1/sessions/{id}` | 释放会话槽位并可选关闭标签页 | Query：`close_tab=true\|false` | `{"released": true, "closed_tab": true\|false}` |
| `GET /broker/v1/cooldowns` | 查询全局跨机模型冷却表 | 无 | `{"cooldowns": {"ModelName": {"until_unix": ..., "reason": "..."}}}` |
| `POST /broker/v1/cooldowns` | 上报模型限流冷却 | `{"model": "...", "retry_after_sec": 300, "reason": "..."}` | 返回更新后的 `CooldownsResponse` |
| `POST /broker/v1/log-level` | 运行时免重启热切换 Broker 日志级别 | `{"level": "off\|error\|warn\|info\|debug\|trace"}` | `{"ok": true, "level": "..."}` |
| `GET /broker/v1/agent-ws` | Reverse MCP Hub 开发机出站全双工 WebSocket 隧道 | `Authorization: Bearer <broker.token>` + 首帧 JSON `hello` | `welcome` 控制帧 + Text 控制帧 / Binary 零 Base64 数据帧多路复用 |
| `ANY /mcp/{hub_key}` | Reverse MCP Hub 统一公网入口（Mode A：粘性会话 → 活跃槽位 → 单在线/默认机） | 路径携带独立 `.runtime/hub-mcp.key`（常量时间校验） | 透明转发开发机 Streamable HTTP JSON-RPC / SSE（含 `X-Accel-Buffering: no`） |
| `ANY /mcp/by-client/{client_id}/{hub_key}` | Reverse MCP Hub 显式设备路由入口（Mode B，多机并发零歧义） | 路径携带 `client_id` 与 `hub_key` | 定向转发至指定在线开发机 |

### 6.2 标准错误码与安全限流

错误响应体统一为：`{"error": "<code_str>", "message": "<detail>", "retry_after_sec": <optional_u64>}`。

| HTTP 状态码 | `error` 标识 | 触发条件与处理建议 |
|---|---|---|
| `401 Unauthorized` | `unauthorized` | 缺失或错误 Bearer Token。同一客户端 IP（优先读 `CF-Connecting-IP` / `X-Forwarded-For`）**60 秒内连续失败 10 次**将触发 300 秒封禁。 |
| `403 Forbidden` | `ip_not_allowed` | 非回环直连 IP 不在 `--allow-cidrs` 白名单内。 |
| `404 Not Found` | `session_not_found` | 会话已释放或因 TTL 超时被孤立回收器清理。 |
| `409 Conflict` | `queue_timeout` | 并发槽位已满且等待超过 `queue_wait_sec`。 |
| `413 Payload Too Large` | `attachment_too_large` | 附件总字节超过 20 MiB 或 HTTP 请求体超过 32 MiB。 |
| `429 Too Many Requests` | `too_many_auth_failures` | 客户端 IP 处于 300 秒鉴权防爆破封禁期（响应含 `retry_after_sec`）。 |
| `503 Service Unavailable` | `cdp_unreachable` | 宿主机 Chrome 未启动或 `--cdp-port` 端口不匹配。 |

### 6.3 Webhook 告警载荷格式

当 `--notify-webhook` 配置且触发 `blocked`（`approval_card` / `login` / `captcha` / `rate_limited`）时，Broker 异步 POST JSON：

```json
{
  "event": "gemlatch_broker_blocked",
  "session_id": "sess-...",
  "client_id": "dev-laptop",
  "mention": "gemlatch",
  "kind": "login",
  "reason": "Google login required",
  "novnc_url": "https://novnc.example.com",
  "retry_after_sec": null,
  "timestamp_unix": 1797347000
}
```

---

## 7. 结构化日志与故障排查矩阵

### 7.1 日志格式与脱敏保障

每条日志均为单行 UTF-8，格式严格为：

```text
[2026-12-15T07:15:22.418Z] [DEBUG] [gemlatch::broker::http] 192.168.1.50 POST /broker/v1/sessions -> 200 (1842 ms)
[2026-12-15T07:15:22.420Z] [TRACE] [gemlatch::cdp] -> #14 Runtime.evaluate
[2026-12-15T07:15:22.431Z] [TRACE] [gemlatch::cdp] <- #14 Runtime.evaluate ok (11ms)
```

- **自动脱敏**：`broker.token` 在启动时注册到全局日志脱敏表，且内建正则自动屏蔽 `Bearer <token>`、`/mcp/<key>` 及 `token=/secret=/password=` 键值对，**可安全打包发给 AI 分析**。
- **动态开启 Debug / Trace**（Windows）：
  - 前台调试：`.\scripts\start-broker.ps1 -CdpPort 9222 -LogLevel debug -LogFile "$env:LOCALAPPDATA\gemlatch\logs\broker.log"`
  - 看门狗常驻：`.\scripts\watch-gemlatch.ps1 -BrokerLogLevel debug ...`
  - 实时查看最新 100 行日志（PowerShell）：`Get-Content "$env:LOCALAPPDATA\gemlatch\logs\broker.log" -Tail 100 -Wait`

### 7.2 常见故障排查矩阵

| 现象 | 检查命令 / 日志目标 | 常见根因与修复 |
|---|---|---|
| `/broker/v1/ready` 返回 `503` | `Invoke-RestMethod http://127.0.0.1:9222/json/version`；查 `[gemlatch::broker]` | Chrome 未启动，或 Chrome 与 Broker 的 `--cdp-port` 不一致；运行 `.\scripts\start-chrome.ps1 -CdpPort <PORT> -WaitForLogin`。 |
| 开发机报 `401` 或 `429` | 查 `[gemlatch::broker::auth]` | Token 文件不一致或含多余空白；确认开发机 `broker.token` 与宿主机 `.runtime\broker.token` 完全一致；若触发 `429` 等待 300s 或重启 Broker。 |
| 局域网直连返回 `403 ip_not_allowed` | 查 `[gemlatch::broker::auth]` 中的 peer IP | 未将开发机所在内网网段加入 `--allow-cidrs`（例如 `-AllowCidrs "192.168.0.0/16"`）。 |
| Chrome 后台最小化后响应极慢或超时 | 检查 Chrome 启动命令行 | 未使用 `start-chrome.ps1` 启动，缺少 Windows 防后台节流参数；用 `start-chrome.ps1 -ForceRestart` 重启。 |
| `POST /sessions` 超时或 DOM 定位失败 | 开启 `--log-level trace`，查 `[gemlatch::cdp]` | Gemini Web 前端改版或登录态过期；人工检查宿主机 Chrome 页面，必要时通过 `--selectors` 提供更新后的 TOML 选择器。 |

---

## 8. AI Agent 编写宿主机 Skill 的建议规范

若 AI Agent 需要为宿主机生成自动化运维 Skill，应遵循以下模板约束：

1. **只读巡检优先**：先执行 `GET /broker/v1/health` 与 `GET /broker/v1/ready`，再读取 `%LOCALAPPDATA%\gemlatch\logs\watchdog.log` 与 `broker.log` 尾部 50 行，确认问题再执行重启。
2. **保护活跃租约**：重启 Chrome 或 Broker 前，必须检查 `health.active_sessions.length == 0`；若非空，提示用户等待任务完成或显式确认后再强制重启。
3. **凭据不落屏**：读取 `.runtime\broker.token` 仅用于构造 `Authorization` 头，严禁在聊天输出或工单中打印明文 Token。
4. **端口一致性校验**：当用户使用非 9222 端口（如 `9333`）时，确保 `start-chrome.ps1 -CdpPort`、`start-broker.ps1 -CdpPort`、`watch-gemlatch.ps1 -CdpPort`、`install-windows-task.ps1 -CdpPort` 四处参数完全一致。

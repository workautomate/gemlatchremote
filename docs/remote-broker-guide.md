# GemLatch 远程 Chrome Broker 使用说明（多开发机共享架构）

本文档介绍如何部署与使用 **GemLatch Remote Chrome Broker** 模式：将 Chrome 与 CDP 集中托管在一台专用服务器（Chrome Host）上，让任意数量的开发机（Windows / macOS / Linux / WSL / 远程开发机）在**不安装 Chrome** 的情况下，通过 AI Coding Agent（Claude Code / Cursor / Antigravity）向 Gemini Web 闭环派单。

---

## 1. 架构速览与安全边界

| 角色 | 运行位置 | 职责 | 安全红线 |
|---|---|---|---|
| **专用 Chrome 服务器（Chrome Host）** | 常驻 Linux 桌面 / Windows 主机（配 VNC/RDP 便于人工审批） | 运行已登录个人 Google 账号的 Chrome（`127.0.0.1:9222`）+ `gemlatch broker`（监听本机回环 `127.0.0.1:3007`）；负责全局 FIFO 槽位互斥、跨机模型冷却、临时附件中转与防爆破鉴权 | Chrome CDP **永不暴露到网络**；Broker 仅绑定 `127.0.0.1:3007` 经 `cloudflared` 或 `Caddy` 终结 HTTPS，且**不接触任何开发机代码或 Git 仓库** |
| **公网 HTTPS 反代入口** | **`cloudflared`（Cloudflare Tunnel）** 或 **`Caddy`** | ① 为专用 Chrome 服务器的 Broker（`127.0.0.1:3007`）提供 HTTPS 入口；② 将 Gemini Web 发出的官方 Streamable HTTP MCP 回调转发到对应开发机的 `3006` 端口 | Broker 仅放行 `/broker/v1/*`；MCP 入口仅放行 `/mcp/*`，禁止暴露 `/local/*`、`/health`、`/abort` |
| **开发机（Workstation A / B / N）** | 任意电脑（无需浏览器） | 运行本地 AI Coding Agent + 本地 `gemlatch --enable-delegate` 网关；执行 `gemlatch delegate --broker-url https://...` 派单、本地验收与 Worktree 隔离交付 | 所有源码读写、沙箱、密钥脱敏、子进程环境变量清洗、原子快照与回滚均在开发机本机完成 |

---

## 2. 前置条件

1. **Google 账号要求**：
   * 个人 Google 账号（非 Workspace 企业/教育账号），账号语言设为 **English (United States)**，并开启 **Gemini Apps Activity**。
   * 在专用 Chrome 服务器的调试 Chrome 中登录 Gemini Web，确认左侧 Preferences 下可见 `</> Developer Mode`。
2. **反代与 HTTPS 暴露方式（二选一：`cloudflared` 或 `Caddy`）**：
   * `gemlatch broker` 默认仅监听 `127.0.0.1:3007`，由同机 `cloudflared` 或 `Caddy` 负责终结 TLS/HTTPS 并转发到 `127.0.0.1:3007`。
   * 开发机端原生支持 `--broker-url https://...`（底层复用系统自带的 `curl` 完成 TLS 握手，Bearer Token 通过 `0600` 临时 `-K` 配置文件传递，绝不出现在命令行进程列表中）。
   * **禁止将 Broker 明文端口直接暴露到公网**；若 `--bind` 非回环地址，Broker 启动时会打印安全警告。
3. **获取预编译二进制**：
   * 从 GitHub Actions 构建产物直接下载三平台可执行文件（`windows-x86_64`、`linux-x86_64` 静态 musl、`macos-aarch64`）：
     ```bash
     gh run list -R workautomate/gemlatchremote --branch main --limit 3
     gh run download <RUN_ID> -R workautomate/gemlatchremote
     ```

---

## 3. 第一步：配置专用 Chrome 服务器（Chrome Host）

### 3.1 启动带本地回环 CDP 的 Chrome
Chrome 136+ 强制要求独立的 `--user-data-dir`，且仅绑定本机回环（默认即 `127.0.0.1`）：

* **Linux / macOS（推荐使用内置脚本）**：
  ```bash
  ./scripts/start-chrome.sh
  ```
  或手动运行：
  ```bash
  google-chrome \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port=9222 \
    --user-data-dir="$HOME/.gemlatch-chrome-profile" \
    "https://gemini.google.com/app"
  ```
* **Windows (PowerShell，推荐使用内置脚本体系)**：
  ```powershell
  # 1) 启动专用独立 Profile 的 Chrome（内置防后台节流、僵尸进程精准清理、每秒自动检测登录态）
  .\scripts\start-chrome.ps1 -WaitForLogin

  # 2) 单次前台启动 Broker（或直接用下方看门狗统一托管）
  .\scripts\start-broker.ps1 -AutoStartChrome

  # 3) 推荐：启动自愈看门狗（统一守护 Chrome CDP + Broker + 可选 cloudflared，带退避抖动与日志轮转）
  .\scripts\watch-gemlatch.ps1 -CloudflaredTunnelName "<你的Tunnel名>"

  # 4) 可选：注册 Windows 登录自启计划任务（自动解除默认 3 天中止与电池供电限制）
  .\scripts\install-windows-task.ps1 -CloudflaredTunnelName "<你的Tunnel名>"
  ```
  > 详细容错机制与同类项目对比参见 [故障稳定性与 Windows 宿主机改进方案](./resilience-improvement-plan.md) 与 [GitHub 同类项目调研](./github-ecosystem-research.md)。

首次启动后，在 Chrome 窗口内登录你的 Google 账号并确认进入英文界面的 Gemini Web。

### 3.2 启动 `gemlatch broker`
保持默认绑定 `127.0.0.1:3007`，由本机 `cloudflared` 或 `Caddy` 反代对外提供 HTTPS（Linux/macOS 可直接用 `./scripts/start-broker.sh`）：

```bash
./gemlatch broker \
  --bind 127.0.0.1:3007 \
  --cdp-port 9222 \
  --token-file ./.runtime/broker.token \
  --state-dir ./.runtime/broker \
  --max-concurrency 1 \
  --default-ttl-sec 600 \
  --novnc-url "https://<你的noVNC域名>/vnc.html" \
  --notify-webhook "https://<你的飞书/企业微信/钉钉Webhook>"
```

* 首次运行会自动生成 43 位（256-bit）随机 Bearer Token 并以 `0600` 权限写入 `./.runtime/broker.token`。
* 启动时会自动探测 `127.0.0.1:9222` 是否可达，并在日志中输出状态；若误绑定非回环地址或 Webhook URL 格式非法会立即告警。
* 内置防暴力破解保护：自动读取 `CF-Connecting-IP`（Cloudflared）或 `X-Forwarded-For`（Caddy）识别客户端真实 IP，60 秒内连续鉴权失败 10 次将临时封禁该 IP 5 分钟（返回 HTTP `429`）。
* 将 Token 安全分发给需要接入的开发机（保存为 `0600` 文件，不要写入公开仓库）。

#### Broker 启动参数速查

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--bind <IP:PORT>` | `127.0.0.1:3007` | 监听地址；仅走本机 `cloudflared`/`Caddy` 时保持 `127.0.0.1:3007`，如需同时开放局域网直连可设为 `0.0.0.0:3007` 并配合 `--allow-cidrs` |
| `--allow-cidrs <CIDRS>` | 空（不限） | 局域网直连来源网段白名单（逗号分隔，如 `192.168.0.0/16,10.0.0.0/8`，支持 `GEMLATCH_BROKER_ALLOW_CIDRS`）；本机回环 `127.0.0.1`/`::1` 始终放行以兼容同机反代，未命中网段的非回环直连返回 `403` |
| `--cdp-port <PORT>` | `9222` | 本机 Chrome 回环 CDP 端口 |
| `--token-file <PATH>` | `.runtime/broker.token` | 43 位 Bearer Token 文件路径（不存在时自动生成 `0600`） |
| `--state-dir <DIR>` | `.runtime/broker` | 存放跨机冷却表 `cooldowns.json` 与临时附件目录（`0700`） |
| `--selectors <PATH>` | 内置 | 可选自定义 Gemini Web DOM 选择器覆盖文件 |
| `--max-concurrency <N>` | `1` | 最大并发浏览器槽位数（建议保持 `1` 避免多标签页争抢焦点） |
| `--default-ttl-sec <SEC>` | `600` | 孤立会话超时自动回收时间（开发机每次 `/probe` 会自动续期） |
| `--novnc-url <URL>` | 无 | 可选远程桌面/noVNC 链接，人工审批阻塞时一并返回给开发机并写入报告 |
| `--notify-webhook <URL>` | 无 | 可选 HTTP/HTTPS POST JSON Webhook（原生支持 `https://` 飞书/企微/钉钉），检测到审批卡片/登录/CAPTCHA 时按会话去重推送告警 |

---

## 4. 第二步：配置 HTTPS 反代入口（`cloudflared` 或 `Caddy`）

Broker 服务端（`127.0.0.1:3007`）和开发机 MCP 网关（`127.0.0.1:3006`）均聚焦 **`cloudflared`** 或 **`Caddy`** 两种反代方案：

### 方案 A：`cloudflared`（Cloudflare Tunnel，免公网 IP / 免开防火墙端口）

1. **Chrome 服务器（暴露 Broker）**：
   在 Cloudflare Zero Trust Named Tunnel 的 `config.yml` 中将自定义域名指向本机回环 `127.0.0.1:3007`（或临时测试使用 `cloudflared tunnel --url http://127.0.0.1:3007`）：
   ```yaml
   tunnel: <TUNNEL_UUID>
   credentials-file: /etc/cloudflared/<TUNNEL_UUID>.json
   ingress:
     - hostname: broker.example.com
       path: ^/broker/v1/.*
       service: http://127.0.0.1:3007
     - service: http_status:404
   ```
   > 安全要点：仅放行 `^/broker/v1/.*`，Broker 侧会自动读取 `CF-Connecting-IP` 执行 IP 级防爆破封禁；可在 Cloudflare Access 中再叠加一层 Service Token 或 IP 白名单。

2. **开发机（暴露 MCP 回调入口）**：
   在开发机上运行 Named Tunnel（仅放行 `/mcp/*`）或临时隧道：
   ```bash
   cloudflared tunnel --url http://127.0.0.1:3006
   ```

### 方案 B：`Caddy`（自有公网域名 / VPS，自动申请并续期 HTTPS 证书）

1. **Chrome 服务器（暴露 Broker）**：
   ```caddyfile
   broker.example.com {
       @broker path /broker/v1/*
       handle @broker {
           reverse_proxy 127.0.0.1:3007 {
               flush_interval -1
           }
       }
       respond 404
   }
   ```
2. **统一公网 MCP 入口（多开发机共享一个域名）**：
   ```caddyfile
   mcp.example.com {
       # 开发机 A（内网地址或 Tailscale 地址 pc-a.internal:3006）
       handle_path /pc-a/* {
           @mcp path /mcp/*
           handle @mcp {
               reverse_proxy pc-a.internal:3006 {
                   flush_interval -1
               }
           }
           respond 404
       }

       # 开发机 B（pc-b.internal:3006）
       handle_path /pc-b/* {
           @mcp path /mcp/*
           handle @mcp {
               reverse_proxy pc-b.internal:3006 {
                   flush_interval -1
               }
           }
           respond 404
       }
   }
   ```
   > 安全要点：务必只放行 `/broker/v1/*` 和 `/mcp/*`，其他路径统一返回 `404`，确保开发机 `/local/*` 控制面永不暴露。`flush_interval -1` 可避免 Streamable HTTP 响应被缓冲延迟。

### 在 Gemini Web Developer Mode 注册每台开发机
在专用 Chrome 的 Gemini Web 中进入 `Preferences` → `</> Developer Mode`，为每台开发机添加一个 Custom MCP App：
* 开发机 A：名称填 `pc-a`，URL 填 `https://<你的公网域名>/pc-a/mcp/<开发机A的secret.key>`，协议选 `Streamable HTTP`。
* 开发机 B：名称填 `pc-b`，URL 填 `https://<你的公网域名>/pc-b/mcp/<开发机B的secret.key>`，协议选 `Streamable HTTP`。

> 提示：网关开启 `--enable-delegate` 后工具数为 `10` 个（加 `--enable-shell-exec` 为 `11` 个）。如果从旧配置切换工具数，需在 Developer Mode 页面点击保存刷新一次工具列表。

---

## 5. 第三步：在任意开发机启动与诊断

### 5.1 启动开发机本地 MCP 网关
```bash
./gemlatch \
  --root /path/to/your/repo \
  --allowlist /path/to/allowlist.toml \
  --key-file /path/to/secret.key \
  --port 3006 \
  --enable-delegate
```
> 注意：`allowlist.toml` 与 `secret.key` 必须放在 `--root` 仓库目录之外，否则网关会按安全策略拒绝启动。

### 5.2 配置默认连接参数（推荐使用 `config.toml`）
`delegate`、`delegate-batch` 与 `doctor` 均按 **`CLI 参数 > 环境变量 > ~/.config/gemlatch/config.toml`** 优先级读取配置，无需每次在命令行重复传入。

创建 `~/.config/gemlatch/config.toml`（Windows 为 `%USERPROFILE%\.config\gemlatch\config.toml`）：
```toml
broker_url = "https://broker.example.com"
broker_token_file = "~/.config/gemlatch/broker.token"
mention = "pc-a"
client_id = "pc-a-linux"
# 可选默认门禁：
# ui_mode = "task"
# web_model = "Pro,Thinking"
```
> 将从 Chrome 服务器拷贝过来的 43 位密钥写入 `~/.config/gemlatch/broker.token` 并设置 `chmod 600 ~/.config/gemlatch/broker.token`。也可改用环境变量 `GEMLATCH_BROKER_URL`、`GEMLATCH_BROKER_TOKEN_FILE`（或 `GEMLATCH_BROKER_TOKEN`）、`GEMLATCH_MENTION`、`GEMLATCH_CLIENT_ID`。
> 安全保障：开发机 `shell_exec` 与 `exec` 子进程会自动剥离 `GEMLATCH_*TOKEN*`、`*SECRET*`、`*KEY*` 与 `GEMLATCH_BROKER_URL`，防止子进程意外读取 Broker 凭据。

### 5.3 运行全链路健康诊断（`gemlatch doctor`）
配置好 `config.toml` 或环境变量后直接运行：
```bash
./gemlatch doctor
```
正常输出示例：
```text
[PASS] gateway: reachable on 127.0.0.1:3006 (version=0.6.7, tools=10, fs_mode=sandbox, root=/path/to/repo)
[WARN] tunnel: no local public HTTPS tunnel detected
[PASS] delegate_mode: enable_delegate=true (get_pending_task & report_task_done active)
[PASS] remote_broker: reachable at https://broker.example.com (version=0.6.7, active=0/1, queued=0, cooldowns=0)
[PASS] remote_cdp: Chrome host loopback CDP 127.0.0.1:9222 is reachable
Summary: all required checks passed (port=3006, cdp_port=9222, skip_cdp=false, warnings=1).
```
*(若使用统一 Caddy 公网入口，本地没有运行 cloudflared 时 `tunnel` 显示 `WARN` 属正常现象，不影响退出码 `0`。)*

---

## 6. 日常派单与常用场景

### 6.1 只读代码调研（`recon`，免审批卡片）
```bash
./gemlatch delegate \
  --prompt "梳理 src/auth 模块的鉴权调用链，列出关键文件行号和潜在越权风险" \
  --template recon \
  --format json
```

### 6.2 隔离分支开发 + 本地验收（`build` + `--isolate`）
```bash
./gemlatch delegate \
  --task-file ./task.md \
  --template build \
  --isolate \
  --acceptance "preset:cargo_check" \
  --acceptance "preset:cargo_test" \
  --format json
```
* `--isolate` 会在仓库外自动创建独立 `git worktree`，完成后生成单次 squash 交付提交与二进制恢复补丁，主工作区零污染。

### 6.3 跨机发送截图 / PDF 附件（`--attach`）
```bash
./gemlatch delegate \
  --prompt "结合截图中的报错信息定位前端布局错位原因" \
  --template recon \
  --attach ./screenshots/bug.png \
  --format json
```
* 附件在开发机完成本地沙箱与脱敏校验后经 Base64 传给 Broker，Broker 以 `0600` 权限临时落盘并注入 Chrome，注入完成立即自动删除临时文件。单次总大小上限 `20 MiB`。

### 6.4 批量任务队列（`delegate-batch` 远端模式）
```bash
./gemlatch delegate-batch \
  --batch-file ./tasks.json \
  --broker-url "$GEMLATCH_BROKER_URL" \
  --broker-token "$GEMLATCH_BROKER_TOKEN" \
  --format json
```
*(若已配置 `GEMLATCH_BROKER_URL` / `GEMLATCH_BROKER_TOKEN` 环境变量，可省略对应 CLI 参数。)*

### 6.5 人工介入 Webhook 告警载荷（`--notify-webhook`）
当专用 Chrome 出现 Allow/Deny 审批卡片、Google 登录跳转或 CAPTCHA 时，Broker 会向 `--notify-webhook` 指定的 HTTP/HTTPS 端点发送一次去重 JSON POST（支持 `https://` 飞书/企微/钉钉 Webhook，请求失败或非 2xx 会打印告警日志）：
```json
{
  "event": "gemlatch_broker_blocked",
  "session_id": "brk_...",
  "client_id": "pc-a-linux",
  "mention": "pc-a",
  "kind": "approval_card",
  "reason": "Gemini Web is showing an Allow/Deny approval card on the Chrome host.",
  "novnc_url": "http://<broker-ip>:6080/vnc.html",
  "retry_after_sec": null,
  "timestamp_unix": 1797228000
}
```

### 6.6 接入宿主 AI Agent（Claude Code / Cursor / Antigravity）
```bash
./gemlatch install-rule --agent claude --mention pc-a \
  --broker-url "https://broker.example.com" \
  --broker-token-file "$HOME/.config/gemlatch/broker.token"
# 或 --agent cursor / --agent antigravity
# 若已在 ~/.config/gemlatch/config.toml 中配置，也可省略 --broker-url 与 --broker-token-file
```
安装规则后在对应宿主 Agent 中**新开一个对话**，派发脚本 `dispatch-delegate.sh` / `dispatch-delegate.ps1` 会自动透传 Broker 参数（或读取 `config.toml` / 环境变量），宿主 Agent 自动外包任务即会经由远端 Chrome Broker 执行。

---

## 7. 退出码与常见故障排查

| 退出码 | 原因 (`exit_reason`) | 含义与处理建议 |
|---|---|---|
| `0` | `completed` | 任务完成并通过全部验收命令 |
| `1` | `local_error` | 本地参数错误或 Broker Bearer Token 鉴权失败（HTTP `401`），检查 `--broker-token` |
| `2` | `failed` | 任务报告失败或验收重试耗尽 |
| `3` | `needs_input` | Gemini 请求澄清问题，查看 JSON 报告中的 `questions` |
| `4` | `needs_human` | 专用 Chrome 出现 **Allow/Deny 审批卡片**、**Google 登录跳转** 或 **CAPTCHA**；打开 Chrome 服务器桌面 / noVNC 手动处理后重试 |
| `5` | `timed_out` | 超过 `--timeout-sec` 限制 |
| `10` | `gateway_unreachable` | 开发机本地 `127.0.0.1:3006` 网关未启动或未开启 `--enable-delegate` |
| `11` | `workspace_conflict` | 开发机本地已有活跃任务，或远端 Broker 槽位排队超时（HTTP `409`） |
| `12` | `cdp_unavailable` | 无法连接远端 Broker，或 Chrome Host 上的 `127.0.0.1:9222` 调试浏览器未启动（HTTP `503`） |
| `13` | `gate_mismatch` | `--ui-mode` 或 `--web-model` 门禁在远端页面未匹配（HTTP `422`） |
| `14` | `review_rejected` | 开启 `--cross-review --fail-on-review-blocker` 时审查发现 BLOCKER |
| `15` | `rate_limited` | 所选模型在远端 Broker 处于全局冷却期（HTTP `429`），参考返回的 `retry_after_sec` 或换用其他模型 |

### 常见排查命令
1. **检查 Broker 实时状态与排队深度**：
   ```bash
   curl -H "Authorization: Bearer $(cat ~/.config/gemlatch/broker.token)" \
     "https://broker.example.com/broker/v1/health"
   ```
2. **检查全局模型冷却表**：
   ```bash
   curl -H "Authorization: Bearer $(cat ~/.config/gemlatch/broker.token)" \
     "https://broker.example.com/broker/v1/cooldowns"
   ```
3. **开发机异常崩溃后槽位未释放**：无需手动重启 Broker，孤立会话会在 `ttl_sec` 过期后由后台 Reaper 每 `10s` 自动回收并关闭对应标签页；若请求中途断连，RAII `TabGuard` 也会自动关闭新开标签页；也可通过 `DELETE /broker/v1/sessions/<session_id>?close_tab=true` 手动释放。

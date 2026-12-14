# GemLatch 远程 Chrome Broker 使用说明（多开发机共享架构）

本文档介绍如何部署与使用 **GemLatch Remote Chrome Broker** 模式：将 Chrome 与 CDP 集中托管在一台专用服务器（Chrome Host）上，让任意数量的开发机（Windows / macOS / Linux / WSL / 远程开发机）在**不安装 Chrome** 的情况下，通过 AI Coding Agent（Claude Code / Cursor / Antigravity）向 Gemini Web 闭环派单。

---

## 1. 架构速览与安全边界

| 角色 | 运行位置 | 职责 | 安全红线 |
|---|---|---|---|
| **专用 Chrome 服务器（Chrome Host）** | 常驻 Linux 桌面 / Windows 主机（配 VNC/RDP 便于人工审批） | 运行已登录个人 Google 账号的 Chrome（`127.0.0.1:9222`）+ `gemlatch broker`（监听内网 IP `3007`）；负责全局 FIFO 槽位互斥、跨机模型冷却、临时附件中转 | Chrome CDP **永不暴露到网络**；Broker **不接触任何开发机代码或 Git 仓库** |
| **公网 HTTPS 入口** | 公网 VPS（Caddy / Nginx）或每台开发机各自的 `cloudflared` / `ngrok` | 将 Gemini Web 发出的官方 Streamable HTTP MCP 回调转发到对应开发机的 `3006` 端口 | 仅放行 `/mcp/*`，禁止暴露 `/local/*`、`/health`、`/abort` |
| **开发机（Workstation A / B / N）** | 任意电脑（无需浏览器） | 运行本地 AI Coding Agent + 本地 `gemlatch --enable-delegate` 网关；执行 `gemlatch delegate --broker-url ...` 派单、本地验收与 Worktree 隔离交付 | 所有源码读写、沙箱、密钥脱敏、原子快照与回滚均在开发机本机完成 |

---

## 2. 前置条件

1. **Google 账号要求**：
   * 个人 Google 账号（非 Workspace 企业/教育账号），账号语言设为 **English (United States)**，并开启 **Gemini Apps Activity**。
   * 在专用 Chrome 服务器的调试 Chrome 中登录 Gemini Web，确认左侧 Preferences 下可见 `</> Developer Mode`。
2. **内网互通（推荐 Tailscale / WireGuard）**：
   * 专用 Chrome 服务器与各开发机处于同一私网（如 Tailscale Tailnet），开发机可直连 Chrome 服务器的内网 `<broker-ip>:3007`。
   * **禁止将 Broker 3007 端口直接暴露到公网**。
3. **获取预编译二进制**：
   * 从 GitHub Actions 构建产物直接下载三平台可执行文件（`windows-x86_64`、`linux-x86_64` 静态 musl、`macos-aarch64`）：
     ```bash
     gh run list -R workautomate/gemlatchremote --branch feat/remote-chrome-broker --limit 3
     gh run download <RUN_ID> -R workautomate/gemlatchremote
     ```

---

## 3. 第一步：配置专用 Chrome 服务器（Chrome Host）

### 3.1 启动带本地回环 CDP 的 Chrome
Chrome 136+ 强制要求独立的 `--user-data-dir`，且仅绑定本机回环（默认即 `127.0.0.1`）：

* **Linux**：
  ```bash
  google-chrome \
    --remote-debugging-port=9222 \
    --user-data-dir="$HOME/.gemlatch-chrome-profile" \
    "https://gemini.google.com/app"
  ```
* **Windows (PowerShell)**：
  ```powershell
  & "$env:ProgramFiles\Google\Chrome\Application\chrome.exe" `
    --remote-debugging-port=9222 `
    --user-data-dir="$env:LOCALAPPDATA\gemlatch-chrome-profile" `
    "https://gemini.google.com/app"
  ```

首次启动后，在 Chrome 窗口内登录你的 Google 账号并确认进入英文界面的 Gemini Web。

### 3.2 启动 `gemlatch broker`
绑定到 Chrome 服务器的**内网/Tailscale IP**（切勿绑定 `0.0.0.0` 到公网）：

```bash
./gemlatch broker \
  --bind <broker-ip>:3007 \
  --cdp-port 9222 \
  --token-file ./.runtime/broker.token \
  --state-dir ./.runtime/broker \
  --max-concurrency 1 \
  --default-ttl-sec 600 \
  --novnc-url "http://<broker-ip>:6080/vnc.html"
```

* 首次运行会自动生成 43 位（256-bit）随机 Bearer Token 并以 `0600` 权限写入 `./.runtime/broker.token`。
* 将该 Token 安全分发给需要接入的开发机（建议通过密码管理器或内网加密传输，不要写入公开仓库）。

#### Broker 启动参数速查

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--bind <IP:PORT>` | `127.0.0.1:3007` | 监听地址，生产环境请指定 Tailscale / WireGuard 内网 IP |
| `--cdp-port <PORT>` | `9222` | 本机 Chrome 回环 CDP 端口 |
| `--token-file <PATH>` | `.runtime/broker.token` | 43 位 Bearer Token 文件路径（不存在时自动生成 `0600`） |
| `--state-dir <DIR>` | `.runtime/broker` | 存放跨机冷却表 `cooldowns.json` 与临时附件目录（`0700`） |
| `--selectors <PATH>` | 内置 | 可选自定义 Gemini Web DOM 选择器覆盖文件 |
| `--max-concurrency <N>` | `1` | 最大并发浏览器槽位数（建议保持 `1` 避免多标签页争抢焦点） |
| `--default-ttl-sec <SEC>` | `600` | 孤立会话超时自动回收时间（开发机每次 `/probe` 会自动续期） |
| `--novnc-url <URL>` | 无 | 可选远程桌面/noVNC 链接，人工审批阻塞时一并返回给开发机并写入报告 |
| `--notify-webhook <URL>` | 无 | 可选内网 HTTP POST JSON Webhook，检测到审批卡片/登录/CAPTCHA 时按会话去重推送告警 |

---

## 4. 第二步：配置公网 MCP 回调入口

Gemini Web 的官方 Custom MCP App 需要公网 HTTPS 地址。多台开发机有两种暴露方式：

### 方式 A（推荐）：统一公网入口 + Tailscale 反代（Caddy）
在一台公网 VPS 上配置 Caddy，为每台开发机分配独立路径前缀，开发机自身无需安装 `ngrok` 或 `cloudflared`：

```caddyfile
<你的公网域名> {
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
> 安全要点：务必只放行 `/mcp/*`，其他路径统一返回 `404`，确保开发机 `/local/*` 控制面永不暴露。

### 方式 B：每台开发机独立隧道
在开发机上单独运行 `cloudflared tunnel --url http://127.0.0.1:3006` 或 `ngrok http 127.0.0.1:3006`。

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

### 5.2 配置环境变量（推荐）
在开发机终端（或 `~/.bashrc` / PowerShell `$PROFILE`）配置 Broker 连接信息：

* **Linux / macOS / WSL**：
  ```bash
  export GEMLATCH_BROKER_URL="http://<broker-ip>:3007"
  export GEMLATCH_BROKER_TOKEN="<broker.token中的43位密钥>"
  export GEMLATCH_MENTION="pc-a"
  export GEMLATCH_CLIENT_ID="pc-a-linux"
  ```
* **Windows (PowerShell)**：
  ```powershell
  $env:GEMLATCH_BROKER_URL   = "http://<broker-ip>:3007"
  $env:GEMLATCH_BROKER_TOKEN = "<broker.token中的43位密钥>"
  $env:GEMLATCH_MENTION      = "pc-a"
  $env:GEMLATCH_CLIENT_ID    = "pc-a-win"
  ```
> 也可不设 `GEMLATCH_BROKER_TOKEN`，改用 `--broker-token-file /path/to/broker.token` 从本地 `0600` 文件读取。

### 5.3 运行全链路健康诊断（`gemlatch doctor`）
```bash
./gemlatch doctor --broker-url "$GEMLATCH_BROKER_URL" --broker-token "$GEMLATCH_BROKER_TOKEN"
```
正常输出示例：
```text
[PASS] gateway: reachable on 127.0.0.1:3006 (version=0.6.7, tools=10, fs_mode=sandbox, root=/path/to/repo)
[WARN] tunnel: no local public HTTPS tunnel detected
[PASS] delegate_mode: enable_delegate=true (get_pending_task & report_task_done active)
[PASS] remote_broker: reachable at http://<broker-ip>:3007 (version=0.6.7, active=0/1, queued=0, cooldowns=0)
[PASS] remote_cdp: Chrome host loopback CDP 127.0.0.1:9222 is reachable
Summary: all required checks passed (port=3006, cdp_port=9222, skip_cdp=false, warnings=1).
```
*(若使用统一 Caddy 公网入口，本地没有运行 ngrok/cloudflared 时 `tunnel` 显示 `WARN` 属正常现象，不影响退出码 `0`。)*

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
当专用 Chrome 出现 Allow/Deny 审批卡片、Google 登录跳转或 CAPTCHA 时，Broker 会向 `--notify-webhook` 指定的内网 HTTP 端点发送一次去重 JSON POST：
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
./gemlatch install-rule --agent claude --mention pc-a
# 或 --agent cursor / --agent antigravity
```
安装规则后在对应宿主 Agent 中**新开一个对话**，只要环境已配置 `GEMLATCH_BROKER_URL` 与 `GEMLATCH_BROKER_TOKEN`，宿主 Agent 自动外包任务即会经由远端 Chrome Broker 执行。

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
   curl -H "Authorization: Bearer $GEMLATCH_BROKER_TOKEN" \
     "http://<broker-ip>:3007/broker/v1/health"
   ```
2. **检查全局模型冷却表**：
   ```bash
   curl -H "Authorization: Bearer $GEMLATCH_BROKER_TOKEN" \
     "http://<broker-ip>:3007/broker/v1/cooldowns"
   ```
3. **开发机异常崩溃后槽位未释放**：无需手动重启 Broker，孤立会话会在 `ttl_sec` 过期后由后台 Reaper 每 `10s` 自动回收并关闭对应标签页；也可通过 `DELETE /broker/v1/sessions/<session_id>?close_tab=true` 手动释放。

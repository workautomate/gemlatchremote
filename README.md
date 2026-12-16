# GemLatch Remote

**GemLatch Remote** 是一套面向多开发机共享场景的 **远程 Chrome CDP Broker、Reverse MCP Hub 与 Gemini Web 闭环委派网关**（单二进制 Rust 实现，内置 `rustls` HTTP/2，零额外运行时依赖）。

它将登录了个人 Google 账号的 Chrome 与 CDP 控制面集中托管在一台专用宿主机（如常驻 Windows PC 或远程 Linux 主机）上，通过 `cloudflared` 或 `Caddy` 提供唯一 HTTPS 入口；任意开发机（Windows / Linux x86_64 / Linux ARM64 / macOS / WSL / 无桌面云主机）无需安装 Chrome、无需各自架设公网隧道，即可通过 `--connect-broker` 反向长连接安全地向 Gemini Web 派单并完成本地沙箱读写与 Worktree 隔离交付。

> 本项目参考并基于 [DicSeek/gemlatch](https://github.com/DicSeek/gemlatch) 二次开发，遵循原项目 `GPL-3.0-only` 开源协议。

---

## 核心特性

- **Chrome 与开发机解耦**：Chrome（`127.0.0.1:9222`）与 `gemlatch broker`（`127.0.0.1:3007`）仅运行在专用宿主机，开发机不装浏览器、不存 Google 登录态；Broker 本身也不接触任何开发机源码与 Git 仓库。
- **Reverse MCP Hub（开发机零公网隧道）**：开发机本地网关开启 `--connect-broker` 后主动出站建立全双工 WebSocket 隧道（`GET /broker/v1/agent-ws`，Text 控制帧 + Binary 零 Base64 数据帧）；Gemini Web 只需配置一个固定 `@gemlatch`（`POST /mcp/<hub_key>` 或显式 `/mcp/by-client/<client_id>/<hub_key>`），并通过独立 `.runtime/hub-mcp.key` 实现双密钥隔离。
- **原生 Rustls HTTP/2 与可视化配置中心**：`BrokerClient` 内置 `reqwest`（`rustls` + HTTP/2 连接池），彻底移除外部 `curl` 子进程依赖；内置 `gemlatch setup` 本地 Web 配置向导与 `gemlatch config import <gemlatch1:...>` 单行跨机配对，支持 Cloudflare Access Service Token 及免重启日志级别热切换。
- **专用 Chrome 多 Profile 发现与交互式选择**：支持在独立 `--user-data-dir` 内自动扫描所有已登录 Profile（读取 `Local State` 名称/邮箱/上次使用标记并兼容目录回退），通过 `gemlatch chrome profiles` / `gemlatch chrome start --pick`、Setup Studio 下拉列表或 `start-chrome.{sh,ps1}` 交互式选定启动目标。
- **跨公网容错、快照 TTL 与动态只读挂载**：
  - 区分可重试瞬态错误（网络 I/O、超时、反代 `502/503/504/520..524`），统一采用 ±30% 指数退避抖动重试。
  - 发送前页面门禁校验 + 新会话失败自动销毁标签页并重开重试；首包响应超时与生成停滞检测（支持自动 `nudge` 恢复与可见错误横幅识别中止）。
  - 提供 `/broker/v1/health`（含 `connected_agents`）与 `/broker/v1/ready`（CDP 就绪）双探针；支持 `--snapshot-retention-hours`（默认 `72` 小时，自动保护未完成恢复快照）与回环 `/local/read-roots` 动态增删只读目录。
- **安全加固**：常量时间 Bearer 鉴权、`hub-mcp.key` 双密钥隔离、基于 `CF-Connecting-IP` / `X-Forwarded-For` 的 IP 防爆破限流（`429`）、防 CRLF 注入校验、子进程自动清洗敏感环境变量、跨机模型冷却表与孤立会话 TTL 回收。
- **原生支持 Deep Research 与生图（无需本地 MCP 网关）**：
  - `gemlatch research`：自动激活 Gemini Web Deep Research、**自动确认研究方案（点击 Start research）**并等待完整报告落盘为 Markdown。
  - `gemlatch imagine`：自动激活 Create image（Imagen），**在 Chrome 会话上下文内直接提取图片字节**（规避 `lh3.googleusercontent.com` 外链 403）并经 Broker 回传保存到本地。
- **Windows / Linux 宿主机运维脚本套件**：开箱即用的 PowerShell 5.1 与 Bash 脚本，覆盖多 Profile 扫描选择、防后台节流 Chrome 启动、精准僵尸进程清理、Chrome + Broker + `cloudflared` 统一看门狗与开机计划任务托管。

---

## 架构概览

```text
开发机 A / B / N（纯内网，无需 Chrome / 无需隧道）      专用 Chrome 宿主机（Windows / Linux，唯一 HTTPS 域名）
┌────────────────────────────────────────┐           ┌──────────────────────────────────────────────┐
│ AI Coding Agent (Claude/Codex/Cursor)  │  HTTPS    │  cloudflared / Caddy (TLS 终结，443)          │
│   │ gemlatch delegate --broker-url ────┼──────────▶│   ├── /broker/v1/*  (Bearer + CF Access)     │
│   ▼                                    │           │   └── /mcp/*        (独立 hub_mcp_key)        │
│ gemlatch 本地网关 (:3006)              │           └──────────────────────┬───────────────────────┘
│   ├── 沙箱 / 脱敏 / Worktree / 验收门   │                                  ▼
│   └── --connect-broker (出站 WSS 隧道) ├─────── WSS /broker/v1/agent-ws ──▶ gemlatch broker (:3007)
│       ◀── 反向透传 MCP JSON-RPC & SSE ─┤                                  │   ├── AgentRegistry
└────────────────────────────────────────┘                                  │   ├── FIFO 槽位 / 冷却表
                                                                            │   └── Chrome CDP (:9222)
                                                                            ▼
                                                                    Gemini Web (唯一固定 @gemlatch)
```

---

## 快速开始

### 1. 获取二进制

从 [GitHub Releases](https://github.com/workautomate/gemlatchremote/releases/latest) 下载对应四平台预编译归档（`windows-x86_64`、`linux-x86_64` 静态 musl、`linux-aarch64` 静态 musl、`macos-aarch64`），并按 `SHA256SUMS.txt` 校验：

```bash
gh release download -R workautomate/gemlatchremote --pattern '*linux-x86_64*' --pattern 'SHA256SUMS.txt'
```

或自行编译（需 Rust 1.96+）：

```bash
cargo build --release --locked
```

### 2. 部署专用 Chrome 宿主机

**方式 A（推荐）：使用可视化配置中心**

```bash
gemlatch setup
```

在浏览器打开 `http://127.0.0.1:3008`，可一键扫描并选择 Chrome Profile、拉起调试浏览器验证 Gemini 登录、配置 Cloudflare Tunnel / Access、生成单一真相源 `broker.toml` 与系统服务脚本，并复制**单行跨机配对命令**。

**方式 B：命令行 / PowerShell 直接部署**

```powershell
# 1) 扫描并交互选择独立 --user-data-dir 下的 Chrome Profile（或指定 -ProfileName "Profile 1"）
.\scripts\start-chrome.ps1 -PickProfile -WaitForLogin
# 也可使用跨平台内置子命令：
# gemlatch chrome profiles
# gemlatch chrome start --pick

# 2) 前台试运行看门狗（统一守护 Chrome CDP + Broker + cloudflared）
.\scripts\watch-gemlatch.ps1 -ProfileName "Profile 1" -CloudflaredTunnelName "<你的Tunnel名>"

# 如需同时开放局域网直连（仅放行指定内网网段 + 本机 cloudflared）：
.\scripts\watch-gemlatch.ps1 -BindAddr "0.0.0.0:3007" -AllowCidrs "192.168.0.0/16" -CloudflaredTunnelName "<你的Tunnel名>"

# 3) 确认正常后，注册为 Windows 登录后自动运行的计划任务（无 3 天中止与电池限制）
.\scripts\install-windows-task.ps1 -BindAddr "0.0.0.0:3007" -AllowCidrs "192.168.0.0/16" -CloudflaredTunnelName "<你的Tunnel名>"
```

首次启动 `gemlatch broker` 会在 `.runtime/broker.token` 与 `.runtime/hub-mcp.key` 自动生成两组独立的 43 位随机 256-bit 密钥（`0600` 权限）。Linux / macOS 宿主机可使用 `./scripts/start-chrome.sh --pick` 与 `./scripts/start-broker.sh`，反代配置（`cloudflared` / `Caddy`）详见 [远程 Broker 部署与使用指南](docs/remote-broker-guide.md)。

### 3. 开发机接入（无需浏览器、无需公网隧道）

最简方式：直接粘贴宿主机 `gemlatch setup` 导出的单行配对命令：

```bash
gemlatch config import "gemlatch1:..."
```

或手动编辑 `~/.config/gemlatch/config.toml`（将宿主机生成的 Token 存为 `0600` 权限文件）：

```toml
broker_url = "http://192.168.1.100:3007"           # 局域网优先直连（延迟低、大附件更快）
broker_fallback_url = "https://broker.example.com" # 离开局域网或主地址不可达时自动回落 Cloudflare
broker_token_file = "~/.config/gemlatch/broker.token"
client_id = "dev-laptop"
connect_broker = true                              # 开启 Reverse MCP Hub 反向隧道，开发机免架设隧道
```

验证连通性与远端 Chrome 状态：

```bash
gemlatch doctor
```

启动本地 MCP 网关（经反向隧道直连 Broker，无需在开发机另开 `cloudflared`/`ngrok`）并向远端派单：

```bash
gemlatch --root /path/to/your/repo --enable-delegate --connect-broker
gemlatch delegate --task-file ./task.md --isolate
```

直接调用 Deep Research 或生图（走 `config.toml` 配置的局域网/Cloudflare Broker，无需启动本地 MCP 网关）：

```bash
# Deep Research（自动点击 Start research 确认研究方案，完成后写入 Markdown）
gemlatch research --prompt "调研 2026 年 Rust 异步运行时与零拷贝网络框架演进" --output ./report.md

# 生图（Chrome 会话内提取原图，经 Broker 回传落盘，支持 --attach 参考图）
gemlatch imagine --prompt "极简工业风室内设计效果图，冷白光与拉丝不锈钢" --output ./design.png
```

---

## 脚本清单

| 脚本 | 适用平台 | 用途 |
|---|---|---|
| `scripts/start-chrome.ps1` | Windows | 启动独立 `--user-data-dir` 回环 CDP Chrome（支持 `-ListProfiles`/`-PickProfile`/`-ProfileName`/`-NonInteractive`、防节流、精准清僵尸进程、等待登录） |
| `scripts/start-broker.ps1` | Windows | 启动 `gemlatch broker`，支持 `-AutoStartChrome`、`-ProfileName` 与 `-ConfigFile` |
| `scripts/watch-gemlatch.ps1` | Windows | 统一看门狗：巡检 Chrome + Broker + `cloudflared`，支持 `-ProfileName`、租约感知、熔断与日志轮转 |
| `scripts/install-windows-task.ps1` | Windows | 注册 / 卸载开机登录自启计划任务（支持透传 `-ProfileName`） |
| `scripts/start-chrome.sh` | Linux / macOS | 启动独立 `--user-data-dir` 回环 CDP Chrome（支持 `--list-profiles`/`--pick`/`--profile`/`--no-prompt`） |
| `scripts/start-broker.sh` | Linux / macOS | 启动 `gemlatch broker`（支持 `BROKER_CONFIG` 等环境变量） |

---

## 文档导航

| 文档 | 说明 |
|---|---|
| [docs/ai-agent-host-guide.md](docs/ai-agent-host-guide.md) | 面向 AI Agent 的服务端（Chrome 宿主机 / Broker / Reverse MCP Hub / Chrome Profile）全参数、脚本、API 与日志排查手册 |
| [docs/ai-agent-workstation-guide.md](docs/ai-agent-workstation-guide.md) | 面向 AI Agent 的开发机端（MCP 网关、16 工具 Schema、全 CLI 参数、动态挂载与退出码）操作手册 |
| [docs/remote-broker-guide.md](docs/remote-broker-guide.md) | 远程 Chrome Broker & Reverse MCP Hub 完整部署、`cloudflared` / `Caddy` 反代与开发机接入指南 |
| [docs/reverse-mcp-hub-design.md](docs/reverse-mcp-hub-design.md) | Reverse MCP Hub（全双工 WebSocket + Binary 帧）、快照 TTL 与 OS 沙盒架构设计 |
| [docs/remote-broker-design.md](docs/remote-broker-design.md) | Broker 架构设计、`/broker/v1/*` HTTP 协议契约与安全模型 |
| [docs/delegate-guide.md](docs/delegate-guide.md) | `delegate` 闭环委派、隔离 Worktree、验收门禁与常见问题指南 |
| [docs/setup.md](docs/setup.md) | 通用安装、预编译下载与本地验证指南（English） |
| [docs/reference.md](docs/reference.md) | MCP 工具、沙箱策略、退出码与配置项参考（English） |
| [docs/resilience-improvement-plan.md](docs/resilience-improvement-plan.md) | 跨公网容错、停滞恢复机制与 ARM64 Ubuntu 迁移规划 |
| [docs/github-ecosystem-research.md](docs/github-ecosystem-research.md) | GitHub 同类 Gemini Web 自动化项目调研与技术路线对比 |

---

## 致谢与协议

- 本项目参考并衍生自 [DicSeek/gemlatch](https://github.com/DicSeek/gemlatch)。
- 遵循 [GNU General Public License v3.0 (GPL-3.0-only)](LICENSE) 开源发布。

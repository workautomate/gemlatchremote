# GemLatch Remote

**GemLatch Remote** 是一套面向多开发机共享场景的 **远程 Chrome CDP Broker 与 Gemini Web 闭环委派网关**（单二进制 Rust 实现，零额外运行时依赖）。

它将登录了个人 Google 账号的 Chrome 与 CDP 控制面集中托管在一台专用宿主机（如常驻 Windows PC 或远程 Linux 主机）上，通过 `cloudflared` 或 `Caddy` 提供 HTTPS 入口；任意开发机（Windows / Linux / macOS / WSL / 无桌面云主机）无需安装 Chrome，即可让本地 AI Coding Agent（Claude Code、Cursor 等）安全地向 Gemini Web 派单并完成本地沙箱读写与 Worktree 隔离交付。

> 本项目参考并基于 [DicSeek/gemlatch](https://github.com/DicSeek/gemlatch) 二次开发，遵循原项目 `GPL-3.0-only` 开源协议。

---

## 核心特性

- **Chrome 与开发机解耦**：Chrome（`127.0.0.1:9222`）与 `gemlatch broker`（`127.0.0.1:3007`）仅运行在专用宿主机，开发机不装浏览器、不存 Google 登录态；Broker 本身也不接触任何开发机源码与 Git 仓库。
- **HTTPS 反代优先（`cloudflared` / `Caddy`）**：客户端原生支持 `--broker-url https://...` 与 HTTPS Webhook 通知，Bearer Token 通过 `0600` 临时文件传递，不暴露在进程命令行中。
- **跨公网容错与停滞自愈**：
  - 区分可重试瞬态错误（网络 I/O、超时、反代 `502/503/504/520..524`），统一采用 ±30% 指数退避抖动重试。
  - 发送前页面门禁校验 + 新会话失败自动销毁标签页并重开重试。
  - 首包响应超时与生成停滞检测（支持自动 `nudge` 恢复与可见错误横幅识别中止）。
  - 提供 `/broker/v1/health`（存活）与 `/broker/v1/ready`（CDP 就绪）双探针。
- **安全加固**：常量时间 Bearer 鉴权、基于 `CF-Connecting-IP` / `X-Forwarded-For` 的 IP 防爆破限流（`429`）、防 CRLF 注入校验、子进程自动清洗敏感环境变量、跨机模型冷却表与孤立会话 TTL 回收。
- **原生支持 Deep Research 与生图（无需本地 MCP 网关）**：
  - `gemlatch research`：自动激活 Gemini Web Deep Research、**自动确认研究方案（点击 Start research）**并等待完整报告落盘为 Markdown。
  - `gemlatch imagine`：自动激活 Create image（Imagen），**在 Chrome 会话上下文内直接提取图片字节**（规避 `lh3.googleusercontent.com` 外链 403）并经 Broker 回传保存到本地。
- **Windows 宿主机自愈脚本套件**：开箱即用的 PowerShell 5.1 兼容脚本，覆盖防后台节流 Chrome 启动、精准僵尸进程清理、Chrome + Broker + `cloudflared` 统一看门狗与开机计划任务托管。

---

## 架构概览

```text
开发机 A / B / N（无需 Chrome）                      专用 Chrome 宿主机（Windows / Linux）
┌──────────────────────────────────┐               ┌──────────────────────────────────────┐
│ AI Coding Agent (Claude/Cursor)  │               │  cloudflared / Caddy (HTTPS 反代)     │
│        │                         │  HTTPS        │           │ 仅放行 /broker/v1/*       │
│  gemlatch delegate --broker-url ─┼───────────────┼──────────▶│ gemlatch broker (:3007)  │
│  gemlatch MCP 网关 (:3006)       │               │           │ (FIFO 互斥 / 冷却 / 鉴权)  │
│  (本地沙箱 / 脱敏 / Worktree)     │◀── MCP 回调 ──┼─── Gemini Web ◀── Chrome CDP (:9222) │
└──────────────────────────────────┘               └──────────────────────────────────────┘
```

---

## 快速开始

### 1. 获取二进制

从本仓库 GitHub Actions 构建产物下载对应平台的可执行文件（`windows-x86_64` / `linux-x86_64` 静态 musl）：

```bash
gh run list -R workautomate/gemlatchremote --branch main --limit 3
gh run download <RUN_ID> -R workautomate/gemlatchremote
```

或自行编译（需 Rust 1.96+）：

```bash
cargo build --release --locked
```

### 2. 部署专用 Chrome 宿主机（Windows 推荐流程）

在专用 Windows 主机上打开 PowerShell：

```powershell
# 1) 启动独立 Profile 的调试 Chrome（内置防后台节流，并在登录 Gemini 后自动返回）
.\scripts\start-chrome.ps1 -WaitForLogin

# 2) 前台试运行看门狗（统一守护 Chrome CDP + Broker + cloudflared）
.\scripts\watch-gemlatch.ps1 -CloudflaredTunnelName "<你的Tunnel名>"

# 如需同时开放局域网直连（仅放行指定内网网段 + 本机 cloudflared）：
.\scripts\watch-gemlatch.ps1 -BindAddr "0.0.0.0:3007" -AllowCidrs "192.168.0.0/16" -CloudflaredTunnelName "<你的Tunnel名>"

# 3) 确认正常后，注册为 Windows 登录后自动运行的计划任务（无 3 天中止与电池限制）
.\scripts\install-windows-task.ps1 -BindAddr "0.0.0.0:3007" -AllowCidrs "192.168.0.0/16" -CloudflaredTunnelName "<你的Tunnel名>"
```

首次启动 `gemlatch broker` 会在 `.runtime/broker.token` 自动生成 43 位随机 Bearer Token。Linux 宿主机可使用 `./scripts/start-chrome.sh` 与 `./scripts/start-broker.sh`，反代配置（`cloudflared` / `Caddy`）详见 [远程 Broker 部署与使用指南](docs/remote-broker-guide.md)。

### 3. 开发机接入（无需浏览器）

在开发机保存 `~/.config/gemlatch/config.toml`（将宿主机生成的 Token 存为 `0600` 权限文件）：

```toml
broker_url = "http://192.168.1.100:3007"           # 局域网优先直连（延迟低、大附件更快）
broker_fallback_url = "https://broker.example.com" # 离开局域网或主地址不可达时自动回落 Cloudflare
broker_token_file = "~/.config/gemlatch/broker.token"
client_id = "dev-laptop"
```

验证连通性与远端 Chrome 状态：

```bash
gemlatch doctor
```

启动本地 MCP 网关并向远端派单：

```bash
gemlatch --root /path/to/your/repo --enable-delegate
gemlatch delegate --task "检查当前模块并补充单元测试"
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
| `scripts/start-chrome.ps1` | Windows | 启动独立 Profile 的回环 CDP Chrome（防节流、精准清僵尸进程、等待登录） |
| `scripts/start-broker.ps1` | Windows | 启动 `gemlatch broker`，支持 `-AutoStartChrome` |
| `scripts/watch-gemlatch.ps1` | Windows | 统一看门狗：巡检 Chrome + Broker + `cloudflared`，支持租约感知、熔断与日志轮转 |
| `scripts/install-windows-task.ps1` | Windows | 注册 / 卸载开机登录自启计划任务 |
| `scripts/start-chrome.sh` | Linux / macOS | 启动独立 Profile 的回环 CDP Chrome |
| `scripts/start-broker.sh` | Linux / macOS | 启动 `gemlatch broker` |

---

## 文档导航

| 文档 | 说明 |
|---|---|
| [docs/ai-agent-host-guide.md](docs/ai-agent-host-guide.md) | 面向 AI Agent 的服务端（Chrome 宿主机 / Broker）全参数、脚本、API 与日志排查手册 |
| [docs/ai-agent-workstation-guide.md](docs/ai-agent-workstation-guide.md) | 面向 AI Agent 的开发机端（MCP 网关、16 工具 Schema、全 CLI 参数与退出码）操作手册 |
| [docs/remote-broker-guide.md](docs/remote-broker-guide.md) | 远程 Chrome Broker 完整部署、`cloudflared` / `Caddy` 反代与开发机接入指南 |
| [docs/remote-broker-design.md](docs/remote-broker-design.md) | Broker 架构设计、`/broker/v1/*` HTTP 协议契约与安全模型 |
| [docs/resilience-improvement-plan.md](docs/resilience-improvement-plan.md) | 跨公网容错、停滞恢复机制与 ARM64 Ubuntu 二期迁移规划 |
| [docs/github-ecosystem-research.md](docs/github-ecosystem-research.md) | GitHub 同类 Gemini Web 自动化项目调研与技术路线对比 |
| [docs/reference.md](docs/reference.md) | MCP 工具、沙箱策略、退出码与配置项参考 |

---

## 致谢与协议

- 本项目参考并衍生自 [DicSeek/gemlatch](https://github.com/DicSeek/gemlatch)。
- 遵循 [GNU General Public License v3.0 (GPL-3.0-only)](LICENSE) 开源发布。

# gemlatch 项目交接

## 项目定位
- 仓库来源：`https://github.com/DicSeek/gemlatch`（clone 至 `/home/gemini/geminispace/gemlatch`，当前版本 `v0.6.7`，GPL-3.0-only）。
- 核心作用：单二进制 Rust（`rmcp` + `axum` + `tokio`）无状态 Streamable HTTP MCP 网关，将 Gemini Web 官方 Developer Mode 接入本地代码仓库，支持：
  1. **模式一（本地 Coding Agent）**：零浏览器自动化，默认开放 8 个沙箱 MCP 工具，通过公网 HTTPS 隧道（ngrok / cloudflared）暴露 `/mcp/<43-char-key>`。
  2. **模式二（子代理闭环委派 `--enable-delegate`）**：Claude Code / Cursor / Antigravity 通过本地回环 Task Bus + Chrome CDP（`127.0.0.1:9222`）向 Gemini Web 派单，工具执行仍走官方 MCP，主 Agent 等待期消耗 0 Token，完工返回 ≤3 KiB JSON 报告。

## 关键目录与源码入口
- `src/main.rs` & `src/main/{cli,server,auth,managed}.rs`：CLI 入口、Axum 路由（公网 `/mcp/<key>` 与回环 `/health`、`/abort`、`/local/*` 隔离）、Workspace 热切换与租约管理。
- `src/tools/{mod,read,patch,exec_delegate,args,helpers}.rs`：8 个默认工具 + 4 个可选工具（`shell_exec`、`read_image`、`get_pending_task`、`report_task_done`）。
- `src/sandbox.rs`、`src/write_fence.rs`、`src/redact.rs`、`src/snapshot.rs`：路径沙箱、写入围栏、密钥脱敏、`.mcp-trash/` 原子快照与回滚。
- `src/task_bus.rs` & `src/delegate/{mod,watchdog,monitor,session,worktree,review,worker,report,batch,doctor}.rs`：本地任务总线、Chrome CDP 驱动、DOM 探测与人工门禁（登录/CAPTCHA/Allow-Deny 卡片）、git worktree 隔离、验收命令与交叉审查。
- `src/cdp.rs` & `src/gemini_dom.rs` & `src/gemini_probe.js`：纯 Rust 回环 CDP 客户端与 Gemini Web DOM 探测。

## 当前状态
- **已完成（2026-12-14）**：
  - 在 `/home/gemini/geminispace/gemlatch` 完成 `git clone https://github.com/DicSeek/gemlatch.git`（HEAD 对应 `v0.6.7`）。
  - 完成项目架构、双模式工作原理、安全边界与源码模块分析。
  - 注意：当前 VPS 仅 1GB 内存，按工作区规矩**未在此处执行 `cargo build` 等重型编译**。
- **下一步**：
  - 按需深入审计特定模块（如 `delegate/watchdog.rs`、`cdp.rs`、`write_fence.rs`），或与本地 GemBridge / 多 Agent 架构做对比选型。
- **阻塞项**：无。

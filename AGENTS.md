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

## 当前状态
- **已完成（2026-12-14）**：
  - 完成全部 10 个 Dependabot PR（`#1`–`#10`，含 `rmcp 3.13.0`、`tokio-tungstenite 0.30.0`、`windows-sys 0.101.0`、`jiff 1.1.1`、`rand 0.10.5` 及 GitHub Actions v7/v8 升级）Review 并合入 `main`。
  - 完成全项目代码深度审计，修复标签页泄漏、冷却模型过滤、审批卡片防误关、`waiting_count` 泄漏、Webhook 告警、`delegate-batch` 透传、HTTP 截断检测、远程 watchdog 兜底及 `task_bus` CI fsync 抖动单测。
  - 将 `feat/remote-chrome-broker` 合入 `main` 并推送触发 `main` 分支全量 CI 与三平台 Release 二进制打包。
  - 注意：当前 VPS 仅 1GB 内存，所有 Rust 编译与测试均交由 GitHub Actions 执行。
- **下一步**：
  - 使用 `gh run download <MAIN_RUN_ID> -R workautomate/gemlatchremote` 下载 `main` 最新三平台产物，在专用 Chrome 服务器与开发机进行实机联调（参考 `docs/remote-broker-guide.md`）。
- **阻塞项**：无。

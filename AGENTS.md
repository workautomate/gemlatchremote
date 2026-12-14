# gemlatch 项目交接

## 项目定位
- 仓库来源：上游 `https://github.com/DicSeek/gemlatch`（`upstream`，`v0.6.7`，GPL-3.0-only），二次开发推送仓库 `https://github.com/workautomate/gemlatchremote`（`origin`，私有仓库）。
- 核心改造（分支 `feat/remote-chrome-broker`）：实现**专用 Chrome Broker 分布式架构**，将 Chrome CDP（`127.0.0.1:9222`）集中托管在专用 Chrome 服务器，任意开发机无需安装 Chrome 即可通过 `--broker-url` 接入并共享浏览器槽位。

## 关键目录与新增模块
- `src/broker/{mod,protocol,client,server}.rs`：`gemlatch broker` 服务端（常量时间 Bearer 鉴权、全局 FIFO 槽位互斥、孤立会话 TTL 自动回收、跨机模型冷却表、临时附件 `0600` 落盘与 Drop 清理）、纯 Rust HTTP/1.1 远程客户端及集成单测。
- `src/delegate/browser_backend.rs`：本地 CDP / 远端 Broker 统一抽象层与错误码映射。
- `src/delegate/watchdog.rs`：接入 `execute_prepared_remote`，支持远端会话申请、并行监听本地 Task Bus 与远端页面探针、人工阻塞/限流处理、只读 Nonce 提取与自动释放槽位。
- `src/delegate/doctor/{mod,checks}.rs`：支持 `gemlatch doctor --broker-url ...` 远端 Broker 与 Chrome Host CDP 诊断。
- `docs/remote-broker-design.md`：架构设计文档与 `/broker/v1/*` 协议契约。
- `docs/remote-broker-guide.md`：完整中文部署与使用说明文档。
- `.github/workflows/ci.yml`：支持 `feat/*` 分支与 `workflow_dispatch` 触发，自动执行全套质量门禁并产出 `windows-x86_64`、`linux-x86_64`（musl 静态）、`macos-aarch64` 三个编译产物。

## 当前状态
- **已完成（2026-12-14）**：
  - 完成远端 Chrome Broker 全链路改造、`watchdog.rs` 接线、`doctor --broker-url` 诊断、Broker 单元/集成测试与完善使用说明文档 `docs/remote-broker-guide.md`。
  - GitHub Actions 流水线在 `workautomate/gemlatchremote` 已验证跑通全平台测试、`fmt & clippy`、MSRV 1.96、依赖策略及三平台 Release 二进制产物打包。
  - 注意：当前 VPS 仅 1GB 内存，所有 Rust 编译与测试均交由 GitHub Actions 执行。
- **下一步**：
  - 待最新提交 CI 全绿后，使用 `gh run download <RUN_ID> -R workautomate/gemlatchremote` 下载三平台产物，在专用 Chrome 服务器与开发机进行实机联调。
- **阻塞项**：无。

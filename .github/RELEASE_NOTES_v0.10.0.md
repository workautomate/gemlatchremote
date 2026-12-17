# GemRelay v0.10.0

GemRelay v0.10.0 delivers the **3-Phase Performance Optimization Suite** (PR #51) with zero new external dependencies and 100% protocol/CLI backward compatibility, eliminating cold-start latency, blind polling sleeps, focus contention, and hot-path lock contention across Chrome Broker, Reverse MCP Hub, and local Git/snapshot workflows.

## English

- **Warm Tab Pool (`--warm-pool` / `GEMRELAY_BROKER_WARM_POOL` / `warm_pool_size`).** Pre-warms `gemini.google.com/app` tabs in the background with CDP connected and focus emulation enabled, replenishing automatically on claim/release and reporting `warm_tabs_ready` in `/broker/v1/health`.
- **Event-Driven Long-Poll Probe.** Adds CDP `Runtime.addBinding` (`__gemrelayStateEvent`) + debounced `MutationObserver` and `wait_ms` long-poll support on `GET /broker/v1/sessions/{id}/probe`, waking `research` and `draw` immediately on DOM state transitions instead of fixed 2s/3s sleeps.
- **Adaptive DOM Polling & Focus-Free Multi-Tab Concurrency.** Replaces fixed sleeps in `send_prompt_with_attempts` with fast adaptive polling (`15→30→60→100ms` / `25→50→100→150ms`) and skips `activate_tab` / `Page.bringToFront` when `max_concurrency > 1` so parallel tabs never fight for window focus.
- **Multi-CDP Chrome Pool (`--cdp-ports` / `GEMRELAY_BROKER_CDP_PORTS` / `cdp_ports`).** Schedules new sessions and warm tabs onto the least-loaded Chrome instance across multiple loopback CDP ports and exposes `cdp_ports` in `/broker/v1/health`.
- **Linux CoW Reflink Snapshots, Warm Worktree Pool & Sharded Tunnel Locks.** Adds Linux `FICLONE` zero-copy snapshot restore with automatic fallback, `.warm-pool/` Git worktree recycling (`GEMRELAY_DISABLE_WORKTREE_POOL=1` to disable), and sharded `RwLock`/`Mutex` locking in `AgentRegistry`.

## 简体中文

GemRelay v0.10.0 完整落地 **三阶段全链路性能优化套件**（PR #51），零新增外部依赖且 100% 向下兼容，全面消除冷启动耗时、盲等轮询、多标签焦点争抢与高并发锁争用。

- **预热标签页池（`--warm-pool` / `GEMRELAY_BROKER_WARM_POOL` / `warm_pool_size`）。** 后台预开并预连 `gemini.google.com/app` 标签页，新会话免冷启动直接复用，释放后自动补池，并在 `/broker/v1/health` 暴露 `warm_tabs_ready`。
- **事件驱动长轮询（DOM Push + Long-Poll）。** 通过 CDP `Runtime.addBinding`（`__gemrelayStateEvent`）与防抖 `MutationObserver` 实现 `GET /broker/v1/sessions/{id}/probe?wait_ms=` 毫秒级事件唤醒，替换 `research` / `draw` 的固定 2s/3s 客户端盲睡。
- **自适应 DOM 轮询与无焦点抢占并发。** 发送与确认阶段改为渐进轮询（`15→30→60→100ms` / `25→50→100→150ms`）；`max_concurrency > 1` 时仅使用焦点模拟并跳过 `activate_tab` / `Page.bringToFront`，多标签并发互不干扰。
- **Multi-CDP 多实例负载均衡池（`--cdp-ports` / `GEMRELAY_BROKER_CDP_PORTS` / `cdp_ports`）。** 按各 Chrome 实例实时会话负载（least-loaded）调度新会话与预热池，并在健康检查中返回 `cdp_ports`。
- **Linux CoW Reflink 快照、Warm Worktree 池与 Tunnel 锁分片。** 快照恢复支持 Linux `FICLONE` 零拷贝并自动回退；Git Worktree 回收至 `.warm-pool/` 复用（`GEMRELAY_DISABLE_WORKTREE_POOL=1` 可关闭）；`AgentRegistry` 拆分为无嵌套的分片读写锁，消除高并发 MCP 转发锁争用。

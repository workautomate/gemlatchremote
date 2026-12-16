# GemLatch v0.8.2

GemLatch v0.8.2 is a maintenance & packaging release that bundles the fully synced `v0.8.x` documentation inside all four platform archives and fixes a Linux/macOS broker script env-var pass-through. It includes all **Reverse MCP Hub (`v0.8.0`)** and **Dedicated Chrome Profile Discovery & Selection (`v0.8.1`)** capabilities.

## English

- **Bundled Documentation Sync.** All four release archives (`windows-x86_64`, `linux-x86_64` static musl, `linux-aarch64` static musl, `macos-aarch64`) now ship the updated `README.md` and `docs/*.md` covering Reverse MCP Hub (`--connect-broker`), native `reqwest` rustls HTTP/2, Setup Studio (`gemlatch setup`) & one-line `gemlatch config import`, dedicated Chrome profile discovery (`gemlatch chrome profiles|start`), snapshot TTL retention, and dynamic `/local/read-roots`.
- **Linux/macOS Host Script Fix (`scripts/start-broker.sh`).** Adds `HUB_MCP_KEY_FILE` (`--hub-mcp-key-file`, defaulting to `$REPO_ROOT/.runtime/hub-mcp.key`) pass-through so Reverse MCP Hub keys stay anchored to the repository/package root regardless of the caller's working directory.
- **Documentation & Changelog Polish.** Fixes the `v0.8.0` Reverse MCP Hub route paths recorded in `CHANGELOG.md` (`GET /broker/v1/agent-ws` and `/mcp/by-client/<client_id>/<hub_key>`) and updates `gemlatch doctor` example outputs.

## 简体中文

GemLatch v0.8.2 为面向正式分发的维护与打包同步版本，完整包含 **`v0.8.0` Reverse MCP Hub** 与 **`v0.8.1` 专用 Chrome 多 Profile 扫描选择**全部功能，并确保四平台发布压缩包内的离线文档与脚本保持 100% 最新一致。

- **发布压缩包内置文档全量同步。** 四平台预编译归档（`windows-x86_64`、`linux-x86_64` 静态 musl、`linux-aarch64` 静态 musl、`macos-aarch64`）均已内置最新 `README.md` 与 `docs/*.md`，完整涵盖 Reverse MCP Hub（`--connect-broker`）、原生 `reqwest` rustls HTTP/2、Setup Studio（`gemlatch setup`）与单行配对、专用 Chrome 多 Profile 发现与选择（`gemlatch chrome`）、快照 TTL 清理及动态 `/local/read-roots` 说明。
- **Linux/macOS 宿主机脚本修复（`scripts/start-broker.sh`）。** 补齐 `HUB_MCP_KEY_FILE`（`--hub-mcp-key-file`，默认 `$REPO_ROOT/.runtime/hub-mcp.key`）透传，确保在任意工作目录运行脚本时 `hub-mcp.key` 均落在统一 `.runtime/` 目录。
- **文档与更新日志一致性修正。** 修正 `CHANGELOG.md` 中 `v0.8.0` 条目的两条路由路径（`GET /broker/v1/agent-ws` 与 `/mcp/by-client/<client_id>/<hub_key>`），并更新文档中 `gemlatch doctor` 示例输出。

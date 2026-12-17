# GemRelay v0.9.0

GemRelay v0.9.0 marks the official project rename from **GemLatch (`gemlatch` / `gemlatchremote`)** to **GemRelay (`gemrelay`)**, reflecting its role as a dedicated **Remote Chrome CDP Broker, Reverse MCP Hub, and closed-loop Gemini Web delegation gateway** for headless Linux, macOS, and Windows workstations.

## English

- **Project & CLI Rename (`gemrelay`).** Renames the Cargo package, CLI binary (`gemrelay` / `gemrelay.exe`), environment variable prefix (`GEMRELAY_*`), pairing bundle prefix (`gemrelay1:`), completion sentinel (`GEMRELAY_DONE:`), config/profile directories (`~/.config/gemrelay`, `gemrelay-chrome-profile`), delegation rule filenames (`gemrelay-delegation.md`), Windows watchdog script (`scripts/watch-gemrelay.ps1`), and repository (`workautomate/gemrelay`).
- **Four-Platform Release Archives.** Publishes verified archives for `windows-x86_64`, `linux-x86_64` (static musl), `linux-aarch64` (static musl), and `macos-aarch64` as `gemrelay-v0.9.0-<platform>.{zip,tar.gz}` with `SHA256SUMS.txt`.
- **Full Feature Parity.** Includes all Reverse MCP Hub (`--connect-broker`), native `reqwest` rustls HTTP/2, Setup Studio (`gemrelay setup`) & one-line `gemrelay config import`, dedicated Chrome multi-profile discovery (`gemrelay chrome profiles|start`), snapshot TTL retention, and dynamic `/local/read-roots` capabilities.
- **Migration Note.** Existing `gemlatch` installations should update environment variables (`GEMLATCH_*` → `GEMRELAY_*`), re-export/re-import pairing bundles (`gemrelay1:`), or migrate `~/.config/gemlatch` to `~/.config/gemrelay`.

## 简体中文

GemRelay v0.9.0 标志着项目正式从 **GemLatch（`gemlatch` / `gemlatchremote`）** 更名为 **GemRelay（`gemrelay`）**，更清晰地体现其面向多开发机共享场景的 **远程 Chrome CDP Broker、Reverse MCP Hub 与 Gemini Web 闭环委派网关** 定位。

- **全链路更名为 `gemrelay`。** 统一更新 Cargo crate、CLI 二进制（`gemrelay` / `gemrelay.exe`）、环境变量前缀（`GEMRELAY_*`）、配对码前缀（`gemrelay1:`）、完成标记（`GEMRELAY_DONE:`）、配置与 Chrome Profile 路径（`~/.config/gemrelay`、`gemrelay-chrome-profile`）、委派规则文件名（`gemrelay-delegation.md`）、Windows 看门狗脚本（`scripts/watch-gemrelay.ps1`）及仓库地址（`workautomate/gemrelay`）。
- **四平台预编译归档。** 自动校验并发布 `windows-x86_64`、`linux-x86_64`（静态 musl）、`linux-aarch64`（静态 musl）与 `macos-aarch64` 归档（`gemrelay-v0.9.0-<platform>.{zip,tar.gz}`）及 `SHA256SUMS.txt`。
- **完整功能继承。** 完整包含 Reverse MCP Hub（`--connect-broker`）、原生 `reqwest` rustls HTTP/2、Setup Studio（`gemrelay setup`）与单行配对、专用 Chrome 多 Profile 发现与选择（`gemrelay chrome profiles|start`）、快照 TTL 自动清理及动态 `/local/read-roots` 只读挂载能力。
- **旧版本迁移提示。** 原 `gemlatch` 用户升级时请将环境变量改为 `GEMRELAY_*`，重新导出/导入 `gemrelay1:` 配对码，或将原 `~/.config/gemlatch` 配置目录迁移至 `~/.config/gemrelay`。

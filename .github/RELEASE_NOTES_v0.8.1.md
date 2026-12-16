# GemLatch v0.8.1

GemLatch v0.8.1 adds **Chrome Profile Discovery & Interactive Selection** for dedicated `--user-data-dir` environments across the CLI, Setup Studio web UI, and Linux/macOS/Windows launch scripts.

## English

- **Dedicated Chrome Profile Scanner (`gemlatch::chrome_profile`).** Scans `<user-data-dir>/Local State` (`profile.info_cache` and `profile.last_used`) with directory fallback (`Default`, `Profile *`, or subdirectories containing `Preferences`), filters deleted or system/guest profiles, sorts naturally, and validates `--profile-directory` values against traversal or flag injection.
- **CLI Subcommands (`gemlatch chrome`).** Run `gemlatch chrome profiles [--profile-dir <dir>] [--format json]` to inspect logged-in profiles, or `gemlatch chrome start [--profile <name>] [--pick] [--no-prompt]` to launch Chrome CDP with the chosen `--profile-directory` (automatically prompts interactively in a TTY when 2+ profiles exist).
- **Setup Studio UI (`gemlatch setup`).** Adds `POST /api/chrome-profiles`, a **Scan Profiles** button and profile selector dropdown next to the dedicated Chrome profile directory, `--profile-directory` support in `POST /api/launch-chrome`, and `PROFILE_NAME` / `-ProfileName` propagation into generated Linux and Windows host scripts.
- **Cross-Platform Launch & Watchdog Scripts.** Updates `scripts/start-chrome.sh` (`--list-profiles`, `--pick`, `--profile`, `--no-prompt`) and `scripts/start-chrome.ps1` (`-ListProfiles`, `-PickProfile`, `-ProfileName`, `-NonInteractive`), with `-ProfileName` pass-through in `start-broker.ps1`, `watch-gemlatch.ps1` (non-interactive), and `install-windows-task.ps1`.

## 简体中文

GemLatch v0.8.1 为专用 `--user-data-dir` 场景新增 **Chrome 多 Profile 扫描与人工选择启动**，全面覆盖 CLI、Setup Studio 可视化面板及 Linux/macOS/Windows 启动脚本。

- **专用 Chrome Profile 扫描引擎（`gemlatch::chrome_profile`）。** 解析 `<user-data-dir>/Local State` 中的 `profile.info_cache` 与 `profile.last_used`，自动显示目录名、Profile 名称、Google 邮箱与 `[last used]` 标记，无 `Local State` 时回退扫描 `Default` / `Profile *` 及含 `Preferences` 的目录，并严格校验 `--profile-directory` 防止路径遍历与参数注入。
- **CLI 子命令（`gemlatch chrome`）。** 新增 `gemlatch chrome profiles`（支持 `--format json`）列出已登录 Profile，以及 `gemlatch chrome start [--profile <name>] [--pick] [--no-prompt]` 指定或交互选择 Profile 启动 CDP（交互终端检测到 2 个及以上 Profile 时自动提示选择）。
- **Setup Studio 面板集成（`gemlatch setup`）。** 新增 `POST /api/chrome-profiles` 接口、页面内「扫描 Profile」按钮与账号下拉选择框，启动 Chrome（`POST /api/launch-chrome`）及生成的 Linux/Windows 部署脚本均自动携带所选 `--profile-directory`。
- **跨平台脚本同步支持。** `scripts/start-chrome.sh` 与 `scripts/start-chrome.ps1` 均支持列出、交互选择及显式指定 Profile，并在 `start-broker.ps1`、`watch-gemlatch.ps1`（自动附带 `-NonInteractive` 避免看门狗重启阻塞）与 `install-windows-task.ps1` 中完成 `-ProfileName` 透传。

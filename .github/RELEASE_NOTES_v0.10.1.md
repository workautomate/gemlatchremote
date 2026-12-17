# GemRelay v0.10.1

Patch release fixing Windows Setup Studio Chrome profile directory resolution and `cloudflared` Windows service detection.

## Highlights

- **Windows Chrome Profile Directory (`Access is denied`) Fix (PR #53)**
  - Expanded Windows environment variables (`%LOCALAPPDATA%`, `%USERPROFILE%`, etc.), `$HOME`/`${HOME}`, and surrounding quotes in `expand_tilde` so paths like `%LOCALAPPDATA%\gemrelay-chrome-profile` no longer resolve as relative paths under protected directories (`System32` / `Program Files`).
  - Hardened `default_profile_dir()` and `default_log_dir()` to filter empty `LOCALAPPDATA` with fallback to `%USERPROFILE%\AppData\Local` and system temp dir.
  - Skipped redundant `fs::create_dir_all` when `profile_dir` already exists, and included the exact resolved path plus a permission hint on `PermissionDenied`.
- **Cloudflared Windows Service & Extended Path Detection (PR #53)**
  - Added Windows SCM detection (`sc.exe qc Cloudflared` & `sc.exe query Cloudflared` with `CREATE_NO_WINDOW`) so `cloudflared.exe service install <token>` installations outside `PATH` or default directories are automatically detected.
  - Safely extracts only the executable path from `BINARY_PATH_NAME` (stripping `--token` and all other CLI flags).
  - Also searches alongside `gemrelay.exe`, `%LOCALAPPDATA%\cloudflared`, WinGet, Scoop, and Chocolatey, and displays `服务运行中` / `服务已安装` / `已检测到` in Setup Studio.

---

# GemRelay v0.10.1（中文说明）

本次补丁版本修复了 Windows 环境下 Setup Studio 启动专用 Chrome 与检测 `cloudflared` 服务的两个问题。

## 更新亮点

- **修复 Windows 启动专用 Chrome 报 `failed to create profile dir: Access is denied`（PR #53）**
  - `expand_tilde` 新增对 Windows `%VAR%`（如 `%LOCALAPPDATA%`、`%USERPROFILE%`）、`$HOME`/`${HOME}` 与外层引号的自动展开，避免在 `System32` / `Program Files` 等受保护工作目录下被当成相对路径创建而报权限拒绝。
  - `default_profile_dir()` / `default_log_dir()` 过滤空 `LOCALAPPDATA` 并按 `LOCALAPPDATA` → `%USERPROFILE%\AppData\Local` → 系统临时目录安全降级。
  - 目标目录已存在时跳过 `create_dir_all`；权限拒绝时输出完整解析路径及可写目录建议。
- **修复 Windows 已通过 `cloudflared.exe service install` 安装服务但未检测到的问题（PR #53）**
  - 在 Windows 下以无黑窗方式（`CREATE_NO_WINDOW`）查询服务管理器中的 `Cloudflared` 服务状态，并从 `BINARY_PATH_NAME` 中仅提取可执行文件路径（自动剥离 `--token` 等敏感参数）。
  - 同步补充检测 `gemrelay.exe` 同目录、`%LOCALAPPDATA%\cloudflared`、WinGet、Scoop 与 Chocolatey 路径，Setup Studio 状态栏直接显示「服务运行中 / 服务已安装 / 已检测到」。

## Verification / 校验

Verify downloaded archives against `SHA256SUMS.txt` and GitHub build provenance attestations (`gh attestation verify`).

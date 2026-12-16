# GemLatch 开发机端（MCP 网关与 CLI 客户端）AI Agent 操作手册

> **文档定位**：本文档面向运行在开发机（Windows / Linux / macOS / WSL）上的 AI Agent（Claude Code、Cursor、Antigravity、自定义编排器）及 Skill 编写者。文档穷举了开发机端 `gemlatch` 二进制的 **全部根参数、全部子命令参数、全部 16 个 MCP 工具 Schema、本地 HTTP 控制面、`config.toml`、`allowlist.toml`、环境变量、退出码与日志诊断方法**，使 AI 能够直接据此编写高可靠性的 Skill 或调用手册。

---

## 1. 工作流模式总览

开发机**无需安装 Chrome**，只需一个 `gemlatch.exe` / `gemlatch` 二进制文件。根据任务类型分为三种模式：

| 模式 | 所需进程 | 是否需要本地 MCP 网关 | 是否需要远端 Broker | 典型命令 |
|---|---|---|---|---|
| **模式 A：独立 Web 能力** | 仅单次 CLI 命令 | **否** | 是（或本机 CDP） | `gemlatch research`、`gemlatch imagine`、`gemlatch doctor` |
| **模式 B：本地 MCP 网关** | 常驻 `gemlatch --root <REPO>` + Reverse MCP Hub（`--connect-broker`，零开发机隧道）或传统 HTTPS 隧道（`cloudflared`/`ngrok`） | **是** | 可选（`--connect-broker` 时需 Broker） | `gemlatch --root . --connect-broker` |
| **模式 C：闭环委派（Delegate）** | 常驻 `gemlatch --root <REPO> --enable-delegate --connect-broker` + 远端 Broker（零开发机隧道；亦兼容本机隧道 + 本机 CDP） | **是** | **是**（或本机 CDP） | `gemlatch delegate --prompt "..." --isolate` |

---

## 2. 配置文件与环境变量（全局优先级）

**参数解析优先级（从高到低）**：`CLI 显式参数 > 环境变量 > ~/.config/gemlatch/config.toml > 内置默认值`。

### 2.1 用户级配置文件 `config.toml`

- **Windows 路径**：`%USERPROFILE%\.config\gemlatch\config.toml`（若设置了 `XDG_CONFIG_HOME`，优先读 `$XDG_CONFIG_HOME/gemlatch/config.toml`）
- **Linux / macOS 路径**：`~/.config/gemlatch/config.toml`

全部支持字段：

```toml
# 远端 Chrome Broker 主地址（推荐局域网直连，低延迟且大附件更快）
broker_url = "http://192.168.1.100:3007"
# 备选地址（主地址 2s 健康探测不可达时自动无缝切换，如公网 Cloudflare Tunnel）
broker_fallback_url = "https://broker.example.com"
# 二选一：推荐用文件路径（支持 ~/ 展开，Unix 建议 0600），也可直接写 broker_token
broker_token_file = "~/.config/gemlatch/broker.token"
# broker_token = "<43-char-token>"
# 可选：Cloudflare Zero Trust Access Service Token（公网 Tunnel 启用 Access 保护时填写）
# cf_access_client_id = "<client-id>.access"
# cf_access_client_secret = "<client-secret>"
# 逻辑开发机标识（会显示在宿主机 Broker 日志、健康接口与人工告警中）
client_id = "win-dev-01"
# 是否在启动本地 MCP 网关时默认开启 Reverse MCP Hub 反向隧道（开发机无需自建公网隧道）
connect_broker = true

# Delegate 默认交互选项
mention = "gemlatch"         # Gemini Web 自定义 MCP App 名称（不含或含 @ 均可）
ui_mode = "task"             # 强制 UI 模式门禁（如 "task" 或 "chat"），不满足则 fail-closed
web_model = "Hydrogen,Pro"   # 逗号分隔候选模型列表

# 全局结构化日志默认值
log_level = "warn"           # off | error | warn | info | debug | trace
log_file = "~/.config/gemlatch/logs/client.log"
log_max_mb = 10              # 单文件轮转上限（MiB），保留 .1..5；0 禁用轮转
```

### 2.2 全部环境变量表

| 环境变量 | 对应 CLI 参数 | 适用范围 |
|---|---|---|
| `GEMLATCH_BROKER_URL` | `--broker-url` | 根网关（`--connect-broker`）、`delegate`, `delegate-batch`, `research`, `imagine`, `doctor` |
| `GEMLATCH_BROKER_FALLBACK_URL` | `--broker-fallback-url` | 同上 |
| `GEMLATCH_BROKER_TOKEN` | `--broker-token` | 同上（注意：明文 Token 会自动注册到日志脱敏表） |
| `GEMLATCH_BROKER_TOKEN_FILE` | `--broker-token-file` | 同上 |
| `GEMLATCH_CF_ACCESS_CLIENT_ID` | — | Cloudflare Access Service Token Client ID（与 `config.toml` 同名字段等效） |
| `GEMLATCH_CF_ACCESS_CLIENT_SECRET` | — | Cloudflare Access Service Token Client Secret（自动注册到日志脱敏表） |
| `GEMLATCH_CLIENT_ID` | `--client-id` | 根网关（`--connect-broker`）、`delegate`, `delegate-batch`, `research`, `imagine` |
| `GEMLATCH_MENTION` | `--mention` | 根网关（`--connect-broker`）、`delegate`, `delegate-batch` |
| `GEMLATCH_UI_MODE` | `--ui-mode` | `delegate`, `delegate-batch` |
| `GEMLATCH_WEB_MODEL` | `--web-model` | `delegate`, `delegate-batch` |
| `GEMLATCH_LOG` | `--log-level` | 全局（所有模式与子命令） |
| `GEMLATCH_LOG_FILE` | `--log-file` | 全局 |
| `GEMLATCH_LOG_MAX_MB` | `--log-max-mb` | 全局 |
| `XDG_CONFIG_HOME` | — | 覆盖 `config.toml` 搜索根目录 |

### 2.3 全局日志参数（可放在任意子命令前后）

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `--log-level <LEVEL>` | `off\|error\|warn\|info\|debug\|trace` | 网关/`broker`/`delegate-worker` 默认 `info`；短 CLI 命令默认 `warn`（保证 stdout JSON 纯净） | 日志写入 `stderr`（可选同时写入 `--log-file`），绝不污染 `stdout` JSON。 |
| `--log-file <PATH>` | `PathBuf` | 无 | 写入自动按大小轮转的日志文件（保留 `.1`..`.5`），自动脱敏 `/mcp/<key>` 与 Bearer Token。 |
| `--log-max-mb <MB>` | `u64` | `10` | 轮转大小上限（MiB），`0` 表示不轮转。 |

---

## 3. 本地 MCP 网关模式（`gemlatch [ROOT_OPTIONS]`）

不带子命令直接运行 `gemlatch` 即启动本地 Streamable HTTP MCP 网关（兼容 MCP 协议 `2025-11-25` 与 `2025-03-26`，无状态 HTTP + SSE 防代理缓冲响应头）。

### 3.1 根参数全表

| 参数 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `--root <DIR>` | `PathBuf` | 必填（除非开启 `--unrestricted-fs` 则默认当前目录） | 沙箱工作区根目录。网关会获取内核级工作区锁防止双实例冲突。 |
| `--host <HOST>` | `String` | `127.0.0.1` | 仅允许 `127.0.0.1` 或 `localhost`（硬编码禁止非回环绑定）。 |
| `--port <PORT>` | `u16` | `3006` | 网关监听端口。 |
| `--allowlist <PATH>` | `PathBuf` | 可执行文件同目录 `allowlist.toml` | 工具与命令白名单配置文件。**安全约束**：禁止位于 `--root` 目录内部（否则启动 fail-closed）。 |
| `--key-file <PATH>` | `PathBuf` | 可执行文件同目录 `secret.key` | 43 字符 256-bit MCP 路径密钥文件（不存在时自动生成，Unix `0600`）。 |
| `--enable-shell-exec` | `bool` | `false` | 显式开启非沙箱 `shell_exec` 工具（也可在 `allowlist.toml` 设 `allow_shell_exec = true`）。 |
| `--enable-delegate` | `bool` | `false` | 开启本地 Task Bus 及 `get_pending_task`、`report_task_done` 两个 MCP 工具。 |
| `--unrestricted-fs` | `bool` | `false` | 允许跨目录/绝对路径读写（`allowlist.toml`、`secret.key`、`.runtime` 仍硬保护）。 |
| `--enable-read-image` | `bool` | `false` | 开启 `read_image` MCP 工具（PNG/JPEG/WebP/GIF）。注意 Gemini Web 当前会剥离 MCP `ImageContent`，传图给 Gemini Web 请用 `delegate --attach`。 |
| `--read-root <DIR\|alias=DIR>` | `Vec<String>`（可重复） | 空 | 追加只读外部目录，MCP 中以 `@alias/rel/path` 访问（不可写、不可作为 `shell_exec` 工作目录）。 |
| `--allow-broad-read-root` | `bool` | `false` | 允许 `--read-root` 指向宽泛目录（如磁盘根目录或 `$HOME`）。 |
| `--no-redact` | `bool` | `false` | 禁用本次运行的正则凭据脱敏（网关 `secret.key` 仍保持字面量脱敏）。 |
| `--rotate-key` | `bool` | `false` | 启动时轮换并覆盖 `secret.key` 为新的 256-bit 密钥。 |
| `--connect-broker` | `bool` | `false`（可由 `config.toml` `connect_broker = true` 开启） | 开启 Reverse MCP Hub 出站 WSS 隧道（`/broker/v1/agent-ws`），开发机无需另开公网隧道即可接收 Gemini Web MCP 回调。 |
| `--broker-url` / `--broker-fallback-url` / `--broker-token` / `--broker-token-file` / `--client-id` / `--mention` | `Option<String>` / `PathBuf` | 读自 `config.toml` / 环境变量 | 配合 `--connect-broker` 指定远端 Broker 地址、鉴权凭据与设备注册标识。 |
| `--snapshot-retention-hours <HOURS>` | `u64` | `72` | 写前快照自动过期清理时长（小时）；设为 `0` 禁用按时清理（仍受条数与字节预算保护，且绝不删除未完成 `restore.json` 引用的快照）。 |

### 3.2 `allowlist.toml` 完整配置 Schema

```toml
max_timeout_ms = 18000          # scoped_exec 单次超时上限（硬顶 18000ms）
max_response_bytes = 98304      # 只读工具默认返回上限（96 KiB）
allow_shell_exec = false        # 等价 --enable-shell-exec
enable_delegate = false         # 等价 --enable-delegate
allow_unrestricted_fs = false   # 等价 --unrestricted-fs
allow_read_image = false        # 等价 --enable-read-image
# extra_read_roots = ["D:/shared-docs"] # 或 [extra_read_roots] docs = "D:/shared-docs"
allowed_write_globs = []        # 全局 safe_patch 允许写路径 glob（空=整个工作区）
forbidden_paths = []            # 全局 safe_patch 禁止写路径 glob（优先于 allowed_write_globs）

[redaction]
enabled = true
block_sensitive_files = true    # 禁止读取 .env / *.pem / id_rsa 等敏感文件
extra_patterns = []             # 追加不区分大小写正则，命中替换为 [REDACTED]
allow_paths = []                # 豁免敏感文件名拦截的测试夹具路径

[presets.cargo_check]
read_only = true                # 仅 read_only = true 的 preset 可用于 safe_patch.verify
program = "cargo"
fixed_args = ["check", "--message-format=short"]
allow_extra_args = false

[presets.cargo_test]
program = "cargo"
fixed_args = ["test"]
allow_extra_args = true
allowed_arg_pattern = "^[a-zA-Z0-9_:\\-]+$"

[presets.git_readonly]
read_only = true
program = "git"
default_args = ["status", "--short"]
allowed_subcommands = ["status", "diff", "log", "branch"]
```

### 3.3 本地控制面 HTTP 端点

以下端点**强制仅接受回环请求**，携带任何反代头（`CF-Connecting-IP`、`X-Forwarded-For`、`X-Forwarded-Host`、`X-Real-IP`、`True-Client-IP`、`Via`、`Forwarded`、`Origin`）一律返回 `403`：

| 方法与路径 | 用途 |
|---|---|
| `POST/GET /mcp/<43-char-key>` | Streamable HTTP MCP 主端点（常量时间鉴权，错误密钥返回 `404`，请求体上限 `16 MiB`） |
| `GET /health` | 网关健康状态：`status`, `version`, `tools`, `shell_exec`, `delegate`, `read_image`, `redaction`, `root`, `fs_mode`, `active_task_id`, `in_flight_calls`, `write_paused`, `isolation_lease`, `snapshot_recovery`, `managed_recovery` |
| `GET /ui` | 内置只读/控制 Web 控制台（实时查看任务、配对码、一键暂停/恢复写入） |
| `POST /local/pause` | 暂停所有写类 MCP 工具（返回 `423 Locked` + `{"status":"paused","write_paused":true}`） |
| `POST /local/resume` | 恢复写类 MCP 工具（返回 `200` + `{"status":"active","write_paused":false}`） |
| `POST /local/log-level` | 运行时免重启热切换网关日志级别：`{"level": "debug"}` → `{"ok": true, "level": "debug"}` |
| `GET /local/workspace` | 查询当前工作区根路径、模式、`read_roots`、`protected_paths`、`redaction` |
| `POST /local/workspace` | 热切换工作区：`{"root": "<DIR>"}`（有活跃任务或执行中工具调用时返回 `409 Conflict`） |
| `GET /local/read-roots` | 列出当前生效的全部静态（CLI/`allowlist.toml`）与动态只读外部目录及别名 |
| `POST /local/read-roots` | 运行时免重启动态挂载只读目录：`{"path": "<DIR>", "alias": "<opt>"}`（复用 `SandboxPath` 安全校验，拒绝系统根与控制目录） |
| `DELETE /local/read-roots/{alias}` | 卸载动态挂载的只读目录（尝试卸载启动时静态配置的只读目录返回 `409 Conflict`） |
| `POST /local/pair` | 生成一次性 6 位短配对码（用于外部客户端换取 `/mcp/<key>` 路径） |
| `POST /pair/exchange` | 公网可访问的配对交换端点：`{"code": "..."}` → `{"status":"paired","mcp_path":"/mcp/<key>"}` |
| `POST /abort` | 立即取消网关内所有在途执行任务（返回 `{"cancelled": N}`） |
| `GET /local/tasks` / `POST /local/tasks` | 查询或提交 Task Bus 任务 |
| `GET /local/tasks/{id}` / `/wait` / `/cancel` / `/finalize` / `/recover` | 任务状态查询、长轮询等待、取消、完结及保留 Worktree 恢复 |

---

## 4. 全部 16 个 MCP 工具完整 Schema

默认安全模式暴露 **12 个工具**；通过 opt-in 最多启用 **16 个工具**（所有参数结构体均开启 `deny_unknown_fields`，严禁传入未定义字段）：

### 4.1 只读探索与批量查询工具（默认启用）

| 工具名 | 完整 JSON 参数 Schema | 核心行为与预算 |
|---|---|---|
| `workspace_snapshot` | `{subpath?: string, depth?: u8, max_entries?: usize, include_preflight?: bool}` | `.gitignore` 感知目录树（默认 `depth=3`, `max_entries=500`）+ `git status`/`diff --stat` + 最近账本；`include_preflight: true` 追加只读 Git/Cargo/Node/Python/Go/CI 预检。 |
| `code_outline` | `{subpath?: string, max_files?: usize}` | Rust（`syn` AST）与 TS/TSX 顶层声明及行号范围（`Lstart-Lend`），不含函数体。 |
| `code_search` | `{pattern: string, subpath?: string, glob?: string, context?: u8, max_hits?: usize}` | 正则全文检索，跳过二进制与 `target/`/`node_modules/`（默认 `context=2`, `max_hits=60`）。 |
| `batch_read` | `{items: [{path: string, start_line?: usize, end_line?: usize}]}` | 单次最多读 8 个文件切片（1-based 闭区间），返回 `sha256:<16hex>` 供 `safe_patch` CAS 校验；截断时附 `BATCH_READ_TRUNCATION` 续读 JSON。 |
| `batch_query` | `{ops: [{op: "search"\|"outline"\|"read"\|"snapshot"\|"git_diff", ...对应参数}], max_total_bytes?: usize}` | **推荐优先使用**：单次 MCP 往返并发执行 1–8 个异构只读操作，共享输出字节预算，大幅减少网络 RTT。 |
| `git_diff` | `{paths?: string[], staged?: bool, base_ref?: string, context_lines?: u32, subpath?: string, max_bytes?: usize}` | 统一 Diff（禁用外置 diff/textconv），附带 `[SYMBOL SUMMARY]` 符号变更摘要。 |

### 4.2 原子写入与回滚工具（默认启用）

| 工具名 | 完整 JSON 参数 Schema | 核心行为与护栏 |
|---|---|---|
| `safe_patch` | `{edits: [{path: string, old_str: string, new_str: string, expect?: usize, expected_sha256?: string, create?: bool}], verify?: string \| string[], rollback_on_fail?: bool}` | 两阶段原子多文件补丁 + `.mcp-trash/` 快照。`create: true` 新建文件需 `old_str: ""`；`verify` 支持 1–3 个 `read_only = true` preset；`rollback_on_fail: true` 验证失败时自动回滚快照。 |
| `rollback_last` | `{snapshot_id?: string}` | 原子恢复最新或指定 `snapshot_id` 的文件内容与权限，并删除该次快照新建的文件（**无法撤销命令副作用**）。 |

### 4.3 命令执行与异步后台任务工具（默认启用）

| 工具名 | 完整 JSON 参数 Schema | 核心行为与护栏 |
|---|---|---|
| `scoped_exec` | `{preset: string, args?: string[], timeout_ms?: u64, compact?: bool, max_compact_chars?: usize}` | 无 Shell 执行 `allowlist.toml` 白名单预设（硬上限 `18s`）；`compact: true` 在脱敏后自动精简 Cargo/Pytest/Go/TSC/NPM 冗长日志（默认 4000 字符）。 |
| `job_submit` | `{preset: string, args?: string[], timeout_ms?: u64, wait_sec?: u64, compact?: bool, max_compact_chars?: usize}` | 异步执行耗时的白名单预设（默认 300s、上限 600s）；传 `wait_sec`（`0..=25`）长轮询等待完成，避免频繁空轮询。 |
| `job_status` | `{job_id: string, wait_sec?: u64, stdout_offset?: usize, stderr_offset?: usize, compact?: bool, max_compact_chars?: usize}` | 长轮询查询异步任务状态与增量输出。 |
| `job_list` | `{limit?: usize}` | 列出网关内最近的异步任务列表。 |
| `job_cancel` | `{job_id: string}` | 终止运行中的异步任务进程树。 |

### 4.4 Opt-in 扩展工具（默认隐藏，显式开启后可见）

| 工具名 | 开启开关 | 完整 JSON 参数 Schema | 说明 |
|---|---|---|---|
| `shell_exec` | `--enable-shell-exec` | `{command: string, subpath?: string, shell?: "powershell"\|"cmd"\|"sh", timeout_ms?: u64, compact?: bool, max_compact_chars?: usize}` | 非沙箱 OS Shell（Windows 默认 `powershell`，Unix 默认 `sh`；默认 60s、上限 300s；返回 JSON `exit_code/stdout/stderr/duration_ms/timed_out/cancelled`）。 |
| `read_image` | `--enable-read-image` | `{path: string, max_bytes?: usize}` | 读取 PNG/JPEG/WebP/GIF（默认 2 MiB、硬顶 8 MiB），返回元信息 + `ImageContent`。 |
| `get_pending_task` | `--enable-delegate` | `{task_id?: string}` | 读取本地 Task Bus 当前待办任务指令、约束与上下文文件列表（只读，零审批卡）。 |
| `report_task_done` | `--enable-delegate` | `{task_id: string, status: "completed"\|"failed"\|"needs_input", summary: string, changed_files?: string[], verification?: string, blockers?: string[], questions?: string[], risk_points?: string[]}` | 幂等回报任务结果；若配置了服务端 `--acceptance` 命令，会在此刻自动执行验收门禁并唤醒 `gemlatch delegate`。 |

---

## 5. 全部 CLI 子命令完整参数手册

### 5.1 `gemlatch delegate`（单任务闭环派单）

向 Gemini Web 派发本地开发任务并阻塞等待结构化结果（或 `--detach` 后台运行）。

**任务输入、模板与服务端验收门禁**：
- `--task-file <PATH>` / `--prompt <TEXT>`（二选一互斥）：任务说明文件或内联提示词。
- `--constraint <TEXT>`（可重复）：附加硬性约束。
- `--context-file <REL_PATH>`（可重复）：提示 Gemini Web 优先读取的工作区相对路径。
- `--template <TEMPLATE>`：任务模板（向 `get_pending_task` 注入标准化流程指令）。
- `--acceptance <CMD_OR_PRESET>`（可重复，最多 16 条）：服务端验收命令（在 `report_task_done` 时由网关执行，支持 `preset:<name>`）。
- `--acceptance-note <TEXT>`（可重复）：纯文本验收说明（传递给 Gemini Web）。
- `--acceptance-cwd <DIR>`：验收命令工作目录。
- `--acceptance-timeout-sec <SEC>`：单条验收超时（默认 `180`，上限 `600`）。
- `--max-acceptance-retries <N>`：验收失败允许重试次数（默认 `3`，范围 `1..=10`）。
- `--review-feedback <TEXT>`：配合 `--continue` 返工时传递评审反馈。

**文件附件、Worktree 隔离与写围栏**：
- `--attach <FILE>`（可重复）：通过 CDP/Broker 原生上传图片/PDF/文档到 Gemini Web 视觉管线。
- `--attach-any`：允许上传工作区与 `read-root` 之外的文件（控制文件仍禁止）。
- `--isolate`：从 `HEAD`（或 `--base-ref`）创建仓库外独立 Git Worktree，自动产出验证提交或补丁（不影响主工作区未提交修改）。
- `--base-ref <REF>`（需 `--isolate`）：指定隔离基准提交/分支。
- `--export-patch-only`（需 `--isolate`）：仅导出二进制兼容补丁文件而不创建提交。
- `--share-cargo-target`（需 `--isolate`）：隔离区复用水库原 Cargo `target/` 目录加速编译。
- `--allow-write <GLOB>` / `--forbid-write <GLOB>`（可重复）：任务级 `safe_patch` 写围栏。
- `--workspace <DIR>`：若运行中网关当前根目录不同，派单前自动热切换。
- `--detach`：后台 Worker 执行，立即返回 `task_id`（后续用 `gemlatch wait <task_id>` 获取报告）。

**连接、模型门禁、会话与超时**：
- `--port <PORT>`（默认 `3006`）：本地 MCP 网关端口。
- `--cdp-port <PORT>`（默认 `9222`）：直连本机 Chrome CDP 端口（未配置 Broker 时生效）。
- `--broker-url <URL>` / `--broker-fallback-url <URL>` / `--broker-token <STR>` / `--broker-token-file <PATH>` / `--client-id <ID>`：远端 Chrome Broker 参数。
- `--mention <NAME>`：新会话中 `@` 提及的自定义 MCP App 名称。
- `--ui-mode <MODE>`：要求 Gemini Web UI 模式（如 `task` / `chat`），不满足退出码 `13`。
- `--web-model <MODELS>`（可重复或逗号分隔）：候选模型名（如 `Hydrogen,Pro`），不满足退出码 `13`。
- `--task-reasoning <auto|everyday|deep>`（与 `--web-model` 互斥）：Task 模式推理档位（`everyday=Hydrogen`, `deep=Neon`）。
- `--new-chat`（默认） / `--continue`（互斥）：新开对话或复用上一次对话标签页。
- `--force`：提交前强制取消当前活跃任务。
- `--timeout-sec <SEC>`（默认 `600`）：总超时秒数。
- `--approval-timeout-sec <SEC>`（默认 `180`）：兼容保留参数（检测到 Allow/Deny 审批卡即刻返回退出码 `4`）。
- `--no-nudge`：禁用写任务的一次性 `report_task_done` 自动催促。
- `--allow-text-sentinel`：允许无 `--acceptance` 时回退解析带匹配 `task_id` 的 `GEMLATCH_DONE:` 文本哨兵。
- `--selectors <PATH>`：覆盖 DOM 选择器 TOML。

**输出与独立交叉评审（Cross-Review）**：
- `--format <json|markdown>`（默认 `json`）：stdout 报告格式。
- `--report-path <PATH>`：覆盖完整报告 JSON 保存路径（默认 `.mcp-trash/reports/<task_id>.json`）。
- `--max-stdout-bytes <BYTES>`（默认 `3072`）：stdout 精简报告最大 UTF-8 字节数。
- `--cross-review`：任务完成后自动开启第二个独立只读 Gemini Web 会话评审本次变更。
- `--review-model <MODELS>`（可重复）：交叉评审候选模型（默认沿用 `--web-model`）。
- `--review-timeout-sec <SEC>`（默认 `300`）：交叉评审超时秒数。
- `--fail-on-review-blocker`：交叉评审发现 `BLOCKER` 或 `CHANGES_REQUESTED` 时以退出码 `14` 退出。

### 5.2 `gemlatch delegate-batch`（批量队列派单）

```bash
gemlatch delegate-batch --batch-file tasks.json [--stop-on-error] [--format json|markdown] [...]
```

支持参数：`--batch-file`（必填）、`--port`（`3006`）、`--cdp-port`（`9222`）、`--broker-url`、`--broker-fallback-url`、`--broker-token`、`--broker-token-file`、`--client-id`、`--mention`、`--ui-mode`、`--web-model`、`--task-reasoning`、`--stop-on-error`、`--max-stdout-bytes`（`3072`）、`--report-path`、`--format`（`json`）、`--selectors`。

### 5.3 `gemlatch wait <TASK_ID>`（等待后台任务）

参数：`task_id`（位置参数）、`--port`（`3006`）、`--timeout`（默认 `600`，范围 `1..=86400`）、`--format`（`json|markdown`）。

### 5.4 `gemlatch research`（独立 Deep Research，无需本地 MCP 网关）

自动激活 Gemini Web Deep Research、**自动点击 `Start research` 确认研究方案**、轮询直至完整报告生成并落盘。

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--prompt <TEXT>` / `--prompt-file <PATH>` | 二选一必填 | 研究主题或提示词文件 |
| `-o, --output <PATH>` | 无 | 将完整 Markdown 报告写入指定文件 |
| `--attach <FILE>`（可重复） | 空 | 原生附加参考文档/PDF/图片 |
| `--web-model <MODELS>` | 空 | 候选模型 |
| `--timeout-sec <SEC>` | `1200`（20 分钟） | 总体超时秒数 |
| `--no-auto-confirm` | `false` | 禁用自动点击 `Start research` 按钮 |
| `--keep-tab` | `false` | 完成后保留浏览器标签页 |
| `--format <json\|markdown>` | `json` | stdout 输出格式（`json` 返回 `{ok, status, chat_url, plan_confirmed, elapsed_sec, output_file, report_chars, report, error}`） |
| `--cdp-port` / `--selectors` / `--broker-url` / `--broker-fallback-url` / `--broker-token` / `--broker-token-file` / `--client-id` | 同 `config.toml` | 连接与 Broker 参数 |

### 5.5 `gemlatch imagine`（独立生图，无需本地 MCP 网关）

自动激活 Gemini Web Create image（Imagen），在 Chrome 会话上下文内直接提取原始图片字节（规避 Google 外链 403）并保存到本地。

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--prompt <TEXT>` / `--prompt-file <PATH>` | 二选一必填 | 生图提示词 |
| `-o, --output <PATH>` | 无 | 指定单张输出文件路径（如 `./hero.png`） |
| `--output-dir <DIR>` | `.` | 未传 `--output` 时的批量图片输出目录 |
| `--attach <FILE>`（可重复） | 空 | 参考图（图生图/风格迁移） |
| `--web-model <MODELS>` | 空 | 候选模型 |
| `--timeout-sec <SEC>` | `180` | 总体超时秒数 |
| `--keep-tab` | `false` | 完成后保留浏览器标签页 |
| `--format <json\|markdown>` | `json` | stdout 输出格式（`json` 返回 `{ok, status, chat_url, elapsed_sec, images:[{path, mime_type, width, height, bytes}], text, error}`） |
| `--cdp-port` / `--selectors` / `--broker-url` / `--broker-fallback-url` / `--broker-token` / `--broker-token-file` / `--client-id` | 同 `config.toml` | 连接与 Broker 参数 |

### 5.6 `gemlatch doctor`（端到端环境诊断）

检查本地 MCP 网关 `/health`、恢复日志状态、远端 Broker（或本地 CDP）连通性、活跃会话与冷却表。
参数：`--port`（`3006`）、`--cdp-port`（`9222`）、`--selectors`、`--format`（`text|json`，默认 `text`）、`--skip-cdp`、`--broker-url`、`--broker-fallback-url`、`--broker-token`、`--broker-token-file`。

### 5.7 `gemlatch task` / `gemlatch workspace` / `gemlatch install-rule`

- **`gemlatch task probe-cdp`** `--cdp-port 9222 [--selectors <PATH>]`：直接探测本地 CDP 与 Gemini DOM。
- **`gemlatch task status [TASK_ID]`** `--port 3006`：查询指定或最新任务状态与心跳。
- **`gemlatch task cancel <TASK_ID>`** `--port 3006 [--abort-inflight]`：取消活跃任务。
- **`gemlatch task submit`** `--port 3006 (--task-file|--prompt) [--constraint ...] [--acceptance ...] [--acceptance-note ...] [--acceptance-cwd ...] [--acceptance-timeout-sec 180] [--max-acceptance-retries 3] [--template ...] [--context-file ...] [--review-feedback ...] [--force]`：仅向本地 Task Bus 投递任务而不驱动浏览器。
- **`gemlatch workspace get`** `--port 3006` / **`gemlatch workspace set <PATH>`** `--port 3006`：查询或热切换运行中网关的工作区根目录。
- **`gemlatch install-rule`** `--agent <antigravity|claude|cursor> [--mention gemlatch] [--lang zh|en] [--scope global|project] [--project-dir <DIR>] [--dispatch-script <PATH>] [--ui-mode ...] [--web-model ...] [--broker-url ...] [--broker-token-file ...] [--output <PATH>] [--dry-run] [--force]`：自动生成并安装对应 AI IDE 的委派规则文件。

### 5.8 `gemlatch setup` 与 `gemlatch config import`（闭环可视化配置中心与单行跨机配对）

- **`gemlatch setup`**（Windows & Linux，Cloudflare 优先）：仅监听回环地址 `127.0.0.1:<port>`（带随机 CSRF Token 与 `Origin`/`Host` 校验），支持扫描并选择专用 `--user-data-dir` 下的 Chrome Profile（`POST /api/chrome-profiles`）、一键拉起 Chrome 并检测 Gemini 登录状态、实时日志 Tail、配置 Cloudflare Tunnel 与 Access Service Token、展示 Reverse MCP Hub 唯一公网 URL、生成单一真相源 `broker.toml` 与 Windows/Linux 服务文件，并输出单行跨机配对命令。参数：`--port`（默认 `3008`）、`--no-open`、`--output-dir <DIR>`（默认 `./gemlatch-setup-output`）。
- **`gemlatch config import <gemlatch1:...>`**：在任意开发机（Windows x86_64 / Linux x86_64 / ARM64 / macOS）上导入宿主机导出的配对载荷，自动以 `0600` 权限写入 `broker.token`、备份原有 `config.toml`（`.toml.bak`）并合并更新 Broker 地址、回退地址、Token 路径、`connect_broker` 与 Cloudflare Access 凭据。底层 `BrokerClient` 使用原生 Rustls HTTP/2 连接池，无需本机安装 `curl`。
- **`gemlatch chrome profiles` & `gemlatch chrome start`**（`v0.8.1+`）：跨平台扫描专用 `--user-data-dir` 下的 Chrome Profile（`--profile-dir`、`--format text|json`），并支持指定或交互式选择 Profile 启动本地回环 CDP Chrome（`--cdp-port`、`--profile-dir`、`--profile <NAME>`、`--pick`、`--no-prompt`、`--url`、`--chrome-path`）。

---

## 6. 退出码表与 AI Agent 自动化决策策略

`gemlatch delegate` / `wait` 返回确定性退出码，AI Agent 应严格按退出码路由后续动作：

| 退出码 | 语义标识 | 含义 | AI Agent 推荐自动策略 |
|---|---|---|---|
| `0` | `completed` | 任务完成且通过全部验收门禁 | 解析 stdout JSON（检查 `isolation.artifact_status` 与 `merge_command`）并交付。 |
| `1` | `local_error` | 本地参数/IO/配置错误 | 检查 stderr 或开启 `--log-level debug` 修正调用参数，不要盲目重试。 |
| `2` | `failed` | 任务失败或验收重试耗尽 | 读取完整报告（`report_path`）分析失败原因，补充上下文后可 `--continue` 返工。 |
| `3` | `needs_input` | Gemini Web 提出阻塞问题 | 提取 `questions[]` 向人类确认，拿到答案后传 `--continue --review-feedback "..."`。 |
| `4` | `needs_human` | 需人工介入（登录失效 / CAPTCHA / Allow-Deny 审批卡） | **立即停止自动重试**，将 `novnc_url` 或原因汇报给人类处理。 |
| `5` | `timed_out` | 超过 `--timeout-sec` | 检查 `gemlatch task status`；若任务仍健康可调大 `--timeout-sec` 或拆分任务。 |
| `6` | `cancelled` | 任务被主动取消 | 结束流程。 |
| `7` | `completed_unreported` | 页面已停止生成但未调 `report_task_done` | 读取报告中回复摘要，决定是否 `--continue` 催促收尾。 |
| `10` | `gateway_unreachable` | 本地 MCP 网关 `:3006` 不可达 | 提示启动 `gemlatch --root <REPO> --enable-delegate` 或检查 `--port`。 |
| `11` | `workspace_conflict` | 工作区正被其他活跃任务占用或租约冲突 | 等待现有任务完成，或确认安全后传 `--force`。 |
| `12` | `cdp_unavailable` | 本地 Chrome CDP 或远端 Broker 不可达 | 运行 `gemlatch doctor --format json --log-level debug` 定位网络/隧道/Chrome 状态。 |
| `13` | `gate_mismatch` | 未满足 `--ui-mode` 或 `--web-model` 门禁 | 检查模型名称拼写或切换候选列表。 |
| `14` | `review_rejected` | `--cross-review --fail-on-review-blocker` 检出阻塞问题 | 读取评审意见并走返工流程。 |
| `15` | `rate_limited` | 模型触发限流（已写入跨机冷却表） | 换用候选列表中的其他模型，或等待 `retry_after_sec` 后重试。 |

---

## 7. Debug 日志诊断与 AI Skill 编写模板

### 7.1 故障排查命令速查

```powershell
# 1) 诊断全链路，开启 debug 级别并输出到日志文件（stdout 仍保持纯净 JSON）
gemlatch --log-level debug --log-file "$env:USERPROFILE\.config\gemlatch\logs\debug.log" doctor --format json

# 2) 查看主备 Broker 探测切换、HTTP 耗时与错误详情（排查 cloudflared 502/超时）
gemlatch --log-level debug research --prompt "test" --timeout-sec 120

# 3) 排查本地 MCP 网关收到的每个 HTTP 请求与状态码（/mcp/<key> 自动脱敏为 /mcp/[REDACTED]）
gemlatch --log-level debug --log-file "$env:USERPROFILE\.config\gemlatch\logs\gateway.log" --root . --enable-delegate
```

### 7.2 供 AI Agent 编写开发机 Skill 的最小规范

当 AI Agent 基于本文档生成 `SKILL.md` 时，建议内置以下四条黄金规则：

1. **先诊后派**：首次执行或遇到退出码 `10`/`12` 时，先运行 `gemlatch doctor --format json`，根据 JSON 诊断决定修复动作。
2. **优先独立工具**：纯调研用 `gemlatch research -o <file>`，纯生图用 `gemlatch imagine -o <file>`，不启动多余的本地 MCP 网关。
3. **代码委派默认隔离**：调用 `gemlatch delegate` 修改代码时，默认附加 `--isolate --format json --acceptance "preset:cargo_check"`（或项目对应验收预设），确保主工作区零污染；交付前校验 `isolation.artifact_status == "verified"`。
4. **退出码驱动分支**：严禁忽略非零退出码；遇到退出码 `4`（`needs_human`）或 `3`（`needs_input`）必须中止循环并清晰转交用户，遇到 `15`（`rate_limited`）切换备选模型或延后执行。

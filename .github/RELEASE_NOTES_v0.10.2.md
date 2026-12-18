# GemRelay v0.10.2

Patch release fixing `gemrelay research` Deep Research activation & report extraction, adding complete Broker-side offline MCP capability fallback, and eliminating the false-positive `doctor` tunnel warning in Reverse MCP Hub mode.

## Highlights

- **Deep Research Activation, Fail-Fast & Clean Report Extraction (PR #57)**
  - `activate_web_tool` now opens Gemini Web's dedicated **Tools** drawer (`toolbox-drawer`) first instead of the `+` Upload files menu, and strips Material icon ligatures when matching tool labels and the **Start research** confirmation button.
  - Both Broker (`src/broker/server.rs`) and local CDP (`src/web_tools.rs`) now fail fast (`502 web_tool_not_found`) when Deep Research cannot be activated, preventing silent fallback to a normal Gemini chat reply.
  - `read_deep_research_report` strictly prioritizes `.markdown` over outer toolbar panels, and strips UI chrome / Material icon ligatures (`prompt_suggestion`, `thumb_up`, etc.) from extracted reports and replies.
- **Broker-Side Offline Full MCP Fallback (PR #56)**
  - Mode A (`/mcp/{hub_key}`) now serves a complete MCP `initialize` handshake and full 17-tool `tools/list` catalog directly from the Broker when zero workstations are online, allowing Gemini Web MCP registration without keeping a workstation running.
  - Offline `tools/call` returns structured MCP `isError: true` guidance, and stale fallback sessions return HTTP `404` once a workstation connects so Gemini Web automatically re-initializes against the live workstation.
- **Fix False-Positive `doctor` Tunnel Warning (PR #55)**
  - `gemrelay doctor` now recognizes active Reverse MCP Hub connections via the remote Broker (`connected_agents > 0`) and reports `agents=<n>` in `remote_broker` output instead of warning about a missing local public tunnel.

---

# GemRelay v0.10.2（中文说明）

本次补丁版本修复了 `gemrelay research` 无法激活 Deep Research 及正文混入图标文本的问题，新增 Broker 侧离线完整 MCP 工具目录兜底，并消除反向 MCP 模式下 `gemrelay doctor` 的隧道误报。

## 更新亮点

- **修复 `gemrelay research` 激活失败、静默降级与正文抓取污染（PR #57）**
  - `activate_web_tool` 改为优先打开 Gemini Web 独立的 **Tools** 抽屉，找不到时才回退 `+` 上传文件菜单；匹配工具名称及「开始研究 / Start research」按钮时自动剥离 Material 图标文本。
  - 当 Deep Research 无法激活时，Broker 与本地 CDP 均直接失败快返（`502 web_tool_not_found`），不再静默降级为普通对话。
  - `read_deep_research_report` 优先提取 `.markdown` 正文节点，并移除外层工具栏及 `prompt_suggestion`、`thumb_up` 等 Material 图标连字。
- **Broker 侧离线完整 MCP 能力兜底（PR #56）**
  - Mode A（`/mcp/{hub_key}`）在所有开发机离线时，由 Broker 直接返回完整的 MCP `initialize` 握手与 17 个工具的 `tools/list` 目录，注册 Gemini Web MCP 时无需开发机常开。
  - 离线期间执行 `tools/call` 返回结构化 `isError: true` 提示；开发机上线后对旧的兜底会话返回 HTTP `404`，促使客户端自动重新握手并路由至真实开发机。
- **修复 `gemrelay doctor` 反向 MCP 模式下误报本地隧道缺失（PR #55）**
  - 识别远程 Broker 上已连接的反向 MCP Hub（`connected_agents > 0`），不再误报 `[WARN] tunnel`，并在 `remote_broker` 检查项中输出 `agents=<n>`。

> **升级提示**：本次 `research` 与离线 MCP 兜底逻辑均涉及 Broker 端，请同步升级 **Broker（Chrome 宿主机）** 与 **开发机** 两侧二进制。

## Verification / 校验

Verify downloaded archives against `SHA256SUMS.txt` and GitHub build provenance attestations (`gh attestation verify`).

use schemars::JsonSchema;
use serde::Deserialize;

use crate::git_diff::GitDiffArgs;
use crate::shell::Shell;
use crate::task_bus::ReportStatus;
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSnapshotArgs {
    pub subpath: Option<String>,
    pub depth: Option<u8>,
    pub max_entries: Option<usize>,
    /// Include a bounded read-only Git, manifest, and CI preflight summary.
    pub include_preflight: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeOutlineArgs {
    pub subpath: Option<String>,
    pub max_files: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeSearchArgs {
    pub pattern: String,
    pub subpath: Option<String>,
    pub glob: Option<String>,
    pub context: Option<u8>,
    pub max_hits: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadItem {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchReadArgs {
    pub items: Vec<ReadItem>,
}

/// A single heterogeneous read-only operation inside `batch_query`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BatchQueryOp {
    Search(CodeSearchArgs),
    Outline(CodeOutlineArgs),
    Read(BatchReadArgs),
    Snapshot(WorkspaceSnapshotArgs),
    GitDiff(GitDiffArgs),
}

/// Run up to 8 heterogeneous read-only operations in a single MCP roundtrip.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchQueryArgs {
    pub ops: Vec<BatchQueryOp>,
    /// Shared output byte cap across all ops (default: server response limit).
    pub max_total_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadImageArgs {
    pub path: String,
    /// Maximum image bytes to read (default 2 MiB, hard cap 8 MiB).
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchEdit {
    pub path: String,
    pub old_str: String,
    pub new_str: String,
    pub expect: Option<usize>,
    /// SHA-256 of the original on-disk bytes, as an 8–64 digit hexadecimal prefix.
    pub expected_sha256: Option<String>,
    /// Set to true to create a brand-new file (requires empty `old_str`, omitted `expect`, and a non-existent target path).
    #[serde(default)]
    pub create: bool,
}

/// One or more allowlist verification presets to run after `safe_patch` (max 3).
#[derive(Debug, Clone, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(untagged)]
pub enum VerifySpec {
    Single(String),
    Multiple(Vec<String>),
}

impl VerifySpec {
    pub fn presets(&self) -> Vec<&str> {
        match self {
            Self::Single(name) => vec![name.as_str()],
            Self::Multiple(names) => names.iter().map(String::as_str).collect(),
        }
    }
}

impl From<&str> for VerifySpec {
    fn from(value: &str) -> Self {
        Self::Single(value.to_owned())
    }
}

impl From<String> for VerifySpec {
    fn from(value: String) -> Self {
        Self::Single(value)
    }
}

impl From<Vec<String>> for VerifySpec {
    fn from(values: Vec<String>) -> Self {
        Self::Multiple(values)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SafePatchArgs {
    pub edits: Vec<PatchEdit>,
    /// Single preset name or array of up to 3 preset names to run sequentially.
    pub verify: Option<VerifySpec>,
    /// When true and `verify` fails, automatically restore the pre-patch snapshot in the same call.
    #[serde(default)]
    pub rollback_on_fail: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScopedExecArgs {
    pub preset: String,
    pub args: Option<Vec<String>>,
    pub timeout_ms: Option<u64>,
    /// Compact verbose test/build output post-redaction (cargo/pytest/go/tsc/npm/generic).
    #[serde(default)]
    pub compact: bool,
    /// Maximum characters for compacted output (300..=16000, default 4000).
    pub max_compact_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShellExecArgs {
    /// Unrestricted shell code, not confined to the workspace by the OS.
    pub command: String,
    /// Relative working directory, default workspace root.
    pub subpath: Option<String>,
    #[cfg_attr(windows, doc = "powershell (default), cmd, or sh.")]
    #[cfg_attr(not(windows), doc = "sh (default) or powershell (requires pwsh).")]
    pub shell: Option<Shell>,
    /// Default 60000; values above 300000 are capped; zero is rejected.
    pub timeout_ms: Option<u64>,
    /// Compact verbose test/build output post-redaction (cargo/pytest/go/tsc/npm/generic).
    #[serde(default)]
    pub compact: bool,
    /// Maximum characters for compacted output (300..=16000, default 4000).
    pub max_compact_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobSubmitArgs {
    /// Allowlist preset name to execute asynchronously.
    pub preset: String,
    pub args: Option<Vec<String>>,
    /// Execution timeout in ms (default 300000, max 600000).
    pub timeout_ms: Option<u64>,
    /// Long-poll wait in seconds (0..=25) before returning current job snapshot.
    #[serde(default)]
    pub wait_sec: u64,
    /// Compact verbose test/build output when job completes.
    #[serde(default)]
    pub compact: bool,
    pub max_compact_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobStatusArgs {
    pub job_id: String,
    /// Long-poll wait in seconds (0..=25) for completion.
    #[serde(default)]
    pub wait_sec: u64,
    #[serde(default)]
    pub stdout_offset: usize,
    #[serde(default)]
    pub stderr_offset: usize,
    #[serde(default)]
    pub compact: bool,
    pub max_compact_chars: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobListArgs {
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobCancelArgs {
    pub job_id: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RollbackLastArgs {
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetPendingTaskArgs {
    /// Optional task_id; omit to retrieve the active pending task.
    pub task_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportTaskDoneArgs {
    pub task_id: String,
    /// "completed" | "failed" | "needs_input"
    pub status: ReportStatus,
    /// Concise summary of results (truncated safely at 8 KiB).
    pub summary: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// Verification commands/results performed (e.g. cargo check / cargo test).
    pub verification: Option<String>,
    #[serde(default)]
    pub blockers: Vec<String>,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub risk_points: Vec<String>,
}

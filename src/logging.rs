//! Zero-dependency structured logging with level filtering, secret redaction,
//! and optional size-based log file rotation.
//!
//! Format: `[YYYY-MM-DDTHH:MM:SS.mmmZ] [LEVEL] [target] message`
//!
//! All emitted log lines are single-line sanitized and scrubbed against both
//! built-in credential patterns (`/mcp/<key>`, `Bearer <token>`, `token=...`)
//! and any dynamic runtime secrets registered via [`register_secret`].

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};

use regex::Regex;

use crate::clock::{SecondsFormat, Utc};

pub const DEFAULT_LOG_MAX_MB: u64 = 10;
pub const DEFAULT_LOG_BACKUPS: usize = 5;
const MIN_ROTATE_BYTES: u64 = 64 * 1024;
const MIN_REGISTERED_SECRET_LEN: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum LogLevel {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Ok(Self::Off),
            "error" | "err" | "1" => Ok(Self::Error),
            "warn" | "warning" | "2" => Ok(Self::Warn),
            "info" | "3" => Ok(Self::Info),
            "debug" | "4" => Ok(Self::Debug),
            "trace" | "5" => Ok(Self::Trace),
            other => Err(format!(
                "invalid log level '{other}': expected off, error, warn, info, debug, or trace"
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogConfig {
    pub level: LogLevel,
    pub file: Option<PathBuf>,
    pub max_file_bytes: u64,
    pub max_backups: usize,
    pub stderr: bool,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: LogLevel::Warn,
            file: None,
            max_file_bytes: DEFAULT_LOG_MAX_MB * 1024 * 1024,
            max_backups: DEFAULT_LOG_BACKUPS,
            stderr: true,
        }
    }
}

static MAX_LEVEL: AtomicU8 = AtomicU8::new(LogLevel::Warn as u8);
static STDERR_ENABLED: AtomicBool = AtomicBool::new(true);
static FILE_SINK: LazyLock<Mutex<Option<RotatingFile>>> = LazyLock::new(|| Mutex::new(None));
static REGISTERED_SECRETS: LazyLock<RwLock<Vec<String>>> =
    LazyLock::new(|| RwLock::new(Vec::new()));

struct RedactionPatterns {
    mcp_path: Regex,
    auth_bearer: Regex,
    bare_bearer: Regex,
    kv_secret: Regex,
}

static REDACT_PATTERNS: LazyLock<RedactionPatterns> = LazyLock::new(|| RedactionPatterns {
    mcp_path: Regex::new(r"/mcp/[A-Za-z0-9_-]{16,}").expect("valid mcp_path regex"),
    auth_bearer: Regex::new(r#"(?i)(authorization\s*[:=]\s*bearer\s+)[^\s"',;]+"#)
        .expect("valid auth_bearer regex"),
    bare_bearer: Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/=-]{16,}")
        .expect("valid bare_bearer regex"),
    kv_secret: Regex::new(
        r#"(?i)((?:token|secret|api[_-]?key|password)\s*[:=]\s*["']?)[^\s"',;&]{8,}"#,
    )
    .expect("valid kv_secret regex"),
});

struct RotatingFile {
    path: PathBuf,
    file: Option<File>,
    size: u64,
    max_bytes: u64,
    max_backups: usize,
}

impl RotatingFile {
    fn open(path: PathBuf, max_bytes: u64, max_backups: usize) -> io::Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = open_log_file(&path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let normalized_max = if max_bytes == 0 {
            0
        } else {
            max_bytes.max(MIN_ROTATE_BYTES)
        };
        Ok(Self {
            path,
            file: Some(file),
            size,
            max_bytes: normalized_max,
            max_backups,
        })
    }

    fn write_line(&mut self, line: &str) {
        let bytes = line.as_bytes();
        let needed = bytes.len() as u64 + 1;
        if self.max_bytes > 0 && self.size.saturating_add(needed) > self.max_bytes {
            self.rotate();
        }
        if self.file.is_none() {
            self.file = open_log_file(&self.path).ok();
            self.size = self
                .file
                .as_ref()
                .and_then(|f| f.metadata().ok())
                .map_or(0, |m| m.len());
        }
        if let Some(file) = self.file.as_mut()
            && file.write_all(bytes).is_ok()
            && file.write_all(b"\n").is_ok()
        {
            let _ = file.flush();
            self.size = self.size.saturating_add(needed);
        }
    }

    fn rotate(&mut self) {
        // Close the current handle before renaming (required on Windows).
        self.file = None;
        if self.max_backups > 0 {
            for idx in (1..self.max_backups).rev() {
                let src = rotated_path(&self.path, idx);
                let dst = rotated_path(&self.path, idx + 1);
                if src.exists() {
                    let _ = fs::remove_file(&dst);
                    let _ = fs::rename(&src, &dst);
                }
            }
            let first = rotated_path(&self.path, 1);
            if self.path.exists() {
                let _ = fs::remove_file(&first);
                let _ = fs::rename(&self.path, &first);
            }
        } else if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        self.file = open_log_file(&self.path).ok();
        self.size = 0;
    }
}

fn rotated_path(base: &Path, index: usize) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

fn open_log_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

/// Initialize global logging configuration. Safe to call multiple times (reconfigures).
pub fn init(config: LogConfig) -> io::Result<()> {
    MAX_LEVEL.store(config.level as u8, Ordering::Relaxed);
    STDERR_ENABLED.store(config.stderr, Ordering::Relaxed);
    let mut sink = FILE_SINK.lock().unwrap_or_else(|e| e.into_inner());
    *sink = match config.file {
        Some(path) => Some(RotatingFile::open(
            path,
            config.max_file_bytes,
            config.max_backups,
        )?),
        None => None,
    };
    Ok(())
}

/// Return the currently configured maximum log level.
pub fn max_level() -> LogLevel {
    match MAX_LEVEL.load(Ordering::Relaxed) {
        0 => LogLevel::Off,
        1 => LogLevel::Error,
        2 => LogLevel::Warn,
        3 => LogLevel::Info,
        4 => LogLevel::Debug,
        _ => LogLevel::Trace,
    }
}

/// Dynamically update the active maximum log level at runtime without restarting.
pub fn set_level(level: LogLevel) {
    MAX_LEVEL.store(level as u8, Ordering::Relaxed);
}

/// Fast-path level check before formatting log arguments.
#[inline]
pub fn enabled(level: LogLevel) -> bool {
    level != LogLevel::Off && (level as u8) <= MAX_LEVEL.load(Ordering::Relaxed)
}

/// Register a runtime secret (e.g., gateway key or broker token) so it is always
/// replaced with `[REDACTED]` in every log line.
pub fn register_secret(secret: &str) {
    let trimmed = secret.trim();
    if trimmed.len() < MIN_REGISTERED_SECRET_LEN {
        return;
    }
    let mut guard = REGISTERED_SECRETS
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if !guard.iter().any(|existing| existing == trimmed) {
        guard.push(trimmed.to_owned());
    }
}

/// Scrub secrets and collapse line breaks so every log entry is a single safe line.
pub fn sanitize_message(raw: &str) -> String {
    let mut out = raw.replace('\r', "").replace('\n', "\\n");
    if let Ok(secrets) = REGISTERED_SECRETS.read() {
        for secret in secrets.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), "[REDACTED]");
            }
        }
    }
    let patterns = &*REDACT_PATTERNS;
    if out.contains("/mcp/") {
        out = patterns
            .mcp_path
            .replace_all(&out, "/mcp/[REDACTED]")
            .into_owned();
    }
    out = patterns
        .auth_bearer
        .replace_all(&out, "${1}[REDACTED]")
        .into_owned();
    out = patterns
        .bare_bearer
        .replace_all(&out, "${1}[REDACTED]")
        .into_owned();
    out = patterns
        .kv_secret
        .replace_all(&out, "${1}[REDACTED]")
        .into_owned();
    out
}

/// Redact sensitive segments from an HTTP path before logging (e.g. `/mcp/<key>`).
pub fn redact_http_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/mcp/") {
        let suffix = rest.find('/').map_or("", |idx| &rest[idx..]);
        return format!("/mcp/[REDACTED]{suffix}");
    }
    sanitize_message(path)
}

/// Format and emit a structured log line if `level` is enabled.
pub fn log(level: LogLevel, target: &str, message: std::fmt::Arguments<'_>) {
    if !enabled(level) {
        return;
    }
    let ts = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let clean_msg = sanitize_message(&message.to_string());
    let line = format!("[{ts}] [{}] [{target}] {clean_msg}", level.as_str());
    if STDERR_ENABLED.load(Ordering::Relaxed) {
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "{line}");
    }
    if let Ok(mut sink) = FILE_SINK.lock()
        && let Some(file) = sink.as_mut()
    {
        file.write_line(&line);
    }
}

#[macro_export]
macro_rules! log_error {
    (target: $target:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($crate::logging::LogLevel::Error) {
            $crate::logging::log($crate::logging::LogLevel::Error, $target, format_args!($($arg)+));
        }
    };
    ($($arg:tt)+) => {
        $crate::log_error!(target: module_path!(), $($arg)+);
    };
}

#[macro_export]
macro_rules! log_warn {
    (target: $target:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($crate::logging::LogLevel::Warn) {
            $crate::logging::log($crate::logging::LogLevel::Warn, $target, format_args!($($arg)+));
        }
    };
    ($($arg:tt)+) => {
        $crate::log_warn!(target: module_path!(), $($arg)+);
    };
}

#[macro_export]
macro_rules! log_info {
    (target: $target:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($crate::logging::LogLevel::Info) {
            $crate::logging::log($crate::logging::LogLevel::Info, $target, format_args!($($arg)+));
        }
    };
    ($($arg:tt)+) => {
        $crate::log_info!(target: module_path!(), $($arg)+);
    };
}

#[macro_export]
macro_rules! log_debug {
    (target: $target:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($crate::logging::LogLevel::Debug) {
            $crate::logging::log($crate::logging::LogLevel::Debug, $target, format_args!($($arg)+));
        }
    };
    ($($arg:tt)+) => {
        $crate::log_debug!(target: module_path!(), $($arg)+);
    };
}

#[macro_export]
macro_rules! log_trace {
    (target: $target:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($crate::logging::LogLevel::Trace) {
            $crate::logging::log($crate::logging::LogLevel::Trace, $target, format_args!($($arg)+));
        }
    };
    ($($arg:tt)+) => {
        $crate::log_trace!(target: module_path!(), $($arg)+);
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_log_levels_case_insensitive() {
        assert_eq!(LogLevel::parse("OFF").unwrap(), LogLevel::Off);
        assert_eq!(LogLevel::parse("error").unwrap(), LogLevel::Error);
        assert_eq!(LogLevel::parse("Warning").unwrap(), LogLevel::Warn);
        assert_eq!(LogLevel::parse("info").unwrap(), LogLevel::Info);
        assert_eq!(LogLevel::parse("DEBUG").unwrap(), LogLevel::Debug);
        assert_eq!(LogLevel::parse("trace").unwrap(), LogLevel::Trace);
        assert!(LogLevel::parse("verbose").is_err());
    }

    #[test]
    fn sanitize_redacts_secrets_and_collapses_newlines() {
        register_secret("super_secret_runtime_token_12345");
        let raw = "GET /mcp/abcdefghijklmnopqrstuvwxyz123456\nAuthorization: Bearer my_secret_bearer_token_999\ntoken=super_secret_runtime_token_12345";
        let clean = sanitize_message(raw);
        assert!(!clean.contains('\n'));
        assert!(!clean.contains("abcdefghijklmnopqrstuvwxyz123456"));
        assert!(!clean.contains("my_secret_bearer_token_999"));
        assert!(!clean.contains("super_secret_runtime_token_12345"));
        assert!(clean.contains("/mcp/[REDACTED]"));
        assert!(clean.contains("[REDACTED]"));
    }

    #[test]
    fn redact_http_path_masks_mcp_key_segment() {
        assert_eq!(
            redact_http_path("/mcp/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
            "/mcp/[REDACTED]"
        );
        assert_eq!(
            redact_http_path("/mcp/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA/sse"),
            "/mcp/[REDACTED]/sse"
        );
        assert_eq!(redact_http_path("/health"), "/health");
    }

    #[test]
    fn rotating_file_rolls_over_when_exceeding_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("gemrelay.log");
        let mut sink = RotatingFile::open(log_path.clone(), MIN_ROTATE_BYTES, 3).unwrap();
        let line = "x".repeat(4096);
        for _ in 0..25 {
            sink.write_line(&line);
        }
        assert!(log_path.exists());
        assert!(rotated_path(&log_path, 1).exists());
    }
}

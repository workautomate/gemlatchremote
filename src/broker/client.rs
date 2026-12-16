//! Pure-Rust HTTP/1.1 client (plus zero-crate `curl` TLS transport for `https://`)
//! for talking to a remote `gemlatch broker` (e.g. behind `cloudflared` or `Caddy`,
//! or over a private Tailscale / WireGuard / LAN link) with Bearer token auth.
//!
//! Deliberately separate from `crate::local_http` so the loopback-only invariant
//! for local gateway control & local Chrome CDP remains untouched.

use std::io::{self, Write};
use std::process::Stdio;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

use super::protocol::*;

const MAX_RESPONSE_HEADERS: usize = 64 * 1024;
const MAX_RESPONSE_BODY: usize = 16 * 1024 * 1024;

static DEFAULT_CF_ACCESS: LazyLock<RwLock<(Option<String>, Option<String>)>> =
    LazyLock::new(|| RwLock::new((None, None)));

/// Configure process-wide Cloudflare Access Service Token headers attached to
/// outgoing remote Broker requests (`CF-Access-Client-Id` & `CF-Access-Client-Secret`).
pub fn set_default_cf_access(client_id: Option<&str>, client_secret: Option<&str>) {
    let id = client_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let secret = client_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(s) = &secret {
        crate::logging::register_secret(s);
    }
    let mut guard = DEFAULT_CF_ACCESS
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *guard = (id, secret);
}

fn current_default_cf_access() -> (Option<String>, Option<String>) {
    let env_id = std::env::var("GEMLATCH_CF_ACCESS_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let env_secret = std::env::var("GEMLATCH_CF_ACCESS_CLIENT_SECRET")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if env_id.is_some() && env_secret.is_some() {
        if let Some(s) = &env_secret {
            crate::logging::register_secret(s);
        }
        return (env_id, env_secret);
    }
    DEFAULT_CF_ACCESS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[derive(Debug, Error)]
pub enum BrokerClientError {
    #[error(
        "invalid broker url '{0}': expected host:port, http://host[:port], or https://host[:port]"
    )]
    InvalidUrl(String),
    #[error("broker I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("broker request timed out after {0} ms")]
    Timeout(u64),
    #[error("malformed HTTP response from broker: {0}")]
    Protocol(String),
    #[error("broker HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
}

impl BrokerClientError {
    /// Returns true for transient transport, timeout, or reverse-proxy errors
    /// (`cloudflared` / `Caddy` HTTP 502/503/504/520..=524) safe to retry for
    /// idempotent requests.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Io(_) | Self::Timeout(_) => true,
            Self::HttpStatus { status, .. } => matches!(*status, 502 | 503 | 504 | 520..=524),
            _ => false,
        }
    }
}

/// Compute exponential backoff (`min(cap_ms, base_ms * 2^attempt)`) with ±30%
/// random jitter to smooth reconnect bursts across reverse proxies.
pub fn retry_backoff_with_jitter(attempt: usize, base_ms: u64, cap_ms: u64) -> Duration {
    let shift = attempt.min(10) as u32;
    let exp = base_ms.saturating_mul(1u64 << shift).min(cap_ms.max(1));
    let spread = (exp * 30) / 100;
    if spread == 0 {
        return Duration::from_millis(exp.max(1));
    }
    let mut bytes = [0u8; 8];
    rand::fill(&mut bytes);
    let span = spread.saturating_mul(2).saturating_add(1);
    let offset = u64::from_le_bytes(bytes) % span;
    let jittered = exp.saturating_sub(spread).saturating_add(offset);
    Duration::from_millis(jittered.max(1))
}

#[derive(Clone, Debug)]
pub struct BrokerClient {
    use_tls: bool,
    host: String,
    port: u16,
    base_path: String,
    token: String,
    cf_access_client_id: Option<String>,
    cf_access_client_secret: Option<String>,
}

impl BrokerClient {
    /// Parse a broker endpoint such as `https://broker.example.com`, `http://broker.internal:3007`,
    /// or `broker.internal:3007`.
    pub fn new(raw_url: &str, token: impl Into<String>) -> Result<Self, BrokerClientError> {
        let trimmed = raw_url.trim().trim_end_matches('/');
        if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(BrokerClientError::InvalidUrl(raw_url.to_owned()));
        }
        let token_str = token.into();
        if token_str.chars().any(|c| c.is_control()) {
            return Err(BrokerClientError::Protocol(
                "broker token must not contain control characters".into(),
            ));
        }

        let (use_tls, default_port, without_scheme) =
            if let Some(rest) = trimmed.strip_prefix("https://") {
                (true, Some(443), rest)
            } else if let Some(rest) = trimmed.strip_prefix("http://") {
                (false, Some(80), rest)
            } else if trimmed.contains("://") {
                return Err(BrokerClientError::InvalidUrl(raw_url.to_owned()));
            } else {
                (false, None, trimmed)
            };

        let (authority, base_path) = match without_scheme.find('/') {
            Some(idx) => (&without_scheme[..idx], without_scheme[idx..].to_owned()),
            None => (without_scheme, String::new()),
        };
        if authority.contains('@') {
            return Err(BrokerClientError::InvalidUrl(raw_url.to_owned()));
        }
        let (host, port) = parse_host_port(authority, default_port)
            .ok_or_else(|| BrokerClientError::InvalidUrl(raw_url.to_owned()))?;
        crate::logging::register_secret(&token_str);
        let (cf_access_client_id, cf_access_client_secret) = current_default_cf_access();
        Ok(Self {
            use_tls,
            host,
            port,
            base_path,
            token: token_str,
            cf_access_client_id,
            cf_access_client_secret,
        })
    }

    /// Override Cloudflare Access Service Token headers for this client instance.
    pub fn with_cf_access(
        mut self,
        client_id: Option<String>,
        client_secret: Option<String>,
    ) -> Self {
        let id = client_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let secret = client_secret
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(s) = &secret {
            crate::logging::register_secret(s);
        }
        self.cf_access_client_id = id;
        self.cf_access_client_secret = secret;
        self
    }

    pub async fn set_log_level(
        &self,
        level: &str,
        timeout: Duration,
    ) -> Result<SetLogLevelResponse, BrokerClientError> {
        self.request_json(
            "POST",
            "/broker/v1/log-level",
            Some(&SetLogLevelRequest {
                level: level.to_owned(),
            }),
            timeout,
        )
        .await
    }

    pub async fn health(
        &self,
        timeout: Duration,
    ) -> Result<BrokerHealthResponse, BrokerClientError> {
        self.request_json("GET", "/broker/v1/health", Option::<&()>::None, timeout)
            .await
    }

    pub async fn ready(
        &self,
        timeout: Duration,
    ) -> Result<BrokerHealthResponse, BrokerClientError> {
        self.request_json("GET", "/broker/v1/ready", Option::<&()>::None, timeout)
            .await
    }

    pub async fn cooldowns(
        &self,
        timeout: Duration,
    ) -> Result<CooldownsResponse, BrokerClientError> {
        self.request_json("GET", "/broker/v1/cooldowns", Option::<&()>::None, timeout)
            .await
    }

    pub async fn report_cooldown(
        &self,
        req: &ReportCooldownRequest,
        timeout: Duration,
    ) -> Result<CooldownsResponse, BrokerClientError> {
        self.request_json("POST", "/broker/v1/cooldowns", Some(req), timeout)
            .await
    }

    pub async fn acquire_session(
        &self,
        req: &AcquireSessionRequest,
        timeout: Duration,
    ) -> Result<AcquireSessionResponse, BrokerClientError> {
        self.request_json("POST", "/broker/v1/sessions", Some(req), timeout)
            .await
    }

    pub async fn probe_session(
        &self,
        session_id: &str,
        include_reply: bool,
        timeout: Duration,
    ) -> Result<ProbeSessionResponse, BrokerClientError> {
        self.probe_session_with_options(session_id, include_reply, false, timeout)
            .await
    }

    pub async fn probe_session_with_options(
        &self,
        session_id: &str,
        include_reply: bool,
        deep_research: bool,
        timeout: Duration,
    ) -> Result<ProbeSessionResponse, BrokerClientError> {
        validate_session_id(session_id)?;
        let path = format!(
            "/broker/v1/sessions/{session_id}/probe?include_reply={}&deep_research={}",
            if include_reply { "true" } else { "false" },
            if deep_research { "true" } else { "false" }
        );
        self.request_json("GET", &path, Option::<&()>::None, timeout)
            .await
    }

    pub async fn confirm_research(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<ConfirmResearchResponse, BrokerClientError> {
        validate_session_id(session_id)?;
        let path = format!("/broker/v1/sessions/{session_id}/confirm-research");
        self.request_json("POST", &path, Option::<&()>::None, timeout)
            .await
    }

    pub async fn extract_images(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<ExtractImagesResponse, BrokerClientError> {
        validate_session_id(session_id)?;
        let path = format!("/broker/v1/sessions/{session_id}/images");
        self.request_json("GET", &path, Option::<&()>::None, timeout)
            .await
    }

    pub async fn nudge_session(
        &self,
        session_id: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<NudgeSessionResponse, BrokerClientError> {
        validate_session_id(session_id)?;
        let path = format!("/broker/v1/sessions/{session_id}/nudge");
        self.request_json(
            "POST",
            &path,
            Some(&NudgeSessionRequest {
                text: text.to_owned(),
            }),
            timeout,
        )
        .await
    }

    pub async fn release_session(
        &self,
        session_id: &str,
        close_tab: bool,
        timeout: Duration,
    ) -> Result<ReleaseSessionResponse, BrokerClientError> {
        validate_session_id(session_id)?;
        let path = format!(
            "/broker/v1/sessions/{session_id}?close_tab={}",
            if close_tab { "true" } else { "false" }
        );
        self.request_json("DELETE", &path, Option::<&()>::None, timeout)
            .await
    }

    async fn request_json<B: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        timeout: Duration,
    ) -> Result<R, BrokerClientError> {
        let encoded = match body {
            Some(val) => Some(serde_json::to_string(val)?),
            None => None,
        };
        let full_path = format!("{}{}", self.base_path, path);
        let transport = if self.use_tls { "https" } else { "http" };
        let started = std::time::Instant::now();
        crate::log_debug!(
            target: "gemlatch::broker::client",
            "-> {method} {transport}://{}:{}{full_path} (timeout={}ms)",
            self.host,
            self.port,
            timeout.as_millis()
        );
        let (status, resp_body) = match self
            .request_raw(method, &full_path, encoded.as_deref(), timeout)
            .await
        {
            Ok(res) => res,
            Err(err) => {
                crate::log_warn!(
                    target: "gemlatch::broker::client",
                    "<- {method} {transport}://{}:{}{full_path} failed after {}ms: {err}",
                    self.host,
                    self.port,
                    started.elapsed().as_millis()
                );
                return Err(err);
            }
        };
        crate::log_debug!(
            target: "gemlatch::broker::client",
            "<- {method} {transport}://{}:{}{full_path} status={status} bytes={} ({}ms)",
            self.host,
            self.port,
            resp_body.len(),
            started.elapsed().as_millis()
        );
        if !(200..300).contains(&status) {
            return Err(BrokerClientError::HttpStatus {
                status,
                body: resp_body,
            });
        }
        Ok(serde_json::from_str(&resp_body)?)
    }

    async fn request_raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, String), BrokerClientError> {
        if path.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(BrokerClientError::Protocol(
                "broker request path contains invalid characters".into(),
            ));
        }
        if self.use_tls {
            return self.request_raw_https(method, path, body, timeout).await;
        }

        let timeout_ms = timeout.as_millis() as u64;
        let host = self.host.clone();
        let port = self.port;
        let token = self.token.clone();
        let cf_id = self.cf_access_client_id.clone();
        let cf_secret = self.cf_access_client_secret.clone();
        let body_owned = body.map(str::to_owned);
        let path_owned = path.to_owned();
        let method_owned = method.to_owned();

        let fut = async move {
            let mut stream = TcpStream::connect((host.as_str(), port)).await?;
            let host_header = if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            };
            let mut req = format!(
                "{method_owned} {path_owned} HTTP/1.1\r\n\
                 Host: {host_header}\r\n\
                 Authorization: Bearer {token}\r\n\
                 Accept: application/json\r\n\
                 Connection: close\r\n"
            );
            if let (Some(id), Some(secret)) = (&cf_id, &cf_secret) {
                req.push_str(&format!(
                    "CF-Access-Client-Id: {id}\r\nCF-Access-Client-Secret: {secret}\r\n"
                ));
            }
            if let Some(payload) = &body_owned {
                req.push_str(&format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
                    payload.len()
                ));
            } else {
                req.push_str("\r\n");
            }
            stream.write_all(req.as_bytes()).await?;
            stream.flush().await?;
            read_http_response(&mut stream).await
        };

        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| BrokerClientError::Timeout(timeout_ms))?
    }

    async fn request_raw_https(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, String), BrokerClientError> {
        let timeout_ms = timeout.as_millis() as u64;
        let authority = match (self.host.contains(':'), self.port == 443) {
            (true, true) => format!("[{}]", self.host),
            (true, false) => format!("[{}]:{}", self.host, self.port),
            (false, true) => self.host.clone(),
            (false, false) => format!("{}:{}", self.host, self.port),
        };
        let url = format!("https://{authority}{path}");

        // Pass the Bearer token via an ephemeral 0600 curl config file (`-K`) so it
        // never appears in process command-line arguments (`ps`).
        let mut cfg_file = NamedTempFile::new()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = cfg_file
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let escaped_token = self.token.replace('\\', "\\\\").replace('"', "\\\"");
        writeln!(
            cfg_file,
            "header = \"Authorization: Bearer {escaped_token}\""
        )?;
        if let (Some(id), Some(secret)) =
            (&self.cf_access_client_id, &self.cf_access_client_secret)
        {
            let escaped_id = id.replace('\\', "\\\\").replace('"', "\\\"");
            let escaped_secret = secret.replace('\\', "\\\\").replace('"', "\\\"");
            writeln!(cfg_file, "header = \"CF-Access-Client-Id: {escaped_id}\"")?;
            writeln!(
                cfg_file,
                "header = \"CF-Access-Client-Secret: {escaped_secret}\""
            )?;
        }
        cfg_file.flush()?;

        let max_time_sec = timeout.as_secs().max(1);
        let connect_timeout_sec = max_time_sec.clamp(1, 15);
        let mut cmd = Command::new("curl");
        cmd.arg("-sS")
            .arg("-X")
            .arg(method)
            .arg("-K")
            .arg(cfg_file.path())
            .arg("-H")
            .arg("Accept: application/json")
            .arg("-w")
            .arg("\n%{http_code}")
            .arg("--max-time")
            .arg(max_time_sec.to_string())
            .arg("--connect-timeout")
            .arg(connect_timeout_sec.to_string());
        if body.is_some() {
            cmd.arg("-H")
                .arg("Content-Type: application/json")
                .arg("--data-binary")
                .arg("@-");
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.arg("--")
            .arg(&url)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|e| {
            BrokerClientError::Io(io::Error::new(
                e.kind(),
                format!("failed to launch system 'curl' for HTTPS broker request: {e}"),
            ))
        })?;

        if let Some(payload) = body
            && let Some(mut stdin) = child.stdin.take()
        {
            stdin.write_all(payload.as_bytes()).await?;
            stdin.shutdown().await?;
        }

        let output = tokio::time::timeout(
            timeout.saturating_add(Duration::from_secs(2)),
            child.wait_with_output(),
        )
        .await
        .map_err(|_| BrokerClientError::Timeout(timeout_ms))??;

        drop(cfg_file);

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if output.status.code() == Some(28) {
                return Err(BrokerClientError::Timeout(timeout_ms));
            }
            return Err(BrokerClientError::Io(io::Error::other(format!(
                "curl HTTPS request failed (exit {:?}): {stderr}",
                output.status.code()
            ))));
        }

        if output.stdout.len() > MAX_RESPONSE_BODY + 16 {
            return Err(BrokerClientError::Protocol(
                "response exceeds 16 MiB".into(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let Some((resp_body, code_str)) = stdout.rsplit_once('\n') else {
            return Err(BrokerClientError::Protocol(
                "missing HTTP status trailer from curl".into(),
            ));
        };
        let status = code_str.trim().parse::<u16>().map_err(|_| {
            BrokerClientError::Protocol(format!("invalid HTTP status '{code_str}'"))
        })?;
        if status == 0 {
            return Err(BrokerClientError::Protocol(
                "curl returned HTTP status 000 (connection failed)".into(),
            ));
        }
        Ok((status, resp_body.to_owned()))
    }
}

fn validate_session_id(session_id: &str) -> Result<(), BrokerClientError> {
    if session_id.is_empty()
        || session_id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err(BrokerClientError::Protocol(format!(
            "invalid broker session_id '{session_id}'"
        )));
    }
    Ok(())
}

fn parse_host_port(authority: &str, default_port: Option<u16>) -> Option<(String, u16)> {
    if authority.is_empty() {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            return None;
        }
        let after = &rest[end + 1..];
        if after.is_empty() {
            return Some((host.to_owned(), default_port?));
        }
        let port_str = after.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_owned(), port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_owned(), port));
    }
    Some((authority.to_owned(), default_port?))
}

async fn read_http_response(stream: &mut TcpStream) -> Result<(u16, String), BrokerClientError> {
    let mut buf = Vec::new();
    let mut tmp = vec![0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(BrokerClientError::Protocol(
                "connection closed before HTTP headers completed".into(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_RESPONSE_HEADERS {
            return Err(BrokerClientError::Protocol(
                "HTTP headers exceed 64 KiB".into(),
            ));
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| BrokerClientError::Protocol("missing HTTP status code".into()))?;

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in head.lines().skip(1) {
        if let Some((name, val)) = line.split_once(':') {
            let lower = name.trim().to_ascii_lowercase();
            if lower == "content-length" {
                content_length = val.trim().parse::<usize>().ok();
            } else if lower == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
        }
    }

    let mut body = buf.split_off(header_end + 4);
    if is_chunked {
        loop {
            if chunked_body_complete(&body)? {
                break;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                if !chunked_body_complete(&body)? {
                    return Err(BrokerClientError::Protocol(
                        "truncated chunked HTTP response body".into(),
                    ));
                }
                break;
            }
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_RESPONSE_BODY {
                return Err(BrokerClientError::Protocol(
                    "response exceeds 16 MiB".into(),
                ));
            }
        }
        let decoded = decode_chunked(&body)?;
        return Ok((status, String::from_utf8_lossy(&decoded).into_owned()));
    }

    if let Some(expected) = content_length {
        if expected > MAX_RESPONSE_BODY {
            return Err(BrokerClientError::Protocol(
                "response exceeds 16 MiB".into(),
            ));
        }
        while body.len() < expected {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(BrokerClientError::Protocol(format!(
                    "truncated HTTP response body: expected {expected} bytes, got {}",
                    body.len()
                )));
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(expected);
    } else {
        loop {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_RESPONSE_BODY {
                return Err(BrokerClientError::Protocol(
                    "response exceeds 16 MiB".into(),
                ));
            }
        }
    }

    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

fn chunked_body_complete(raw: &[u8]) -> Result<bool, BrokerClientError> {
    let mut pos = 0;
    loop {
        let Some(crlf) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Ok(false);
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + crlf])
            .map_err(|_| BrokerClientError::Protocol("invalid chunk size UTF-8".into()))?;
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| BrokerClientError::Protocol(format!("invalid chunk size '{hex}'")))?;
        pos += crlf + 2;
        if size == 0 {
            let rest = &raw[pos..];
            if rest.starts_with(b"\r\n") || rest.windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(true);
            }
            return Ok(false);
        }
        let Some(next_pos) = pos.checked_add(size).and_then(|p| p.checked_add(2)) else {
            return Err(BrokerClientError::Protocol("chunk size overflow".into()));
        };
        if next_pos > raw.len() {
            return Ok(false);
        }
        if &raw[pos + size..next_pos] != b"\r\n" {
            return Err(BrokerClientError::Protocol(
                "missing CRLF after chunk payload".into(),
            ));
        }
        pos = next_pos;
    }
}

fn decode_chunked(raw: &[u8]) -> Result<Vec<u8>, BrokerClientError> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < raw.len() {
        let Some(crlf) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + crlf])
            .map_err(|_| BrokerClientError::Protocol("invalid chunk size UTF-8".into()))?;
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| BrokerClientError::Protocol(format!("invalid chunk size '{hex}'")))?;
        pos += crlf + 2;
        if size == 0 {
            break;
        }
        if pos + size > raw.len() {
            return Err(BrokerClientError::Protocol("truncated chunk body".into()));
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Ok(out)
}

/// Choose between a preferred primary broker URL (typically a fast LAN address)
/// and an optional fallback URL (typically a public Cloudflare Tunnel / Caddy
/// HTTPS endpoint). Probes the primary `/broker/v1/health` with a short timeout;
/// falls back seamlessly when the primary is unreachable.
pub async fn resolve_reachable_broker_url(
    primary: Option<String>,
    fallback: Option<String>,
    token: Option<&str>,
    probe_timeout: Duration,
) -> Option<String> {
    let primary = primary
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let fallback = fallback
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let Some(primary_url) = primary else {
        return fallback;
    };
    let Some(fallback_url) = fallback else {
        return Some(primary_url);
    };
    if primary_url == fallback_url {
        return Some(primary_url);
    }
    let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) else {
        return Some(primary_url);
    };
    match BrokerClient::new(&primary_url, tok) {
        Ok(client) => match client.health(probe_timeout).await {
            Ok(_) => {
                crate::log_debug!(
                    target: "gemlatch::broker::client",
                    "primary broker {primary_url} is reachable"
                );
                Some(primary_url)
            }
            Err(err) => {
                crate::log_warn!(
                    target: "gemlatch::broker::client",
                    "primary broker {primary_url} unreachable ({err}); falling back to {fallback_url}"
                );
                Some(fallback_url)
            }
        },
        Err(err) => {
            crate::log_warn!(
                target: "gemlatch::broker::client",
                "primary broker {primary_url} invalid ({err}); falling back to {fallback_url}"
            );
            Some(fallback_url)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_chunked_does_not_truncate_on_embedded_zero_crlf_crlf() {
        let payload = b"{\"text\":\"prefix 0\r\n\r\n suffix\"}";
        let mut wire = format!("{:x}\r\n", payload.len()).into_bytes();
        wire.extend_from_slice(payload);
        wire.extend_from_slice(b"\r\n");

        // Partial stream containing `0\r\n\r\n` inside chunk data must NOT be treated as complete.
        assert!(!chunked_body_complete(&wire).unwrap());

        wire.extend_from_slice(b"0\r\n\r\n");
        assert!(chunked_body_complete(&wire).unwrap());
        assert_eq!(decode_chunked(&wire).unwrap(), payload);
    }

    #[test]
    fn https_url_parsing_and_header_injection_guards() {
        let c1 = BrokerClient::new("https://broker.example.com", "tok").unwrap();
        assert!(c1.use_tls);
        assert_eq!(c1.host, "broker.example.com");
        assert_eq!(c1.port, 443);

        let c2 = BrokerClient::new("https://broker.example.com:8443/prefix/", "tok").unwrap();
        assert!(c2.use_tls);
        assert_eq!(c2.port, 8443);
        assert_eq!(c2.base_path, "/prefix");

        let c3 = BrokerClient::new("http://127.0.0.1", "tok").unwrap();
        assert!(!c3.use_tls);
        assert_eq!(c3.port, 80);

        assert!(BrokerClient::new("ftp://broker.example.com:3007", "tok").is_err());
        assert!(
            BrokerClient::new("http://broker.example.com:3007", "tok\r\nX-Injected: 1").is_err()
        );
        assert!(validate_session_id("brk_abc123").is_ok());
        assert!(validate_session_id("brk_abc\r\n").is_err());
        assert!(validate_session_id("../evil").is_err());
    }

    #[test]
    fn retry_classification_and_jitter_bounds() {
        assert!(BrokerClientError::Timeout(1000).is_retryable());
        assert!(BrokerClientError::Io(io::Error::other("reset")).is_retryable());
        for status in [502, 503, 504, 520, 522, 524] {
            assert!(
                BrokerClientError::HttpStatus {
                    status,
                    body: String::new(),
                }
                .is_retryable()
            );
        }
        for status in [400, 401, 404, 409, 422, 429, 500] {
            assert!(
                !BrokerClientError::HttpStatus {
                    status,
                    body: String::new(),
                }
                .is_retryable()
            );
        }
        for _ in 0..32 {
            let d = retry_backoff_with_jitter(1, 500, 4000);
            assert!(d >= Duration::from_millis(700) && d <= Duration::from_millis(1300));
        }
    }
}

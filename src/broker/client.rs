//! Pure-Rust HTTP/1.1 client for talking to a remote `gemlatch broker` over
//! a private network (Tailscale / WireGuard / LAN) with Bearer token auth.
//!
//! Deliberately separate from `crate::local_http` so the loopback-only invariant
//! for local gateway control & local Chrome CDP remains untouched.

use std::io;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::protocol::*;

const MAX_RESPONSE_HEADERS: usize = 64 * 1024;
const MAX_RESPONSE_BODY: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum BrokerClientError {
    #[error("invalid broker url '{0}': expected host:port or http://host:port")]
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

#[derive(Clone, Debug)]
pub struct BrokerClient {
    host: String,
    port: u16,
    base_path: String,
    token: String,
}

impl BrokerClient {
    /// Parse a broker endpoint such as `broker.internal:3007` or `http://broker.internal:3007`.
    pub fn new(raw_url: &str, token: impl Into<String>) -> Result<Self, BrokerClientError> {
        let trimmed = raw_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(BrokerClientError::InvalidUrl(raw_url.to_owned()));
        }
        let without_scheme = if let Some(rest) = trimmed.strip_prefix("http://") {
            rest
        } else if trimmed.starts_with("https://") {
            return Err(BrokerClientError::InvalidUrl(format!(
                "{raw_url} (use http:// over Tailscale/WireGuard or terminate TLS locally)"
            )));
        } else {
            trimmed
        };
        let (authority, base_path) = match without_scheme.find('/') {
            Some(idx) => (&without_scheme[..idx], without_scheme[idx..].to_owned()),
            None => (without_scheme, String::new()),
        };
        if authority.contains('@') {
            return Err(BrokerClientError::InvalidUrl(raw_url.to_owned()));
        }
        let (host, port) = parse_host_port(authority)
            .ok_or_else(|| BrokerClientError::InvalidUrl(raw_url.to_owned()))?;
        Ok(Self {
            host,
            port,
            base_path,
            token: token.into(),
        })
    }

    pub async fn health(
        &self,
        timeout: Duration,
    ) -> Result<BrokerHealthResponse, BrokerClientError> {
        self.request_json("GET", "/broker/v1/health", Option::<&()>::None, timeout)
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
        let path = format!(
            "/broker/v1/sessions/{session_id}/probe?include_reply={}",
            if include_reply { "true" } else { "false" }
        );
        self.request_json("GET", &path, Option::<&()>::None, timeout)
            .await
    }

    pub async fn nudge_session(
        &self,
        session_id: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<NudgeSessionResponse, BrokerClientError> {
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
        let (status, resp_body) = self
            .request_raw(method, &full_path, encoded.as_deref(), timeout)
            .await?;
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
        let timeout_ms = timeout.as_millis() as u64;
        let host = self.host.clone();
        let port = self.port;
        let token = self.token.clone();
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
}

fn parse_host_port(authority: &str) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port_str = after.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_owned(), port));
    }
    let (host, port_str) = authority.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    Some((host.to_owned(), port))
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
            if body.windows(5).any(|w| w == b"0\r\n\r\n") {
                break;
            }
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

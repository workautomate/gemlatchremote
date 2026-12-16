//! Workstation-side outbound Reverse MCP WebSocket client (`gemlatch --connect-broker`).
//!
//! Establishes a persistent full-duplex `ws://` / `wss://` (rustls) connection to
//! `gemlatch broker` (`GET /broker/v1/agent-ws`) and forwards tunneled MCP HTTP requests
//! strictly to the local loopback gateway (`http://127.0.0.1:<local_port>/mcp/<local_mcp_key>`),
//! streaming response chunks back over raw Binary WebSocket frames with zero Base64 overhead.
//!
//! Security invariants:
//! - Outbound-only from the workstation (no inbound ports or per-workstation cloudflared needed).
//! - Hardcoded local target path `/mcp/<local_mcp_key>` — `/local/*` and `/pair/*` are unreachable.
//! - Hop-by-hop and proxy/auth headers are stripped before forwarding.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::CancellationToken;

use super::client::{BrokerClient, resolve_reachable_broker_url, retry_backoff_with_jitter};
use super::tunnel::{
    ChunkKind, DEFAULT_MAX_INFLIGHT, HEARTBEAT_TIMEOUT_SEC, MAX_HUB_MCP_BODY_BYTES,
    MAX_WS_FRAME_BYTES, TUNNEL_CHUNK_RAW_BYTES, TUNNEL_PROTOCOL_VERSION, TUNNEL_QUEUE_CAPACITY,
    TunnelControlFrame, TunnelHeader, decode_binary_chunk, encode_binary_chunk,
    is_hop_by_hop_header,
};

const LOCAL_MCP_HEAD_TIMEOUT: Duration = Duration::from_secs(120);
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

static LOCAL_MCP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(32)
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_nodelay(true)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("gemlatch/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("reqwest local MCP client must initialize")
});

#[derive(Clone, Debug)]
pub struct AgentTunnelConfig {
    /// Primary remote Chrome Broker URL (e.g. `https://broker.example.com` or `http://192.168.1.10:3007`).
    pub broker_url: String,
    /// Optional fallback broker URL when `broker_url` is unreachable.
    pub broker_fallback_url: Option<String>,
    /// 43-char 256-bit Bearer token matching the broker's `broker.token`.
    pub broker_token: String,
    /// Logical workstation identifier (e.g. `dev-win-01`).
    pub client_id: String,
    /// Optional Gemini Web `@mention` name associated with this workstation.
    pub mention: Option<String>,
    /// Optional short workspace hint (basename only, never full sensitive paths).
    pub workspace_hint: Option<String>,
    /// Local loopback MCP gateway port on `127.0.0.1`.
    pub local_port: u16,
    /// Local MCP secret key (`secret.key`) used strictly for `http://127.0.0.1:<port>/mcp/<key>`.
    pub local_mcp_key: String,
    /// Maximum concurrent in-flight tunneled MCP requests (default 64).
    pub max_inflight: usize,
}

struct PendingIncomingRequest {
    method: String,
    query: Option<String>,
    headers: Vec<TunnelHeader>,
    body: Vec<u8>,
    permit: OwnedSemaphorePermit,
}

/// Run the outbound reverse MCP WebSocket tunnel loop until `shutdown` is cancelled.
pub async fn run_agent_tunnel(config: AgentTunnelConfig, shutdown: CancellationToken) {
    crate::logging::register_secret(&config.broker_token);
    crate::logging::register_secret(&config.local_mcp_key);

    let max_inflight = if config.max_inflight == 0 {
        DEFAULT_MAX_INFLIGHT
    } else {
        config.max_inflight.clamp(1, 256)
    };
    let mut attempt: usize = 0;

    loop {
        if shutdown.is_cancelled() {
            break;
        }

        let effective_url = if config.broker_fallback_url.is_some() {
            resolve_reachable_broker_url(
                Some(config.broker_url.clone()),
                config.broker_fallback_url.clone(),
                Some(&config.broker_token),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or_else(|| config.broker_url.clone())
        } else {
            config.broker_url.clone()
        };

        let client = match BrokerClient::new(&effective_url, config.broker_token.clone()) {
            Ok(c) => c,
            Err(err) => {
                crate::log_error!(
                    target: "gemlatch::agent_tunnel",
                    "invalid broker URL '{effective_url}': {err}"
                );
                let delay = retry_backoff_with_jitter(attempt, 1_000, 30_000);
                attempt = attempt.saturating_add(1);
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = tokio::time::sleep(delay) => continue,
                }
            }
        };

        let mut reset_backoff = false;
        match run_single_ws_session(
            &config,
            &client,
            max_inflight,
            &shutdown,
            &mut reset_backoff,
        )
        .await
        {
            Ok(()) => {
                if shutdown.is_cancelled() {
                    break;
                }
                crate::log_warn!(
                    target: "gemlatch::agent_tunnel",
                    "broker WebSocket tunnel closed; reconnecting"
                );
            }
            Err(err) => {
                if shutdown.is_cancelled() {
                    break;
                }
                crate::log_warn!(
                    target: "gemlatch::agent_tunnel",
                    "broker WebSocket tunnel error: {err}; reconnecting"
                );
            }
        }

        if reset_backoff {
            attempt = 0;
        }
        let delay = retry_backoff_with_jitter(attempt, 1_000, 30_000);
        attempt = attempt.saturating_add(1);
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

async fn run_single_ws_session(
    config: &AgentTunnelConfig,
    broker: &BrokerClient,
    max_inflight: usize,
    shutdown: &CancellationToken,
    reset_backoff: &mut bool,
) -> Result<(), String> {
    let ws_url = broker
        .ws_endpoint_url("/broker/v1/agent-ws")
        .map_err(|e| e.to_string())?;
    let auth_headers = broker
        .auth_headers("application/json")
        .map_err(|e| e.to_string())?;

    let mut request = ws_url
        .into_client_request()
        .map_err(|e| format!("failed to build WebSocket request: {e}"))?;
    for (name, val) in &auth_headers {
        if name.as_str().eq_ignore_ascii_case("accept") {
            continue;
        }
        if let (Ok(hdr_name), Ok(hdr_val)) = (
            tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(
                name.as_str().as_bytes(),
            ),
            tokio_tungstenite::tungstenite::http::header::HeaderValue::from_bytes(val.as_bytes()),
        ) {
            request.headers_mut().insert(hdr_name, hdr_val);
        }
    }

    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_FRAME_BYTES))
        .max_frame_size(Some(MAX_WS_FRAME_BYTES));

    let (ws_stream, _) = tokio::select! {
        _ = shutdown.cancelled() => return Ok(()),
        res = tokio::time::timeout(
            WS_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(request, Some(ws_cfg), false),
        ) => {
            match res {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => return Err(format!("WebSocket connect failed: {err}")),
                Err(_) => return Err("WebSocket connect timed out".to_owned()),
            }
        }
    };

    let (mut ws_sink, mut ws_source) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(TUNNEL_QUEUE_CAPACITY);

    // Send Hello handshake immediately.
    let hello_json = serde_json::to_string(&TunnelControlFrame::Hello {
        protocol_version: TUNNEL_PROTOCOL_VERSION,
        client_id: config.client_id.clone(),
        mention: config.mention.clone(),
        workspace_hint: config.workspace_hint.clone(),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        max_inflight: Some(max_inflight),
    })
    .map_err(|e| format!("failed to serialize Hello: {e}"))?;
    ws_sink
        .send(Message::Text(hello_json.into()))
        .await
        .map_err(|e| format!("failed to send Hello: {e}"))?;

    // Spawn dedicated writer task.
    let writer_shutdown = shutdown.child_token();
    let writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = writer_shutdown.cancelled() => {
                    let _ = ws_sink.send(Message::Close(None)).await;
                    break;
                }
                maybe_msg = out_rx.recv() => {
                    let Some(msg) = maybe_msg else {
                        let _ = ws_sink.send(Message::Close(None)).await;
                        break;
                    };
                    if ws_sink.send(msg).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let semaphore = Arc::new(Semaphore::new(max_inflight));
    let mut pending: HashMap<String, PendingIncomingRequest> = HashMap::new();
    let active_cancels: Arc<Mutex<HashMap<String, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let session_shutdown = shutdown.child_token();

    let result = loop {
        let next_msg = tokio::select! {
            _ = shutdown.cancelled() => break Ok(()),
            res = tokio::time::timeout(
                Duration::from_secs(HEARTBEAT_TIMEOUT_SEC),
                ws_source.next(),
            ) => res,
        };

        let msg = match next_msg {
            Ok(Some(Ok(m))) => m,
            Ok(Some(Err(err))) => break Err(format!("WebSocket read error: {err}")),
            Ok(None) => break Ok(()),
            Err(_) => {
                break Err(format!(
                    "broker heartbeat timed out after {HEARTBEAT_TIMEOUT_SEC}s"
                ));
            }
        };

        match msg {
            Message::Text(txt) => {
                let frame: TunnelControlFrame = match serde_json::from_str(&txt) {
                    Ok(f) => f,
                    Err(err) => {
                        crate::log_warn!(
                            target: "gemlatch::agent_tunnel",
                            "ignoring malformed control frame: {err}"
                        );
                        continue;
                    }
                };
                match frame {
                    TunnelControlFrame::Welcome {
                        connection_id,
                        client_id,
                        max_inflight: server_cap,
                        ..
                    } => {
                        *reset_backoff = true;
                        crate::log_info!(
                            target: "gemlatch::agent_tunnel",
                            "connected to broker WebSocket as '{client_id}' (tunnel={connection_id}, max_inflight={server_cap})"
                        );
                    }
                    TunnelControlFrame::ReqStart {
                        req_id,
                        method,
                        query,
                        headers,
                    } => {
                        let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                            send_resp_error(
                                &out_tx,
                                &req_id,
                                503,
                                "workstation max_inflight concurrency reached",
                            )
                            .await;
                            continue;
                        };
                        pending.insert(
                            req_id,
                            PendingIncomingRequest {
                                method,
                                query,
                                headers,
                                body: Vec::new(),
                                permit,
                            },
                        );
                    }
                    TunnelControlFrame::ReqCancel { req_id } => {
                        pending.remove(&req_id);
                        let token = {
                            let mut guard =
                                active_cancels.lock().unwrap_or_else(|e| e.into_inner());
                            guard.remove(&req_id)
                        };
                        if let Some(tok) = token {
                            tok.cancel();
                        }
                    }
                    _ => {}
                }
            }
            Message::Binary(bin) => {
                let (meta, payload) = match decode_binary_chunk(&bin) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        crate::log_warn!(
                            target: "gemlatch::agent_tunnel",
                            "ignoring malformed binary chunk: {err}"
                        );
                        continue;
                    }
                };
                if meta.kind != ChunkKind::ReqBody {
                    continue;
                }
                let mut oversized = false;
                if let Some(entry) = pending.get_mut(&meta.req_id) {
                    if entry.body.len().saturating_add(payload.len()) > MAX_HUB_MCP_BODY_BYTES {
                        oversized = true;
                    } else {
                        entry.body.extend_from_slice(payload);
                    }
                } else {
                    continue;
                }

                if oversized {
                    pending.remove(&meta.req_id);
                    send_resp_error(
                        &out_tx,
                        &meta.req_id,
                        413,
                        "tunneled MCP request body exceeds 16 MiB",
                    )
                    .await;
                    continue;
                }

                if meta.eof
                    && let Some(req) = pending.remove(&meta.req_id)
                {
                    let req_id = meta.req_id;
                    let req_cancel = session_shutdown.child_token();
                    {
                        let mut guard = active_cancels.lock().unwrap_or_else(|e| e.into_inner());
                        guard.insert(req_id.clone(), req_cancel.clone());
                    }
                    let out_tx_clone = out_tx.clone();
                    let cancels_clone = active_cancels.clone();
                    let local_port = config.local_port;
                    let local_mcp_key = config.local_mcp_key.clone();
                    tokio::spawn(async move {
                        let _permit = req.permit;
                        forward_to_local_mcp(
                            out_tx_clone,
                            req_id.clone(),
                            local_port,
                            local_mcp_key,
                            req.method,
                            req.query,
                            req.headers,
                            req.body,
                            req_cancel,
                        )
                        .await;
                        let mut guard = cancels_clone.lock().unwrap_or_else(|e| e.into_inner());
                        guard.remove(&req_id);
                    });
                }
            }
            Message::Ping(payload) => {
                let _ = out_tx.try_send(Message::Pong(payload));
            }
            Message::Pong(_) => {}
            Message::Close(_) => break Ok(()),
            Message::Frame(_) => {}
        }
    };

    session_shutdown.cancel();
    writer_handle.abort();
    result
}

#[allow(clippy::too_many_arguments)]
async fn forward_to_local_mcp(
    out_tx: mpsc::Sender<Message>,
    req_id: String,
    local_port: u16,
    local_mcp_key: String,
    method: String,
    query: Option<String>,
    req_headers: Vec<TunnelHeader>,
    body: Vec<u8>,
    cancel: CancellationToken,
) {
    let local_url = match build_local_mcp_url(local_port, &local_mcp_key, query.as_deref()) {
        Ok(url) => url,
        Err(msg) => {
            send_resp_error(&out_tx, &req_id, 400, &msg).await;
            return;
        }
    };

    let req_method = match reqwest::Method::from_bytes(method.as_bytes()) {
        Ok(m) => m,
        Err(_) => {
            send_resp_error(
                &out_tx,
                &req_id,
                400,
                &format!("invalid HTTP method '{method}'"),
            )
            .await;
            return;
        }
    };

    let mut headers = HeaderMap::new();
    for hdr in &req_headers {
        if is_hop_by_hop_header(&hdr.name) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(hdr.name.as_bytes()),
            HeaderValue::from_str(&hdr.value),
        ) {
            headers.append(name, val);
        }
    }

    let mut builder = LOCAL_MCP_CLIENT
        .request(req_method, &local_url)
        .headers(headers);
    if !body.is_empty() {
        builder = builder.body(body);
    }

    let mut local_resp = tokio::select! {
        _ = cancel.cancelled() => return,
        res = tokio::time::timeout(LOCAL_MCP_HEAD_TIMEOUT, builder.send()) => {
            match res {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => {
                    send_resp_error(
                        &out_tx,
                        &req_id,
                        502,
                        &format!("local MCP gateway unreachable: {err}"),
                    )
                    .await;
                    return;
                }
                Err(_) => {
                    send_resp_error(
                        &out_tx,
                        &req_id,
                        504,
                        &format!(
                            "local MCP gateway did not respond within {}s",
                            LOCAL_MCP_HEAD_TIMEOUT.as_secs()
                        ),
                    )
                    .await;
                    return;
                }
            }
        }
    };

    let status = local_resp.status().as_u16();
    let mut resp_headers = Vec::new();
    for (name, val) in local_resp.headers() {
        let name_str = name.as_str();
        if is_hop_by_hop_header(name_str) {
            continue;
        }
        if let Ok(val_str) = val.to_str() {
            resp_headers.push(TunnelHeader {
                name: name_str.to_owned(),
                value: val_str.to_owned(),
            });
        }
    }

    let Ok(start_json) = serde_json::to_string(&TunnelControlFrame::RespStart {
        req_id: req_id.clone(),
        status,
        headers: resp_headers,
    }) else {
        return;
    };
    if out_tx.send(Message::Text(start_json.into())).await.is_err() {
        return;
    }

    loop {
        let chunk_res = tokio::select! {
            _ = cancel.cancelled() => return,
            res = local_resp.chunk() => res,
        };
        match chunk_res {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    continue;
                }
                let mut offset = 0usize;
                while offset < chunk.len() {
                    let end = (offset + TUNNEL_CHUNK_RAW_BYTES).min(chunk.len());
                    let Ok(frame) = encode_binary_chunk(
                        ChunkKind::RespBody,
                        &req_id,
                        false,
                        &chunk[offset..end],
                    ) else {
                        return;
                    };
                    if out_tx.send(Message::Binary(frame)).await.is_err() {
                        return;
                    }
                    offset = end;
                }
            }
            Ok(None) => {
                if let Ok(eof_frame) = encode_binary_chunk(ChunkKind::RespBody, &req_id, true, &[])
                {
                    let _ = out_tx.send(Message::Binary(eof_frame)).await;
                }
                return;
            }
            Err(err) => {
                send_resp_error(
                    &out_tx,
                    &req_id,
                    502,
                    &format!("local MCP response stream error: {err}"),
                )
                .await;
                return;
            }
        }
    }
}

async fn send_resp_error(out_tx: &mpsc::Sender<Message>, req_id: &str, status: u16, message: &str) {
    if let Ok(json) = serde_json::to_string(&TunnelControlFrame::RespError {
        req_id: req_id.to_owned(),
        status,
        message: message.to_owned(),
    }) {
        let _ = out_tx.send(Message::Text(json.into())).await;
    }
}

/// Strictly builds `http://127.0.0.1:<port>/mcp/<local_mcp_key>[?<query>]`.
/// Never allows routing to `/local/*`, `/pair/*`, or any non-loopback host.
pub(crate) fn build_local_mcp_url(
    local_port: u16,
    local_mcp_key: &str,
    query: Option<&str>,
) -> Result<String, String> {
    if local_mcp_key.is_empty()
        || local_mcp_key
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err("invalid local MCP key".to_owned());
    }
    let mut url = format!("http://127.0.0.1:{local_port}/mcp/{local_mcp_key}");
    if let Some(q) = query.filter(|s| !s.is_empty()) {
        if q.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#')
        {
            return Err("invalid query string in tunneled MCP request".to_owned());
        }
        url.push('?');
        url.push_str(q);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_mcp_url_enforces_loopback_mcp_path_only() {
        assert_eq!(
            build_local_mcp_url(3006, "abc123_key", None).unwrap(),
            "http://127.0.0.1:3006/mcp/abc123_key"
        );
        assert_eq!(
            build_local_mcp_url(3006, "abc123_key", Some("session=1")).unwrap(),
            "http://127.0.0.1:3006/mcp/abc123_key?session=1"
        );
        assert!(build_local_mcp_url(3006, "../local/tasks", None).is_err());
        assert!(build_local_mcp_url(3006, "abc", Some("a=1#frag")).is_err());
    }
}

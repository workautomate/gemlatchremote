//! Unified browser control abstraction for `delegate/watchdog.rs`.
//!
//! Allows the workstation watchdog to drive either:
//! - `LocalCdp`: existing same-machine loopback Chrome CDP (`127.0.0.1:9222`), or
//! - `RemoteBroker`: a dedicated Chrome Host running `gemlatch broker`.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::broker::{
    AcquireSessionRequest, AcquireSessionResponse, AttachmentPayload, BlockedInfo, BrokerClient,
    BrokerClientError, ProbeSessionResponse, ReportCooldownRequest,
};
use crate::cdp::{CdpClient, close_tab};
use crate::gemini_dom::{DomSelectors, PageProbe, probe_page, read_last_reply, send_follow_up};

use super::{DelegateError, DelegateErrorKind};

pub enum BrowserBackend {
    Local {
        cdp_port: u16,
        target_id: String,
        opened_new_tab: bool,
        cdp: CdpClient,
        selectors: Box<DomSelectors>,
    },
    Remote {
        client: BrokerClient,
        session_id: String,
        opened_new_tab: bool,
    },
}

pub struct BackendProbe {
    pub probe: PageProbe,
    pub last_reply: Option<String>,
    pub blocked: Option<BlockedInfo>,
}

impl BrowserBackend {
    /// Acquire a session on a remote Chrome Broker, encoding validated local attachments as base64.
    pub async fn acquire_remote(
        client: BrokerClient,
        mut req: AcquireSessionRequest,
        validated_attachments: &[PathBuf],
        timeout: Duration,
    ) -> Result<(Self, AcquireSessionResponse), DelegateError> {
        if !validated_attachments.is_empty() {
            let mut encoded = Vec::with_capacity(validated_attachments.len());
            for path in validated_attachments {
                let bytes = fs::read(path).map_err(|e| {
                    DelegateError::new(
                        DelegateErrorKind::LocalError,
                        format!(
                            "failed to read validated attachment {}: {e}",
                            path.display()
                        ),
                    )
                })?;
                let filename = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("attachment")
                    .to_owned();
                encoded.push(AttachmentPayload {
                    filename,
                    content_base64: STANDARD.encode(bytes),
                });
            }
            req.attachments = encoded;
        }

        let resp = client
            .acquire_session(&req, timeout)
            .await
            .map_err(map_broker_error)?;
        let backend = Self::Remote {
            client,
            session_id: resp.session_id.clone(),
            opened_new_tab: resp.opened_new_tab,
        };
        Ok((backend, resp))
    }

    pub async fn probe(&mut self, include_reply: bool) -> Result<BackendProbe, DelegateError> {
        match self {
            Self::Local { cdp, selectors, .. } => {
                let probe = probe_page(cdp, selectors).await.map_err(|e| {
                    DelegateError::new(DelegateErrorKind::CdpUnavailable, e.to_string())
                })?;
                let last_reply = if include_reply {
                    read_last_reply(cdp, selectors).await.ok()
                } else {
                    None
                };
                Ok(BackendProbe {
                    probe,
                    last_reply,
                    blocked: None,
                })
            }
            Self::Remote {
                client, session_id, ..
            } => {
                let mut last_err = None;
                let backoffs = [Duration::from_millis(250), Duration::from_millis(500)];
                for attempt in 0..=backoffs.len() {
                    match client
                        .probe_session(session_id, include_reply, Duration::from_secs(10))
                        .await
                    {
                        Ok(ProbeSessionResponse {
                            probe,
                            last_reply,
                            blocked,
                            ..
                        }) => {
                            return Ok(BackendProbe {
                                probe,
                                last_reply,
                                blocked,
                            });
                        }
                        Err(err)
                            if attempt < backoffs.len()
                                && matches!(
                                    err,
                                    BrokerClientError::Io(_) | BrokerClientError::Timeout(_)
                                ) =>
                        {
                            last_err = Some(err);
                            tokio::time::sleep(backoffs[attempt]).await;
                        }
                        Err(err) => return Err(map_broker_error(err)),
                    }
                }
                Err(map_broker_error(
                    last_err.expect("retry loop captured error"),
                ))
            }
        }
    }

    pub async fn nudge(&self, text: &str) -> Result<(), DelegateError> {
        match self {
            Self::Local { cdp, selectors, .. } => send_follow_up(cdp, selectors, text)
                .await
                .map_err(|e| DelegateError::new(DelegateErrorKind::CdpUnavailable, e.to_string())),
            Self::Remote {
                client, session_id, ..
            } => client
                .nudge_session(session_id, text, Duration::from_secs(10))
                .await
                .map(|_| ())
                .map_err(map_broker_error),
        }
    }

    pub async fn report_rate_limit(
        &self,
        model: &str,
        retry_after_sec: u64,
        reason: Option<String>,
    ) {
        if let Self::Remote { client, .. } = self {
            let _ = client
                .report_cooldown(
                    &ReportCooldownRequest {
                        model: model.to_owned(),
                        retry_after_sec,
                        reason,
                    },
                    Duration::from_secs(5),
                )
                .await;
        }
    }

    pub async fn release(self, close_if_opened: bool) {
        match self {
            Self::Local {
                cdp_port,
                target_id,
                opened_new_tab,
                ..
            } => {
                if close_if_opened && opened_new_tab {
                    let _ = close_tab(cdp_port, &target_id, Duration::from_secs(2)).await;
                }
            }
            Self::Remote {
                client,
                session_id,
                opened_new_tab,
            } => {
                let _ = client
                    .release_session(
                        &session_id,
                        close_if_opened && opened_new_tab,
                        Duration::from_secs(5),
                    )
                    .await;
            }
        }
    }
}

pub fn map_broker_error(err: BrokerClientError) -> DelegateError {
    match err {
        BrokerClientError::HttpStatus { status: 409, body } => DelegateError::new(
            DelegateErrorKind::WorkspaceConflict,
            format!("remote broker slot busy (HTTP 409): {body}"),
        ),
        BrokerClientError::HttpStatus { status: 422, body } => DelegateError::new(
            DelegateErrorKind::GateMismatch,
            format!("remote broker UI/model gate mismatch (HTTP 422): {body}"),
        ),
        BrokerClientError::HttpStatus { status: 429, body } => {
            let retry_after_sec = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("retry_after_sec").and_then(|n| n.as_u64()));
            let mut out = DelegateError::new(
                DelegateErrorKind::RateLimited,
                format!("remote broker rate limited (HTTP 429): {body}"),
            );
            out.retry_after_sec = retry_after_sec;
            out
        }
        BrokerClientError::HttpStatus { status: 401, body } => DelegateError::new(
            DelegateErrorKind::LocalError,
            format!("remote broker authentication failed (HTTP 401): {body}"),
        ),
        other => DelegateError::new(
            DelegateErrorKind::CdpUnavailable,
            format!("remote broker unreachable or failed: {other}"),
        ),
    }
}

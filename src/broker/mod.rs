//! Remote Chrome CDP Broker: decouples the Chrome host from AI coding-agent workstations.
//!
//! Security invariants:
//! - Chrome CDP stays strictly loopback-only (`127.0.0.1:<cdp_port>`) on the Chrome host.
//! - The broker never accesses workstation source trees or git repositories.
//! - All remote control endpoints require constant-time Bearer token authentication.

pub mod client;
pub mod protocol;
pub mod server;

use std::net::SocketAddr;
use std::path::PathBuf;

pub use client::{BrokerClient, BrokerClientError, retry_backoff_with_jitter};
pub use protocol::*;
pub use server::run_broker_server;

#[derive(Clone, Debug)]
pub struct BrokerConfig {
    /// Address the broker listens on (recommend binding to a Tailscale/WireGuard/LAN IP).
    pub bind: SocketAddr,
    /// Loopback Chrome CDP port on the Chrome host.
    pub cdp_port: u16,
    /// Path to the 43-char URL-safe base64 256-bit Bearer token file (auto-created with 0600 if missing).
    pub token_file: PathBuf,
    /// Directory for persisted cooldowns and ephemeral attachment staging (0700).
    pub state_dir: PathBuf,
    /// Optional TOML file overriding Gemini Web DOM selectors.
    pub selectors_path: Option<PathBuf>,
    /// Maximum concurrent active browser sessions (default 1 to prevent tab focus contention).
    pub max_concurrency: usize,
    /// Default session lease TTL in seconds before orphan reclamation.
    pub default_ttl_sec: u64,
    /// Optional webhook URL notified when human intervention (login/captcha/approval) is required.
    pub notify_webhook: Option<String>,
    /// Optional operator remote-desktop/noVNC URL included in human-intervention alerts.
    pub novnc_url: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct RemoteBrokerConfig {
    /// Base URL of the remote Chrome Broker, e.g. `broker.internal:3007`.
    pub url: String,
    /// Bearer token matching the broker's token file.
    pub token: String,
    /// Logical identifier of this workstation (used in queue diagnostics and human alerts).
    pub client_id: String,
}

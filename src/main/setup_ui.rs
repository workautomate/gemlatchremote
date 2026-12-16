//! Loopback-only Web Configuration UI (`gemlatch setup`) for Windows & Linux
//! server hosts (Cloudflare-first) and dev workstations.

use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tempfile::NamedTempFile;

use super::{AppResult, UserConfig, expand_tilde, load_user_config, user_home_dir};

const SETUP_HTML: &str = include_str!("setup_ui.html");
const CSRF_HEADER: &str = "x-gemlatch-setup-token";
const MAX_SETUP_BODY_BYTES: usize = 2 * 1024 * 1024;
const FORWARDING_HEADERS: [&str; 7] = [
    "cf-connecting-ip",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-real-ip",
    "true-client-ip",
    "via",
    "forwarded",
];

#[derive(Clone)]
struct SetupState {
    port: u16,
    csrf_token: String,
    default_output_dir: PathBuf,
}

#[derive(Deserialize)]
struct GenerateTokenRequest {
    #[serde(default)]
    save: bool,
    token_file: Option<String>,
}

#[derive(Deserialize)]
struct TestCdpRequest {
    cdp_port: u16,
}

#[derive(Deserialize)]
struct TestBrokerRequest {
    broker_url: String,
    broker_token: Option<String>,
    broker_token_file: Option<String>,
    cf_access_client_id: Option<String>,
    cf_access_client_secret: Option<String>,
}

#[derive(Deserialize)]
struct LaunchChromeRequest {
    cdp_port: u16,
    profile_dir: Option<String>,
    profile_name: Option<String>,
}

#[derive(Deserialize)]
struct ChromeProfilesRequest {
    profile_dir: Option<String>,
}

#[derive(Deserialize)]
struct TailLogRequest {
    path: String,
    lines: Option<usize>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct PairingBundle {
    pub(super) broker_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) broker_fallback_url: Option<String>,
    pub(super) broker_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cf_access_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cf_access_client_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) log_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) log_max_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) connect_broker: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) hub_mcp_url: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct WorkstationConfigPayload {
    pub(super) broker_url: Option<String>,
    pub(super) broker_fallback_url: Option<String>,
    pub(super) broker_token: Option<String>,
    pub(super) broker_token_file: Option<String>,
    pub(super) cf_access_client_id: Option<String>,
    pub(super) cf_access_client_secret: Option<String>,
    pub(super) client_id: Option<String>,
    #[serde(default)]
    pub(super) connect_broker: Option<bool>,
    pub(super) mention: Option<String>,
    pub(super) ui_mode: Option<String>,
    pub(super) web_model: Option<String>,
    pub(super) log_level: Option<String>,
    pub(super) log_file: Option<String>,
    pub(super) log_max_mb: Option<u64>,
}

#[derive(Deserialize)]
struct HostFileItem {
    name: String,
    content: String,
    #[serde(default)]
    secret: bool,
    #[serde(default)]
    executable: bool,
}

#[derive(Deserialize)]
struct SaveHostFilesRequest {
    output_dir: String,
    files: Vec<HostFileItem>,
}

fn generate_random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn validate_local_headers(headers: &HeaderMap, port: u16) -> bool {
    if FORWARDING_HEADERS.iter().any(|h| headers.contains_key(*h)) {
        return false;
    }
    if let Some(host_val) = headers.get(HOST).and_then(|v| v.to_str().ok()) {
        let host_only = host_val.split(':').next().unwrap_or("");
        if !matches!(
            host_only.to_ascii_lowercase().as_str(),
            "127.0.0.1" | "localhost"
        ) {
            return false;
        }
    }
    if let Some(origin_val) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) {
        let allowed_ip = format!("http://127.0.0.1:{port}");
        let allowed_lh = format!("http://localhost:{port}");
        let lower = origin_val.to_ascii_lowercase();
        if lower != allowed_ip
            && lower != allowed_lh
            && lower != "http://127.0.0.1"
            && lower != "http://localhost"
        {
            return false;
        }
    }
    true
}

async fn setup_local_guard(
    State(state): State<Arc<SetupState>>,
    request: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<Value>)> {
    if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>()
        && !peer.ip().is_loopback()
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "setup UI is loopback-only" })),
        ));
    }
    if !validate_local_headers(request.headers(), state.port) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "invalid Host, Origin, or proxy header" })),
        ));
    }
    if request.method() == Method::POST {
        let presented = request
            .headers()
            .get(CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let expected = state.csrf_token.as_bytes();
        let got = presented.as_bytes();
        let matched = got.len() == expected.len() && bool::from(got.ct_eq(expected));
        if !matched {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "missing or invalid setup CSRF token" })),
            ));
        }
    }
    Ok(next.run(request).await)
}

fn default_config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| user_home_dir().map(|h| h.join(".config")));
    base.map(|b| b.join("gemlatch").join("config.toml"))
}

fn find_in_path(names: &[&str]) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate.display().to_string());
            }
        }
    }
    None
}

fn detect_chrome_path() -> Option<String> {
    if cfg!(windows) {
        let mut candidates = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(env_key) {
                candidates.push(
                    PathBuf::from(base)
                        .join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe"),
                );
            }
        }
        for path in candidates {
            if path.is_file() {
                return Some(path.display().to_string());
            }
        }
        find_in_path(&["chrome.exe"])
    } else {
        let mac_path = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        if mac_path.is_file() {
            return Some(mac_path.display().to_string());
        }
        find_in_path(&[
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
        ])
    }
}

fn detect_cloudflared_path() -> Option<String> {
    if cfg!(windows) {
        if let Some(found) = find_in_path(&["cloudflared.exe"]) {
            return Some(found);
        }
        for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(env_key) {
                let candidate = PathBuf::from(base)
                    .join("cloudflared")
                    .join("cloudflared.exe");
                if candidate.is_file() {
                    return Some(candidate.display().to_string());
                }
            }
        }
        None
    } else {
        find_in_path(&["cloudflared"])
    }
}

fn default_log_dir() -> String {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(|p| {
                PathBuf::from(p)
                    .join("gemlatch")
                    .join("logs")
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "%LOCALAPPDATA%\\gemlatch\\logs".to_owned())
    } else {
        user_home_dir()
            .map(|h| {
                h.join(".local")
                    .join("share")
                    .join("gemlatch")
                    .join("logs")
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "$HOME/.local/share/gemlatch/logs".to_owned())
    }
}

fn default_profile_dir() -> String {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(|p| {
                PathBuf::from(p)
                    .join("gemlatch-chrome-profile")
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "%LOCALAPPDATA%\\gemlatch-chrome-profile".to_owned())
    } else {
        user_home_dir()
            .map(|h| h.join(".gemlatch-chrome-profile").display().to_string())
            .unwrap_or_else(|| "$HOME/.gemlatch-chrome-profile".to_owned())
    }
}

fn validate_safe_filename(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', '\0'])
    {
        return Err(format!("unsafe filename '{name}'"));
    }
    Ok(trimmed)
}

fn write_atomic_file(
    path: &Path,
    content: &[u8],
    secret: bool,
    executable: bool,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if secret {
            0o600
        } else if executable {
            0o755
        } else {
            0o644
        };
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (secret, executable);
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn render_workstation_toml(payload: &WorkstationConfigPayload) -> Result<String, String> {
    if let Some(level) = payload
        .log_level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        gemlatch::logging::LogLevel::parse(level)?;
    }
    let mut lines = vec!["# Generated by GemLatch Setup Studio".to_owned()];
    let push_str = |lines: &mut Vec<String>, key: &str, val: Option<&str>| {
        if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(encoded) = serde_json::to_string(v)
        {
            lines.push(format!("{key} = {encoded}"));
        }
    };
    push_str(&mut lines, "broker_url", payload.broker_url.as_deref());
    push_str(
        &mut lines,
        "broker_fallback_url",
        payload.broker_fallback_url.as_deref(),
    );
    push_str(&mut lines, "broker_token", payload.broker_token.as_deref());
    push_str(
        &mut lines,
        "broker_token_file",
        payload.broker_token_file.as_deref(),
    );
    push_str(
        &mut lines,
        "cf_access_client_id",
        payload.cf_access_client_id.as_deref(),
    );
    push_str(
        &mut lines,
        "cf_access_client_secret",
        payload.cf_access_client_secret.as_deref(),
    );
    push_str(&mut lines, "client_id", payload.client_id.as_deref());
    if let Some(connect_broker) = payload.connect_broker {
        lines.push(format!("connect_broker = {connect_broker}"));
    }
    push_str(&mut lines, "mention", payload.mention.as_deref());
    push_str(&mut lines, "ui_mode", payload.ui_mode.as_deref());
    push_str(&mut lines, "web_model", payload.web_model.as_deref());
    push_str(&mut lines, "log_level", payload.log_level.as_deref());
    push_str(&mut lines, "log_file", payload.log_file.as_deref());
    if let Some(max_mb) = payload.log_max_mb {
        lines.push(format!("log_max_mb = {max_mb}"));
    }
    let rendered = format!("{}\n", lines.join("\n"));
    toml::from_str::<UserConfig>(&rendered)
        .map_err(|e| format!("rendered config.toml failed validation: {e}"))?;
    Ok(rendered)
}

async fn handle_index(State(state): State<Arc<SetupState>>) -> Html<String> {
    Html(SETUP_HTML.replace("__GEMLATCH_CSRF__", &state.csrf_token))
}

async fn handle_detect(State(state): State<Arc<SetupState>>) -> Json<Value> {
    let existing = load_user_config();
    let exe_path = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string());
    let cwd = std::env::current_dir()
        .ok()
        .map(|p| p.display().to_string());
    let config_path = default_config_path().map(|p| p.display().to_string());
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    Json(json!({
        "os": os,
        "home_dir": user_home_dir().map(|p| p.display().to_string()),
        "config_path": config_path,
        "exe_path": exe_path,
        "cwd": cwd,
        "output_dir": state.default_output_dir.display().to_string(),
        "chrome_path": detect_chrome_path(),
        "cloudflared_path": detect_cloudflared_path(),
        "default_log_dir": default_log_dir(),
        "default_profile_dir": default_profile_dir(),
        "existing_config": existing,
    }))
}

async fn handle_generate_token(
    Json(req): Json<GenerateTokenRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let token = generate_random_token();
    let mut saved_path = None;
    if req.save {
        let raw_path = req
            .token_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(".runtime/broker.token");
        let resolved = expand_tilde(Path::new(raw_path));
        write_atomic_file(&resolved, format!("{token}\n").as_bytes(), true, false).map_err(
            |e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("failed to save token file: {e}") })),
                )
            },
        )?;
        saved_path = Some(resolved.display().to_string());
    }
    Ok(Json(json!({
        "token": token,
        "saved_path": saved_path,
    })))
}

async fn handle_test_cdp(Json(req): Json<TestCdpRequest>) -> Json<Value> {
    match gemlatch::cdp::list_targets(req.cdp_port, Duration::from_secs(2)).await {
        Ok(targets) => Json(json!({
            "ok": true,
            "cdp_port": req.cdp_port,
            "targets": targets.len(),
        })),
        Err(err) => Json(json!({
            "ok": false,
            "cdp_port": req.cdp_port,
            "error": err.to_string(),
        })),
    }
}

async fn handle_test_broker(Json(req): Json<TestBrokerRequest>) -> Json<Value> {
    let url = req.broker_url.trim();
    if url.is_empty() {
        return Json(json!({ "ok": false, "error": "broker_url is empty" }));
    }
    let token = req
        .broker_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            req.broker_token_file
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|p| fs::read_to_string(expand_tilde(Path::new(p))).ok())
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    if token.is_empty() {
        return Json(json!({
            "ok": false,
            "error": "provide broker_token or a readable broker_token_file"
        }));
    }
    let client = match gemlatch::broker::BrokerClient::new(url, token) {
        Ok(c) => c.with_cf_access(req.cf_access_client_id, req.cf_access_client_secret),
        Err(err) => return Json(json!({ "ok": false, "error": err.to_string() })),
    };
    match client.health(Duration::from_secs(4)).await {
        Ok(health) => Json(json!({ "ok": true, "health": health })),
        Err(err) => Json(json!({ "ok": false, "error": err.to_string() })),
    }
}

async fn handle_save_workstation_config(
    Json(req): Json<WorkstationConfigPayload>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rendered = render_workstation_toml(&req)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let path = default_config_path().ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "unable to determine user config directory" })),
        )
    })?;
    let mut backup_path = None;
    if path.is_file() {
        let bak = path.with_extension("toml.bak");
        let _ = fs::copy(&path, &bak);
        backup_path = Some(bak.display().to_string());
    }
    write_atomic_file(&path, rendered.as_bytes(), true, false).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed to write config.toml: {e}") })),
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "path": path.display().to_string(),
        "backup_path": backup_path,
    })))
}

async fn handle_save_host_files(
    Json(req): Json<SaveHostFilesRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let raw_dir = req.output_dir.trim();
    if raw_dir.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "output_dir cannot be empty" })),
        ));
    }
    let dir = expand_tilde(Path::new(raw_dir));
    fs::create_dir_all(&dir).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed to create output_dir: {e}") })),
        )
    })?;
    let mut written = Vec::with_capacity(req.files.len());
    for item in &req.files {
        let safe_name = validate_safe_filename(&item.name)
            .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
        let dst = dir.join(safe_name);
        write_atomic_file(&dst, item.content.as_bytes(), item.secret, item.executable).map_err(
            |e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("failed to write {safe_name}: {e}") })),
                )
            },
        )?;
        written.push(dst.display().to_string());
    }
    Ok(Json(json!({ "ok": true, "written": written })))
}

fn resolve_profile_dir_path(profile_dir: Option<&str>) -> PathBuf {
    profile_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| expand_tilde(Path::new(s)))
        .unwrap_or_else(|| expand_tilde(Path::new(&default_profile_dir())))
}

fn spawn_dedicated_chrome(
    chrome_path: &str,
    cdp_port: u16,
    profile_dir: &Path,
    profile_name: Option<&str>,
    start_url: &str,
) -> Result<u32, String> {
    if let Some(name) = profile_name {
        gemlatch::chrome_profile::validate_profile_directory(name)?;
    }
    fs::create_dir_all(profile_dir)
        .map_err(|err| format!("failed to create profile dir: {err}"))?;
    let mut cmd = std::process::Command::new(chrome_path);
    cmd.args([
        "--remote-debugging-address=127.0.0.1".to_owned(),
        format!("--remote-debugging-port={cdp_port}"),
        format!("--user-data-dir={}", profile_dir.display()),
    ]);
    if let Some(name) = profile_name {
        cmd.arg(format!("--profile-directory={name}"));
    }
    cmd.args([
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-background-timer-throttling".to_owned(),
        "--disable-renderer-backgrounding".to_owned(),
        "--disable-backgrounding-occluded-windows".to_owned(),
        start_url.to_owned(),
    ]);
    cmd.spawn()
        .map(|child| child.id())
        .map_err(|err| format!("failed to launch Chrome: {err}"))
}

async fn handle_chrome_profiles(Json(req): Json<ChromeProfilesRequest>) -> Json<Value> {
    let dir = resolve_profile_dir_path(req.profile_dir.as_deref());
    let scan = gemlatch::chrome_profile::scan_chrome_profiles(&dir);
    Json(json!({
        "ok": true,
        "profile_dir": scan.profile_dir,
        "exists": scan.exists,
        "last_used": scan.last_used,
        "profiles": scan.profiles,
    }))
}

async fn handle_launch_chrome(Json(req): Json<LaunchChromeRequest>) -> Json<Value> {
    let Some(chrome_path) = detect_chrome_path() else {
        return Json(json!({
            "ok": false,
            "error": "Chrome/Chromium binary not found on this host"
        }));
    };
    let profile = resolve_profile_dir_path(req.profile_dir.as_deref());
    let profile_name = match req
        .profile_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match gemlatch::chrome_profile::validate_profile_directory(raw) {
            Ok(valid) => Some(valid.to_owned()),
            Err(err) => {
                return Json(json!({
                    "ok": false,
                    "error": err,
                }));
            }
        },
        None => None,
    };
    match spawn_dedicated_chrome(
        &chrome_path,
        req.cdp_port,
        &profile,
        profile_name.as_deref(),
        "https://gemini.google.com/app",
    ) {
        Ok(pid) => Json(json!({
            "ok": true,
            "pid": pid,
            "chrome_path": chrome_path,
            "cdp_port": req.cdp_port,
            "profile_dir": profile.display().to_string(),
            "profile_name": profile_name,
        })),
        Err(err) => Json(json!({
            "ok": false,
            "error": err,
        })),
    }
}

pub(super) fn run_chrome_profiles(
    profile_dir: Option<PathBuf>,
    json_output: bool,
) -> AppResult<()> {
    let dir = match profile_dir {
        Some(p) => expand_tilde(&p),
        None => expand_tilde(Path::new(&default_profile_dir())),
    };
    let scan = gemlatch::chrome_profile::scan_chrome_profiles(&dir);
    if json_output {
        println!("{}", serde_json::to_string_pretty(&scan)?);
        return Ok(());
    }
    println!("Chrome user-data-dir: {}", scan.profile_dir);
    if !scan.exists {
        println!("(directory does not exist yet)");
        return Ok(());
    }
    if scan.profiles.is_empty() {
        println!("(no Chrome profiles found yet)");
        return Ok(());
    }
    for (idx, profile) in scan.profiles.iter().enumerate() {
        println!(
            "  [{}] {}",
            idx + 1,
            gemlatch::chrome_profile::format_profile_label(profile)
        );
    }
    Ok(())
}

fn prompt_select_chrome_profile(
    scan: &gemlatch::chrome_profile::ChromeProfileScan,
) -> AppResult<Option<String>> {
    println!("Detected Chrome profiles in {}:", scan.profile_dir);
    for (idx, profile) in scan.profiles.iter().enumerate() {
        println!(
            "  [{}] {}",
            idx + 1,
            gemlatch::chrome_profile::format_profile_label(profile)
        );
    }
    let default_hint = scan
        .last_used
        .as_deref()
        .map(|lu| format!("last used: {lu}"))
        .unwrap_or_else(|| "Chrome default".to_owned());
    let stdin = io::stdin();
    let mut handle = stdin.lock();
    loop {
        print!(
            "Select Chrome profile [1-{}, directory name, or Enter for {}]: ",
            scan.profiles.len(),
            default_hint
        );
        io::stdout().flush()?;
        let mut line = String::new();
        let read = handle.read_line(&mut line)?;
        if read == 0 {
            return Ok(scan.last_used.clone());
        }
        let choice = line.trim();
        if choice.is_empty() {
            return Ok(scan.last_used.clone());
        }
        if let Ok(num) = choice.parse::<usize>()
            && (1..=scan.profiles.len()).contains(&num)
        {
            return Ok(Some(scan.profiles[num - 1].directory.clone()));
        }
        if let Some(found) = scan
            .profiles
            .iter()
            .find(|p| p.directory.eq_ignore_ascii_case(choice))
        {
            return Ok(Some(found.directory.clone()));
        }
        eprintln!(
            "Invalid selection '{choice}'. Enter a number 1-{} or an exact profile directory name.",
            scan.profiles.len()
        );
    }
}

pub(super) fn run_chrome_start(
    cdp_port: u16,
    profile_dir: Option<PathBuf>,
    profile: Option<String>,
    pick: bool,
    no_prompt: bool,
    url: String,
    chrome_path: Option<PathBuf>,
) -> AppResult<()> {
    let resolved_chrome = match chrome_path {
        Some(path) => {
            let expanded = expand_tilde(&path);
            if !expanded.is_file() {
                return Err(format!("Chrome binary not found at {}", expanded.display()).into());
            }
            expanded.display().to_string()
        }
        None => detect_chrome_path().ok_or("Chrome/Chromium binary not found on this host")?,
    };
    let dir = match profile_dir {
        Some(p) => expand_tilde(&p),
        None => expand_tilde(Path::new(&default_profile_dir())),
    };

    let selected_profile =
        if let Some(raw) = profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(gemlatch::chrome_profile::validate_profile_directory(raw)?.to_owned())
        } else if pick || (!no_prompt && io::stdin().is_terminal()) {
            let scan = gemlatch::chrome_profile::scan_chrome_profiles(&dir);
            if scan.profiles.is_empty() {
                if pick {
                    eprintln!(
                        "No existing Chrome profiles found in {}; launching with default profile.",
                        scan.profile_dir
                    );
                }
                None
            } else if pick || scan.profiles.len() >= 2 {
                prompt_select_chrome_profile(&scan)?
            } else {
                None
            }
        } else {
            None
        };

    let pid = spawn_dedicated_chrome(
        &resolved_chrome,
        cdp_port,
        &dir,
        selected_profile.as_deref(),
        &url,
    )?;
    if let Some(name) = &selected_profile {
        println!(
            "Launched Chrome CDP on 127.0.0.1:{cdp_port} (PID {pid}, user-data-dir: {}, profile: {name})",
            dir.display()
        );
    } else {
        println!(
            "Launched Chrome CDP on 127.0.0.1:{cdp_port} (PID {pid}, user-data-dir: {})",
            dir.display()
        );
    }
    Ok(())
}

async fn handle_check_gemini_login(Json(req): Json<TestCdpRequest>) -> Json<Value> {
    match gemlatch::cdp::list_targets(req.cdp_port, Duration::from_secs(2)).await {
        Ok(targets) => {
            let gemini_tabs = targets
                .iter()
                .filter(|t| t.url.contains("gemini.google.com"))
                .count();
            let login_tabs = targets
                .iter()
                .filter(|t| t.url.contains("accounts.google.com"))
                .count();
            let status = if gemini_tabs > 0 && login_tabs == 0 {
                "ready"
            } else if login_tabs > 0 {
                "login_required"
            } else {
                "no_gemini_tab"
            };
            Json(json!({
                "ok": true,
                "cdp_reachable": true,
                "cdp_port": req.cdp_port,
                "total_targets": targets.len(),
                "gemini_tabs": gemini_tabs,
                "login_tabs": login_tabs,
                "status": status,
            }))
        }
        Err(err) => Json(json!({
            "ok": false,
            "cdp_reachable": false,
            "cdp_port": req.cdp_port,
            "error": err.to_string(),
        })),
    }
}

async fn handle_tail_log(Json(req): Json<TailLogRequest>) -> Json<Value> {
    let raw = req.path.trim();
    if raw.is_empty() {
        return Json(json!({ "ok": false, "error": "log path is empty" }));
    }
    let path = expand_tilde(Path::new(raw));
    let mut file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Json(json!({
                "ok": true,
                "exists": false,
                "path": path.display().to_string(),
                "lines": [],
            }));
        }
        Err(err) => {
            return Json(json!({
                "ok": false,
                "error": format!("failed to open {}: {err}", path.display())
            }));
        }
    };
    const MAX_TAIL_BYTES: u64 = 256 * 1024;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > MAX_TAIL_BYTES {
        let _ = file.seek(SeekFrom::End(-(MAX_TAIL_BYTES as i64)));
    }
    let mut buf = Vec::new();
    if let Err(err) = file.read_to_end(&mut buf) {
        return Json(json!({
            "ok": false,
            "error": format!("failed to read {}: {err}", path.display())
        }));
    }
    let text = String::from_utf8_lossy(&buf);
    let max_lines = req.lines.unwrap_or(80).clamp(1, 200);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(max_lines);
    let tail: Vec<String> = all[start..].iter().map(|s| (*s).to_owned()).collect();
    Json(json!({
        "ok": true,
        "exists": true,
        "path": path.display().to_string(),
        "lines": tail,
    }))
}

pub(super) fn decode_pairing_bundle(raw: &str) -> Result<PairingBundle, String> {
    let trimmed = raw.trim();
    let encoded = trimmed
        .strip_prefix("gemlatch1:")
        .ok_or_else(|| "pairing bundle must start with 'gemlatch1:'".to_owned())?
        .trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded.as_bytes())
        .map_err(|e| format!("invalid base64url in pairing bundle: {e}"))?;
    let bundle: PairingBundle = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid JSON in pairing bundle: {e}"))?;
    if bundle.broker_url.trim().is_empty() {
        return Err("pairing bundle missing broker_url".to_owned());
    }
    if bundle.broker_token.trim().is_empty() {
        return Err("pairing bundle missing broker_token".to_owned());
    }
    Ok(bundle)
}

pub(super) fn run_config_import(bundle_raw: &str, client_id: Option<String>) -> AppResult<()> {
    let bundle = decode_pairing_bundle(bundle_raw).map_err(io::Error::other)?;
    gemlatch::logging::register_secret(&bundle.broker_token);
    if let Some(secret) = bundle.cf_access_client_secret.as_deref() {
        gemlatch::logging::register_secret(secret);
    }
    let config_path = default_config_path()
        .ok_or_else(|| io::Error::other("unable to determine user config directory"))?;
    let config_dir = config_path
        .parent()
        .ok_or_else(|| io::Error::other("invalid config path"))?;
    let token_path = config_dir.join("broker.token");
    write_atomic_file(
        &token_path,
        format!("{}\n", bundle.broker_token.trim()).as_bytes(),
        true,
        false,
    )?;

    let existing = load_user_config();
    let payload = WorkstationConfigPayload {
        broker_url: Some(bundle.broker_url.trim().to_owned()),
        broker_fallback_url: bundle.broker_fallback_url.or(existing.broker_fallback_url),
        broker_token: None,
        broker_token_file: Some(token_path.display().to_string()),
        cf_access_client_id: bundle.cf_access_client_id.or(existing.cf_access_client_id),
        cf_access_client_secret: bundle
            .cf_access_client_secret
            .or(existing.cf_access_client_secret),
        client_id: client_id.or(existing.client_id),
        connect_broker: bundle.connect_broker.or(existing.connect_broker),
        mention: existing.mention,
        ui_mode: existing.ui_mode,
        web_model: existing.web_model,
        log_level: bundle.log_level.or(existing.log_level),
        log_file: existing.log_file.map(|p| p.display().to_string()),
        log_max_mb: bundle.log_max_mb.or(existing.log_max_mb),
    };
    let rendered = render_workstation_toml(&payload).map_err(io::Error::other)?;
    let mut backup_path = None;
    if config_path.is_file() {
        let bak = config_path.with_extension("toml.bak");
        let _ = fs::copy(&config_path, &bak);
        backup_path = Some(bak.display().to_string());
    }
    write_atomic_file(&config_path, rendered.as_bytes(), true, false)?;
    println!(
        "{}",
        json!({
            "ok": true,
            "broker_url": payload.broker_url,
            "config_path": config_path.display().to_string(),
            "token_path": token_path.display().to_string(),
            "backup_path": backup_path,
            "cf_access_configured": payload.cf_access_client_id.is_some(),
            "connect_broker": payload.connect_broker.unwrap_or(false),
            "hub_mcp_url": bundle.hub_mcp_url,
        })
    );
    Ok(())
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

pub(super) async fn run_setup_ui(
    port: u16,
    no_open: bool,
    output_dir: Option<PathBuf>,
) -> AppResult<()> {
    let default_output_dir = match output_dir {
        Some(p) => expand_tilde(&p),
        None => std::env::current_dir()?.join("gemlatch-setup-output"),
    };
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let state = Arc::new(SetupState {
        port: addr.port(),
        csrf_token: generate_random_token(),
        default_output_dir,
    });

    let app = Router::new()
        .route("/", get(handle_index))
        .route("/api/detect", get(handle_detect))
        .route("/api/generate-token", post(handle_generate_token))
        .route("/api/test-cdp", post(handle_test_cdp))
        .route("/api/chrome-profiles", post(handle_chrome_profiles))
        .route("/api/launch-chrome", post(handle_launch_chrome))
        .route("/api/check-gemini-login", post(handle_check_gemini_login))
        .route("/api/tail-log", post(handle_tail_log))
        .route("/api/test-broker", post(handle_test_broker))
        .route(
            "/api/save-workstation-config",
            post(handle_save_workstation_config),
        )
        .route("/api/save-host-files", post(handle_save_host_files))
        .layer(DefaultBodyLimit::max(MAX_SETUP_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            setup_local_guard,
        ))
        .with_state(state);

    let url = format!("http://127.0.0.1:{}/", addr.port());
    gemlatch::log_info!(
        target: "gemlatch::setup",
        "Setup Studio listening on {url} (loopback-only; press Ctrl+C to stop)"
    );
    if !no_open {
        open_browser(&url);
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_html_contains_cloudflare_and_csrf_placeholder() {
        assert!(SETUP_HTML.contains("__GEMLATCH_CSRF__"));
        assert!(SETUP_HTML.contains("Cloudflare"));
        assert!(SETUP_HTML.contains("/api/save-host-files"));
        assert!(SETUP_HTML.contains("/api/save-workstation-config"));
        assert!(SETUP_HTML.contains("hubMcpUrlPreview"));
        assert!(SETUP_HTML.contains("w_connect_broker"));
        assert!(SETUP_HTML.contains("/api/chrome-profiles"));
        assert!(SETUP_HTML.contains("h_profile_name"));
    }

    #[test]
    fn validate_safe_filename_rejects_traversal() {
        assert!(validate_safe_filename("run-broker-host.ps1").is_ok());
        assert!(validate_safe_filename("../evil.sh").is_err());
        assert!(validate_safe_filename("a/b.txt").is_err());
        assert!(validate_safe_filename("a\\b.txt").is_err());
        assert!(validate_safe_filename("").is_err());
        assert!(validate_safe_filename("..").is_err());
    }

    #[test]
    fn render_workstation_toml_roundtrips_with_user_config() {
        let payload = WorkstationConfigPayload {
            broker_url: Some("https://broker.example.com".to_owned()),
            broker_fallback_url: Some("http://192.168.1.50:3007".to_owned()),
            broker_token: None,
            broker_token_file: Some("~/.config/gemlatch/broker.token".to_owned()),
            cf_access_client_id: Some("cf-id-123".to_owned()),
            cf_access_client_secret: Some("cf-sec-456".to_owned()),
            client_id: Some("dev-win-01".to_owned()),
            connect_broker: Some(true),
            mention: Some("@Gembridge".to_owned()),
            ui_mode: Some("chat".to_owned()),
            web_model: Some("Pro".to_owned()),
            log_level: Some("debug".to_owned()),
            log_file: Some("C:\\logs\\client.log".to_owned()),
            log_max_mb: Some(15),
        };
        let toml_text = render_workstation_toml(&payload).expect("valid toml");
        let parsed: UserConfig = toml::from_str(&toml_text).expect("roundtrip parse");
        assert_eq!(
            parsed.broker_url.as_deref(),
            Some("https://broker.example.com")
        );
        assert_eq!(parsed.log_level.as_deref(), Some("debug"));
        assert_eq!(parsed.log_max_mb, Some(15));
        assert_eq!(parsed.cf_access_client_id.as_deref(), Some("cf-id-123"));
        assert_eq!(parsed.connect_broker, Some(true));
    }

    #[test]
    fn pairing_bundle_roundtrip_decodes_cleanly() {
        let bundle = PairingBundle {
            broker_url: "https://broker.example.com".to_owned(),
            broker_fallback_url: Some("http://192.168.1.50:3007".to_owned()),
            broker_token: "test-token-value".to_owned(),
            cf_access_client_id: Some("id-abc".to_owned()),
            cf_access_client_secret: Some("sec-xyz".to_owned()),
            log_level: Some("debug".to_owned()),
            log_max_mb: Some(10),
            connect_broker: Some(true),
            hub_mcp_url: Some("https://broker.example.com/mcp/test-hub-key".to_owned()),
        };
        let encoded = format!(
            "gemlatch1:{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&bundle).unwrap())
        );
        let decoded = decode_pairing_bundle(&encoded).expect("decode");
        assert_eq!(decoded.broker_url, "https://broker.example.com");
        assert_eq!(decoded.broker_token, "test-token-value");
        assert_eq!(decoded.cf_access_client_id.as_deref(), Some("id-abc"));
        assert_eq!(decoded.connect_broker, Some(true));
        assert_eq!(
            decoded.hub_mcp_url.as_deref(),
            Some("https://broker.example.com/mcp/test-hub-key")
        );
        assert!(decode_pairing_bundle("bad-prefix").is_err());
    }

    #[test]
    fn setup_origin_and_host_validation_works() {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "127.0.0.1:3008".parse().unwrap());
        headers.insert(ORIGIN, "http://127.0.0.1:3008".parse().unwrap());
        assert!(validate_local_headers(&headers, 3008));

        let mut evil_origin = headers.clone();
        evil_origin.insert(ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!validate_local_headers(&evil_origin, 3008));

        let mut forwarded = headers.clone();
        forwarded.insert("cf-connecting-ip", "1.2.3.4".parse().unwrap());
        assert!(!validate_local_headers(&forwarded, 3008));
    }
}

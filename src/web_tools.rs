//! Standalone Gemini Web tools (`gemlatch research` & `gemlatch imagine`)
//! that operate directly via Local Chrome CDP or Remote Chrome Broker
//! without requiring a local MCP gateway or public reverse tunnel.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;

use crate::broker::{
    AcquireSessionRequest, AttachmentPayload, BrokerClient, DEFAULT_QUEUE_WAIT_SEC,
    MAX_BROKER_ATTACHMENT_BYTES, retry_backoff_with_jitter,
};
use crate::cdp::{CdpClient, activate_tab, close_tab, open_tab};
use crate::gemini_dom::{
    DomSelectors, ExtractedImage, PageProbe, WebToolKind, activate_web_tool, attach_files,
    click_start_research_plan, ensure_thinking_depth, ensure_web_model_candidates,
    extract_generated_images_with_options, probe_page, read_deep_research_report, read_last_reply,
    resolve_gemini_start_url, send_prompt,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebToolOutputFormat {
    Json,
    Text,
}

#[derive(Clone, Debug)]
pub struct ResearchOptions {
    pub prompt: String,
    pub output: Option<PathBuf>,
    pub attachments: Vec<PathBuf>,
    pub gem: Option<String>,
    pub web_model_candidates: Vec<String>,
    pub thinking_depth: Option<String>,
    pub timeout_sec: u64,
    pub auto_confirm: bool,
    pub keep_tab: bool,
    pub format: WebToolOutputFormat,
    pub cdp_port: u16,
    pub selectors_path: Option<PathBuf>,
    pub broker_url: Option<String>,
    pub broker_token: Option<String>,
    pub client_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ImagineOptions {
    pub prompt: String,
    pub output: Option<PathBuf>,
    pub output_dir: PathBuf,
    pub attachments: Vec<PathBuf>,
    pub gem: Option<String>,
    pub web_model_candidates: Vec<String>,
    pub thinking_depth: Option<String>,
    pub full_size: bool,
    pub strip_watermark: bool,
    pub timeout_sec: u64,
    pub keep_tab: bool,
    pub format: WebToolOutputFormat,
    pub cdp_port: u16,
    pub selectors_path: Option<PathBuf>,
    pub broker_url: Option<String>,
    pub broker_token: Option<String>,
    pub client_id: Option<String>,
}

#[derive(Serialize)]
struct ResearchResult {
    ok: bool,
    status: String,
    chat_url: String,
    plan_confirmed: bool,
    elapsed_sec: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_file: Option<String>,
    report_chars: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct SavedImageInfo {
    path: String,
    mime_type: String,
    width: u32,
    height: u32,
    bytes: usize,
}

#[derive(Serialize)]
struct ImagineResult {
    ok: bool,
    status: String,
    chat_url: String,
    elapsed_sec: f64,
    images: Vec<SavedImageInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

enum SessionHandle {
    Local {
        cdp: CdpClient,
        selectors: Box<DomSelectors>,
        cdp_port: u16,
        target_id: String,
    },
    Remote {
        client: BrokerClient,
        session_id: String,
    },
}

impl SessionHandle {
    async fn probe(
        &self,
        include_reply: bool,
        deep_research: bool,
    ) -> Result<(PageProbe, Option<String>), String> {
        match self {
            Self::Local { cdp, selectors, .. } => {
                let probe = probe_page(cdp, selectors)
                    .await
                    .map_err(|e| format!("CDP probe failed: {e}"))?;
                let reply = if include_reply {
                    if deep_research {
                        read_deep_research_report(cdp, selectors).await.ok()
                    } else {
                        read_last_reply(cdp, selectors).await.ok()
                    }
                } else {
                    None
                };
                Ok((probe, reply))
            }
            Self::Remote { client, session_id } => {
                let mut last_err = None;
                for attempt in 0..4 {
                    match client
                        .probe_session_with_options(
                            session_id,
                            include_reply,
                            deep_research,
                            Duration::from_secs(20),
                        )
                        .await
                    {
                        Ok(resp) => return Ok((resp.probe, resp.last_reply)),
                        Err(err) if err.is_retryable() && attempt < 3 => {
                            last_err = Some(err.to_string());
                            tokio::time::sleep(retry_backoff_with_jitter(attempt, 400, 3000)).await;
                        }
                        Err(err) => return Err(format!("broker probe failed: {err}")),
                    }
                }
                Err(last_err.unwrap_or_else(|| "broker probe failed".to_owned()))
            }
        }
    }

    async fn confirm_research(&self) -> Result<bool, String> {
        match self {
            Self::Local { cdp, .. } => click_start_research_plan(cdp)
                .await
                .map_err(|e| format!("CDP confirm research failed: {e}")),
            Self::Remote { client, session_id } => {
                let mut last_err = None;
                for attempt in 0..3 {
                    match client
                        .confirm_research(session_id, Duration::from_secs(15))
                        .await
                    {
                        Ok(resp) => return Ok(resp.clicked),
                        Err(err) if err.is_retryable() && attempt < 2 => {
                            last_err = Some(err.to_string());
                            tokio::time::sleep(retry_backoff_with_jitter(attempt, 400, 2000)).await;
                        }
                        Err(err) => return Err(format!("broker confirm research failed: {err}")),
                    }
                }
                Err(last_err.unwrap_or_else(|| "broker confirm research failed".to_owned()))
            }
        }
    }

    async fn extract_images(
        &self,
        full_size: bool,
        strip_watermark: bool,
    ) -> Result<Vec<ExtractedImage>, String> {
        match self {
            Self::Local { cdp, .. } => {
                extract_generated_images_with_options(cdp, 128, full_size, strip_watermark)
                    .await
                    .map_err(|e| format!("CDP image extraction failed: {e}"))
            }
            Self::Remote { client, session_id } => {
                let mut last_err = None;
                for attempt in 0..3 {
                    match client
                        .extract_images_with_options(
                            session_id,
                            full_size,
                            strip_watermark,
                            Duration::from_secs(60),
                        )
                        .await
                    {
                        Ok(resp) => return Ok(resp.images),
                        Err(err) if err.is_retryable() && attempt < 2 => {
                            last_err = Some(err.to_string());
                            tokio::time::sleep(retry_backoff_with_jitter(attempt, 500, 3000)).await;
                        }
                        Err(err) => return Err(format!("broker extract images failed: {err}")),
                    }
                }
                Err(last_err.unwrap_or_else(|| "broker extract images failed".to_owned()))
            }
        }
    }

    async fn release(self, close_tab_flag: bool) {
        match self {
            Self::Local {
                cdp_port,
                target_id,
                ..
            } => {
                if close_tab_flag {
                    let _ = close_tab(cdp_port, &target_id, Duration::from_secs(3)).await;
                }
            }
            Self::Remote { client, session_id } => {
                for attempt in 0..2 {
                    match client
                        .release_session(&session_id, close_tab_flag, Duration::from_secs(10))
                        .await
                    {
                        Ok(_) => break,
                        Err(err) if err.is_retryable() && attempt == 0 => {
                            tokio::time::sleep(retry_backoff_with_jitter(0, 300, 1200)).await;
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    }
}

fn encode_attachments(paths: &[PathBuf]) -> Result<Vec<AttachmentPayload>, String> {
    let mut payloads = Vec::with_capacity(paths.len());
    let mut total = 0usize;
    for path in paths {
        let bytes = fs::read(path)
            .map_err(|e| format!("failed to read attachment '{}': {e}", path.display()))?;
        total = total.saturating_add(bytes.len());
        if total > MAX_BROKER_ATTACHMENT_BYTES {
            return Err(format!(
                "attachments exceed maximum total size of {} bytes",
                MAX_BROKER_ATTACHMENT_BYTES
            ));
        }
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment.bin")
            .to_owned();
        payloads.push(AttachmentPayload {
            filename,
            content_base64: STANDARD.encode(bytes),
        });
    }
    Ok(payloads)
}

#[allow(clippy::too_many_arguments)]
async fn open_web_tool_session(
    tool: WebToolKind,
    prompt: &str,
    attachments: &[PathBuf],
    gem: Option<&str>,
    web_model_candidates: &[String],
    thinking_depth: Option<&str>,
    timeout_sec: u64,
    cdp_port: u16,
    selectors_path: Option<&Path>,
    broker_url: Option<&str>,
    broker_token: Option<&str>,
    client_id: Option<&str>,
) -> Result<(SessionHandle, String, usize), String> {
    let start_url = resolve_gemini_start_url(gem)?;
    if let Some(url) = broker_url {
        let token = broker_token.ok_or_else(|| {
            "remote broker requires a Bearer token (--broker-token, --broker-token-file, or config.toml)"
                .to_owned()
        })?;
        let client = BrokerClient::new(url, token)
            .map_err(|e| format!("invalid broker configuration: {e}"))?;
        let encoded = encode_attachments(attachments)?;
        let cid = client_id
            .map(str::to_owned)
            .or_else(|| std::env::var("COMPUTERNAME").ok())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_else(|| "workstation".to_owned());
        let task_id = format!(
            "{}_{}",
            tool.as_str(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        );
        let req = AcquireSessionRequest {
            client_id: cid,
            task_id,
            mention: None,
            trigger_text: prompt.to_owned(),
            continue_chat: false,
            chat_url: None,
            gem: gem.map(str::to_owned),
            ui_mode: None,
            web_tool: Some(tool.as_str().to_owned()),
            thinking_depth: thinking_depth.map(str::to_owned),
            web_model_candidates: web_model_candidates.to_vec(),
            attachments: encoded,
            queue_wait_sec: DEFAULT_QUEUE_WAIT_SEC,
            ttl_sec: timeout_sec.clamp(120, 1800),
        };
        let acquired = client
            .acquire_session(
                &req,
                Duration::from_secs(DEFAULT_QUEUE_WAIT_SEC.saturating_add(90)),
            )
            .await
            .map_err(|e| format!("broker acquire_session failed: {e}"))?;
        if let Some(blocked) = acquired.blocked {
            return Err(format!(
                "Gemini Web blocked ({:?}): {}",
                blocked.kind, blocked.reason
            ));
        }
        return Ok((
            SessionHandle::Remote {
                client,
                session_id: acquired.session_id,
            },
            acquired.chat_url,
            acquired.baseline_replies,
        ));
    }

    // Local Chrome CDP mode.
    let selectors = DomSelectors::load_optional(selectors_path)
        .map_err(|e| format!("failed to load selectors: {e}"))?;
    let target = open_tab(cdp_port, &start_url, Duration::from_secs(5))
        .await
        .map_err(|e| format!("failed to open Gemini tab on 127.0.0.1:{cdp_port}: {e}"))?;
    let ws_url = target
        .web_socket_debugger_url
        .as_deref()
        .ok_or_else(|| "Chrome tab has no webSocketDebuggerUrl".to_owned())?;
    let _ = activate_tab(cdp_port, &target.id, Duration::from_secs(2)).await;
    let cdp = CdpClient::connect(ws_url, Duration::from_secs(5))
        .await
        .map_err(|e| format!("CDP connect failed: {e}"))?;
    let _ = tokio::time::timeout(Duration::from_secs(2), cdp.bring_to_front()).await;

    // Wait for Gemini Web input readiness.
    let ready_deadline = Instant::now() + Duration::from_secs(45);
    let mut ready_probe = None;
    while Instant::now() < ready_deadline {
        if let Ok(p) = probe_page(&cdp, &selectors).await {
            if p.login_redirect || !p.logged_in || p.captcha_required || p.rate_limited {
                ready_probe = Some(p);
                break;
            }
            if p.input_ready {
                ready_probe = Some(p);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    let Some(probe) = ready_probe else {
        let _ = close_tab(cdp_port, &target.id, Duration::from_secs(2)).await;
        return Err("timed out waiting for Gemini Web input box".to_owned());
    };
    if probe.login_redirect || !probe.logged_in {
        return Err("Gemini Web session is not logged in".to_owned());
    }
    if probe.captcha_required {
        return Err("Gemini Web requires CAPTCHA verification".to_owned());
    }
    if probe.rate_limited {
        return Err("Gemini Web is currently rate-limited".to_owned());
    }

    if !web_model_candidates.is_empty() {
        ensure_web_model_candidates(&cdp, &selectors, web_model_candidates)
            .await
            .map_err(|e| format!("failed to select web model: {e}"))?;
    }
    if let Some(depth) = thinking_depth {
        ensure_thinking_depth(&cdp, &selectors, depth)
            .await
            .map_err(|e| format!("failed to set thinking depth: {e}"))?;
    }
    match activate_web_tool(&cdp, &selectors, tool).await {
        Ok(true) => {}
        Ok(false) => {
            eprintln!(
                "gemlatch: warning: '{}' tool control not found in Gemini UI; continuing with prompt",
                tool.as_str()
            );
        }
        Err(e) => return Err(format!("failed to activate '{}': {e}", tool.as_str())),
    }
    if !attachments.is_empty() {
        attach_files(&cdp, &selectors, attachments)
            .await
            .map_err(|e| format!("failed to attach files: {e}"))?;
    }
    send_prompt(&cdp, &selectors, None, prompt)
        .await
        .map_err(|e| format!("failed to send prompt: {e}"))?;

    Ok((
        SessionHandle::Local {
            cdp,
            selectors: Box::new(selectors),
            cdp_port,
            target_id: target.id,
        },
        probe.url,
        probe.reply_count,
    ))
}

fn check_probe_blocked(probe: &PageProbe) -> Option<String> {
    if probe.login_redirect || !probe.logged_in {
        return Some("Gemini Web session lost login".to_owned());
    }
    if probe.captcha_required {
        return Some("Gemini Web requires CAPTCHA verification".to_owned());
    }
    if probe.rate_limited {
        return Some("Gemini Web rate limit reached".to_owned());
    }
    None
}

fn save_extracted_images(
    images: &[ExtractedImage],
    output: Option<&Path>,
    output_dir: &Path,
) -> Result<Vec<SavedImageInfo>, String> {
    let mut saved = Vec::with_capacity(images.len());
    for (idx, img) in images.iter().enumerate() {
        let bytes = STANDARD
            .decode(img.content_base64.trim())
            .map_err(|e| format!("failed to decode base64 for image {}: {e}", idx + 1))?;
        let dest = if let Some(exact) = output {
            if images.len() == 1 {
                exact.to_path_buf()
            } else {
                let stem = exact
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("gemini_image");
                let ext = exact
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_else(|| ext_from_mime(&img.mime_type));
                let parent = exact.parent().unwrap_or_else(|| Path::new("."));
                parent.join(format!("{stem}_{}.{ext}", idx + 1))
            }
        } else {
            fs::create_dir_all(output_dir).map_err(|e| {
                format!(
                    "failed to create output directory '{}': {e}",
                    output_dir.display()
                )
            })?;
            let safe_name = sanitize_image_filename(&img.filename, idx + 1, &img.mime_type);
            output_dir.join(safe_name)
        };
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory '{}': {e}", parent.display()))?;
        }
        fs::write(&dest, &bytes)
            .map_err(|e| format!("failed to write image '{}': {e}", dest.display()))?;
        saved.push(SavedImageInfo {
            path: dest.display().to_string(),
            mime_type: img.mime_type.clone(),
            width: img.width,
            height: img.height,
            bytes: bytes.len(),
        });
    }
    Ok(saved)
}

fn ext_from_mime(mime: &str) -> &'static str {
    let lower = mime.to_ascii_lowercase();
    if lower.contains("jpeg") || lower.contains("jpg") {
        "jpg"
    } else if lower.contains("webp") {
        "webp"
    } else {
        "png"
    }
}

fn sanitize_image_filename(raw: &str, index: usize, mime: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        format!("gemini_image_{index}.{}", ext_from_mime(mime))
    } else {
        cleaned
    }
}

pub async fn run_research(opts: ResearchOptions) -> i32 {
    let started = Instant::now();
    let timeout_sec = opts.timeout_sec.clamp(60, 3600);
    let (handle, mut chat_url, baseline_replies) = match open_web_tool_session(
        WebToolKind::DeepResearch,
        &opts.prompt,
        &opts.attachments,
        opts.gem.as_deref(),
        &opts.web_model_candidates,
        opts.thinking_depth.as_deref(),
        timeout_sec,
        opts.cdp_port,
        opts.selectors_path.as_deref(),
        opts.broker_url.as_deref(),
        opts.broker_token.as_deref(),
        opts.client_id.as_deref(),
    )
    .await
    {
        Ok(triple) => triple,
        Err(err) => {
            emit_research_error(opts.format, &err, started.elapsed().as_secs_f64());
            return 1;
        }
    };

    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    let mut plan_confirmed = false;
    let mut stable_polls = 0u32;
    let mut last_len = 0usize;
    let mut last_fp = 0u32;
    let mut final_report = String::new();
    let mut error_msg: Option<String> = None;

    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(3)).await;

        if opts.auto_confirm && !plan_confirmed {
            match handle.confirm_research().await {
                Ok(true) => {
                    plan_confirmed = true;
                    stable_polls = 0;
                    last_len = 0;
                    eprintln!("gemlatch research: auto-confirmed Research Plan ('Start research')");
                    continue;
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!("gemlatch research: warning: confirm check failed: {err}");
                }
            }
        }

        let (probe, reply_opt) = match handle.probe(true, true).await {
            Ok(pair) => pair,
            Err(err) => {
                error_msg = Some(err);
                break;
            }
        };
        if !probe.url.is_empty() {
            chat_url = probe.url.clone();
        }
        if let Some(blocked) = check_probe_blocked(&probe) {
            error_msg = Some(blocked);
            break;
        }

        let reply_text = reply_opt.unwrap_or_default();
        let has_new_reply = probe.reply_count > baseline_replies || !reply_text.trim().is_empty();

        if probe.generating {
            stable_polls = 0;
            last_len = reply_text.len();
            last_fp = probe.last_reply_fingerprint;
            continue;
        }

        // Wait until either the Research Plan was confirmed OR 25s have passed
        // (so we don't prematurely finish while the "Start research" card is still rendering).
        let ready_to_settle =
            plan_confirmed || !opts.auto_confirm || started.elapsed() >= Duration::from_secs(25);

        if has_new_reply && ready_to_settle {
            if reply_text.len() == last_len
                && probe.last_reply_fingerprint == last_fp
                && !reply_text.trim().is_empty()
            {
                stable_polls += 1;
            } else {
                stable_polls = 1;
                last_len = reply_text.len();
                last_fp = probe.last_reply_fingerprint;
            }
            if stable_polls >= 2 {
                final_report = reply_text;
                break;
            }
        } else if let Some(err_banner) = probe.transient_error.as_deref()
            && started.elapsed() >= Duration::from_secs(30)
        {
            error_msg = Some(format!("Gemini Web error banner: {err_banner}"));
            break;
        }
    }

    if error_msg.is_none() && final_report.trim().is_empty() {
        if let Ok((_, Some(reply))) = handle.probe(true, true).await
            && !reply.trim().is_empty()
        {
            final_report = reply;
        } else {
            error_msg = Some(format!(
                "timed out after {timeout_sec}s waiting for Deep Research report"
            ));
        }
    }

    handle.release(!opts.keep_tab).await;

    let elapsed = started.elapsed().as_secs_f64();
    if let Some(err) = error_msg {
        emit_research_error(opts.format, &err, elapsed);
        return 1;
    }

    let mut saved_path = None;
    if let Some(out_path) = opts.output.as_deref() {
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(e) = fs::create_dir_all(parent)
        {
            emit_research_error(
                opts.format,
                &format!("failed to create directory '{}': {e}", parent.display()),
                elapsed,
            );
            return 1;
        }
        if let Err(e) = fs::write(out_path, &final_report) {
            emit_research_error(
                opts.format,
                &format!("failed to write report '{}': {e}", out_path.display()),
                elapsed,
            );
            return 1;
        }
        saved_path = Some(out_path.display().to_string());
    }

    match opts.format {
        WebToolOutputFormat::Json => {
            let result = ResearchResult {
                ok: true,
                status: "completed".to_owned(),
                chat_url,
                plan_confirmed,
                elapsed_sec: (elapsed * 10.0).round() / 10.0,
                output_file: saved_path.clone(),
                report_chars: final_report.chars().count(),
                report: if saved_path.is_some() {
                    None
                } else {
                    Some(final_report)
                },
                error: None,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_owned())
            );
        }
        WebToolOutputFormat::Text => {
            if let Some(path) = saved_path {
                eprintln!(
                    "gemlatch research: saved {} chars to {path} ({elapsed:.1}s, plan_confirmed={plan_confirmed})",
                    final_report.chars().count()
                );
            } else {
                println!("{final_report}");
            }
        }
    }
    0
}

pub async fn run_imagine(opts: ImagineOptions) -> i32 {
    let started = Instant::now();
    let timeout_sec = opts.timeout_sec.clamp(30, 600);
    let (handle, mut chat_url, _baseline_replies) = match open_web_tool_session(
        WebToolKind::CreateImage,
        &opts.prompt,
        &opts.attachments,
        opts.gem.as_deref(),
        &opts.web_model_candidates,
        opts.thinking_depth.as_deref(),
        timeout_sec,
        opts.cdp_port,
        opts.selectors_path.as_deref(),
        opts.broker_url.as_deref(),
        opts.broker_token.as_deref(),
        opts.client_id.as_deref(),
    )
    .await
    {
        Ok(triple) => triple,
        Err(err) => {
            emit_imagine_error(opts.format, &err, started.elapsed().as_secs_f64());
            return 1;
        }
    };

    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    let mut extracted: Vec<ExtractedImage> = Vec::new();
    let mut last_text = String::new();
    let mut post_done_image_polls = 0u32;
    let mut error_msg: Option<String> = None;

    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(2)).await;

        let (probe, reply_opt) = match handle.probe(true, false).await {
            Ok(pair) => pair,
            Err(err) => {
                error_msg = Some(err);
                break;
            }
        };
        if !probe.url.is_empty() {
            chat_url = probe.url.clone();
        }
        if let Some(blocked) = check_probe_blocked(&probe) {
            error_msg = Some(blocked);
            break;
        }
        if let Some(txt) = reply_opt
            && !txt.trim().is_empty()
        {
            last_text = txt;
        }

        if probe.generating {
            post_done_image_polls = 0;
            continue;
        }

        match handle
            .extract_images(opts.full_size, opts.strip_watermark)
            .await
        {
            Ok(imgs) if !imgs.is_empty() => {
                extracted = imgs;
                break;
            }
            Ok(_) => {
                post_done_image_polls += 1;
                if post_done_image_polls >= 8 && started.elapsed() >= Duration::from_secs(20) {
                    if let Some(err_banner) = probe.transient_error.as_deref() {
                        error_msg = Some(format!("Gemini Web error banner: {err_banner}"));
                    } else {
                        error_msg = Some(
                            "Gemini Web finished responding without rendering any generated image"
                                .to_owned(),
                        );
                    }
                    break;
                }
            }
            Err(err) => {
                error_msg = Some(err);
                break;
            }
        }
    }

    handle.release(!opts.keep_tab).await;

    let elapsed = started.elapsed().as_secs_f64();
    if let Some(err) = error_msg {
        emit_imagine_error(opts.format, &err, elapsed);
        return 1;
    }
    if extracted.is_empty() {
        emit_imagine_error(
            opts.format,
            &format!("timed out after {timeout_sec}s waiting for generated image"),
            elapsed,
        );
        return 1;
    }

    let saved = match save_extracted_images(&extracted, opts.output.as_deref(), &opts.output_dir) {
        Ok(list) => list,
        Err(err) => {
            emit_imagine_error(opts.format, &err, elapsed);
            return 1;
        }
    };

    match opts.format {
        WebToolOutputFormat::Json => {
            let result = ImagineResult {
                ok: true,
                status: "completed".to_owned(),
                chat_url,
                elapsed_sec: (elapsed * 10.0).round() / 10.0,
                images: saved,
                text: (!last_text.trim().is_empty()).then_some(last_text),
                error: None,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_owned())
            );
        }
        WebToolOutputFormat::Text => {
            for img in &saved {
                println!(
                    "{} ({}x{}, {}, {} bytes)",
                    img.path, img.width, img.height, img.mime_type, img.bytes
                );
            }
        }
    }
    0
}

fn emit_research_error(format: WebToolOutputFormat, err: &str, elapsed: f64) {
    match format {
        WebToolOutputFormat::Json => {
            let res = ResearchResult {
                ok: false,
                status: "failed".to_owned(),
                chat_url: String::new(),
                plan_confirmed: false,
                elapsed_sec: (elapsed * 10.0).round() / 10.0,
                output_file: None,
                report_chars: 0,
                report: None,
                error: Some(err.to_owned()),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_owned())
            );
        }
        WebToolOutputFormat::Text => {
            eprintln!("gemlatch research: {err}");
        }
    }
}

fn emit_imagine_error(format: WebToolOutputFormat, err: &str, elapsed: f64) {
    match format {
        WebToolOutputFormat::Json => {
            let res = ImagineResult {
                ok: false,
                status: "failed".to_owned(),
                chat_url: String::new(),
                elapsed_sec: (elapsed * 10.0).round() / 10.0,
                images: Vec::new(),
                text: None,
                error: Some(err.to_owned()),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_owned())
            );
        }
        WebToolOutputFormat::Text => {
            eprintln!("gemlatch imagine: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_extracted_images_decodes_and_sanitizes_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let imgs = vec![
            ExtractedImage {
                filename: "../../evil?.png".into(),
                mime_type: "image/png".into(),
                width: 1024,
                height: 1024,
                content_base64: STANDARD.encode(b"fake-png-bytes"),
            },
            ExtractedImage {
                filename: "photo.webp".into(),
                mime_type: "image/webp".into(),
                width: 512,
                height: 512,
                content_base64: STANDARD.encode(b"fake-webp-bytes"),
            },
        ];
        let saved = save_extracted_images(&imgs, None, dir.path()).unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved[0].path.ends_with("evil.png"));
        assert!(saved[1].path.ends_with("photo.webp"));
        assert_eq!(fs::read(&saved[0].path).unwrap(), b"fake-png-bytes");
        assert_eq!(fs::read(&saved[1].path).unwrap(), b"fake-webp-bytes");
    }

    #[test]
    fn save_extracted_images_respects_explicit_output_path() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("nested").join("hero.png");
        let imgs = vec![ExtractedImage {
            filename: "gemini_image_1.png".into(),
            mime_type: "image/png".into(),
            width: 1024,
            height: 768,
            content_base64: STANDARD.encode(b"png-data"),
        }];
        let saved = save_extracted_images(&imgs, Some(&out), dir.path()).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(PathBuf::from(&saved[0].path), out);
        assert_eq!(fs::read(&out).unwrap(), b"png-data");
    }
}

//! Self-contained loopback-only `/ui` status console, emergency write-pause control,
//! and Gemini Web MCP connector setup guide.

pub(super) fn render_console_html() -> &'static str {
    r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>GemRelay Local Console</title>
<style>
  :root { color-scheme: dark light; font-family: system-ui, -apple-system, sans-serif; }
  body { max-width: 840px; margin: 24px auto; padding: 0 16px; line-height: 1.5; }
  .card { border: 1px solid #8884; border-radius: 10px; padding: 16px; margin-bottom: 16px; }
  .row { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
  button { padding: 8px 14px; border-radius: 6px; border: 1px solid #8886; cursor: pointer; }
  .danger { background: #c62828; color: #fff; border-color: #c62828; }
  .ok { background: #2e7d32; color: #fff; border-color: #2e7d32; }
  code, pre { background: #8882; padding: 2px 6px; border-radius: 4px; }
  pre { padding: 12px; overflow-x: auto; }
  .badge { font-weight: 600; padding: 2px 8px; border-radius: 999px; background: #8883; }
</style>
</head>
<body>
<h1>GemRelay Local Console</h1>
<p>Loopback-only status &amp; emergency brake. Remote callers cannot access <code>/ui</code>.</p>

<div class="card">
  <h2>Gateway Status</h2>
  <div id="status">Loading...</div>
  <div class="row" style="margin-top:12px">
    <button class="danger" onclick="togglePause(true)">Emergency Pause Writes (423)</button>
    <button class="ok" onclick="togglePause(false)">Resume Writes</button>
    <button onclick="refresh()">Refresh</button>
  </div>
</div>

<div class="card">
  <h2>Gemini Web MCP Connector Guide</h2>
  <ol>
    <li>Expose this loopback gateway over HTTPS (e.g. Cloudflare Tunnel or Caddy TLS).</li>
    <li>In Gemini Web &rarr; Settings &rarr; Extensions / MCP Connectors, add your HTTPS
        <code>/mcp/&lt;secret_key&gt;</code> endpoint.</li>
    <li>Use <code>POST /local/pause</code> (or the red button above) at any time to freeze all
        mutating tools with <code>423 Locked</code> while keeping read-only inspection online.</li>
  </ol>
</div>

<script>
async function refresh() {
  const el = document.getElementById('status');
  try {
    const r = await fetch('/health');
    const h = await r.json();
    el.innerHTML =
      '<div>Version: <b>' + h.version + '</b> | Mode: <span class="badge">' + h.fs_mode +
      '</span> | Writes: <span class="badge">' + (h.write_paused ? 'PAUSED (423)' : 'ACTIVE') +
      '</span></div>' +
      '<div>Root: <code>' + h.root + '</code></div>' +
      '<div>Tools: ' + h.tools + ' | Shell: ' + h.shell_exec +
      ' | Redaction: ' + h.redaction + ' | In-flight: ' + h.in_flight_calls + '</div>';
  } catch (e) {
    el.textContent = 'Failed to query /health: ' + e;
  }
}
async function togglePause(pause) {
  await fetch(pause ? '/local/pause' : '/local/resume', { method: 'POST' });
  await refresh();
}
refresh();
</script>
</body>
</html>
"#
}

#[cfg(test)]
mod tests {
    use super::render_console_html;

    #[test]
    fn console_html_includes_pause_controls_and_gemini_guide() {
        let html = render_console_html();
        assert!(html.contains("GemRelay Local Console"));
        assert!(html.contains("/local/pause"));
        assert!(html.contains("/local/resume"));
        assert!(html.contains("Gemini Web MCP Connector Guide"));
    }
}

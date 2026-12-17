#!/usr/bin/env bash
# Start `gemrelay broker` bound to 127.0.0.1:3007 by default for exposure
# behind `cloudflared` (Cloudflare Tunnel) or `Caddy` HTTPS reverse proxy.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

BROKER_CONFIG="${BROKER_CONFIG:-}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:3007}"
ALLOW_CIDRS="${ALLOW_CIDRS:-}"
CDP_PORT="${CDP_PORT:-9222}"
TOKEN_FILE="${TOKEN_FILE:-$REPO_ROOT/.runtime/broker.token}"
HUB_MCP_KEY_FILE="${HUB_MCP_KEY_FILE:-$REPO_ROOT/.runtime/hub-mcp.key}"
STATE_DIR="${STATE_DIR:-$REPO_ROOT/.runtime/broker}"
MAX_CONCURRENCY="${MAX_CONCURRENCY:-1}"
DEFAULT_TTL_SEC="${DEFAULT_TTL_SEC:-600}"
NOTIFY_WEBHOOK="${NOTIFY_WEBHOOK:-}"
NOVNC_URL="${NOVNC_URL:-}"
SELECTORS_FILE="${SELECTORS_FILE:-}"
LOG_LEVEL="${LOG_LEVEL:-info}"
LOG_FILE="${LOG_FILE:-}"
LOG_MAX_MB="${LOG_MAX_MB:-10}"
GEMRELAY_BIN="${GEMRELAY_BIN:-}"

if [[ -z "$GEMRELAY_BIN" ]]; then
  if command -v gemrelay >/dev/null 2>&1; then
    GEMRELAY_BIN="$(command -v gemrelay)"
  elif [[ -x "$REPO_ROOT/gemrelay" ]]; then
    GEMRELAY_BIN="$REPO_ROOT/gemrelay"
  elif [[ -x "$REPO_ROOT/target/release/gemrelay" ]]; then
    GEMRELAY_BIN="$REPO_ROOT/target/release/gemrelay"
  else
    echo "start-broker.sh: gemrelay binary not found. Set GEMRELAY_BIN=/path/to/gemrelay." >&2
    exit 1
  fi
fi

CMD=("$GEMRELAY_BIN" broker)
if [[ -n "$BROKER_CONFIG" ]]; then
  CMD+=(--config "$BROKER_CONFIG")
else
  CMD+=(
    --bind "$BIND_ADDR"
    --cdp-port "$CDP_PORT"
    --token-file "$TOKEN_FILE"
    --hub-mcp-key-file "$HUB_MCP_KEY_FILE"
    --state-dir "$STATE_DIR"
    --max-concurrency "$MAX_CONCURRENCY"
    --default-ttl-sec "$DEFAULT_TTL_SEC"
  )
fi

if [[ -n "$ALLOW_CIDRS" ]]; then
  CMD+=(--allow-cidrs "$ALLOW_CIDRS")
fi
if [[ -n "$SELECTORS_FILE" ]]; then
  CMD+=(--selectors "$SELECTORS_FILE")
fi
if [[ -n "$NOTIFY_WEBHOOK" ]]; then
  CMD+=(--notify-webhook "$NOTIFY_WEBHOOK")
fi
if [[ -n "$NOVNC_URL" ]]; then
  CMD+=(--novnc-url "$NOVNC_URL")
fi
if [[ -n "$LOG_LEVEL" ]]; then
  CMD+=(--log-level "$LOG_LEVEL")
fi
if [[ -n "$LOG_FILE" ]]; then
  CMD+=(--log-file "$LOG_FILE" --log-max-mb "$LOG_MAX_MB")
fi

exec "${CMD[@]}"

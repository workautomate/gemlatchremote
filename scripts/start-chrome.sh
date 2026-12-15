#!/usr/bin/env bash
# Launch Chrome with loopback-only CDP (127.0.0.1:9222) and an isolated profile
# for the GemLatch Remote Chrome Broker host (Linux / macOS).
set -euo pipefail

CDP_PORT="${CDP_PORT:-9222}"
PROFILE_DIR="${PROFILE_DIR:-$HOME/.gemlatch-chrome-profile}"
START_URL="${START_URL:-https://gemini.google.com/app}"
CHROME_BIN="${CHROME_BIN:-}"

if [[ -z "$CHROME_BIN" ]]; then
  for candidate in \
    google-chrome \
    google-chrome-stable \
    chromium \
    chromium-browser \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
  do
    if command -v "$candidate" >/dev/null 2>&1; then
      CHROME_BIN="$(command -v "$candidate")"
      break
    elif [[ -x "$candidate" ]]; then
      CHROME_BIN="$candidate"
      break
    fi
  done
fi

if [[ -z "$CHROME_BIN" ]]; then
  echo "start-chrome.sh: Chrome/Chromium not found. Set CHROME_BIN=/path/to/chrome." >&2
  exit 1
fi

mkdir -p "$PROFILE_DIR"
chmod 700 "$PROFILE_DIR" 2>/dev/null || true

echo "Launching Chrome CDP on 127.0.0.1:${CDP_PORT} (profile: ${PROFILE_DIR})"
exec "$CHROME_BIN" \
  --remote-debugging-address=127.0.0.1 \
  --remote-debugging-port="$CDP_PORT" \
  --user-data-dir="$PROFILE_DIR" \
  --no-first-run \
  --no-default-browser-check \
  --disable-background-timer-throttling \
  --disable-renderer-backgrounding \
  --disable-backgrounding-occluded-windows \
  "$START_URL"

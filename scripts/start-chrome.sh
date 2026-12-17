#!/usr/bin/env bash
# Launch Chrome with loopback-only CDP (127.0.0.1:9222) and an isolated profile
# for the GemRelay Remote Chrome Broker host (Linux / macOS).
set -euo pipefail

CDP_PORT="${CDP_PORT:-9222}"
PROFILE_DIR="${PROFILE_DIR:-$HOME/.gemrelay-chrome-profile}"
PROFILE_NAME="${PROFILE_NAME:-}"
START_URL="${START_URL:-https://gemini.google.com/app}"
CHROME_BIN="${CHROME_BIN:-}"
NO_PROMPT="${NO_PROMPT:-0}"
PICK_PROFILE=0
LIST_PROFILES=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --cdp-port)
      CDP_PORT="${2:?--cdp-port requires a value}"
      shift 2
      ;;
    --profile-dir)
      PROFILE_DIR="${2:?--profile-dir requires a value}"
      shift 2
      ;;
    --profile|--profile-name)
      PROFILE_NAME="${2:?--profile requires a value}"
      shift 2
      ;;
    --url)
      START_URL="${2:?--url requires a value}"
      shift 2
      ;;
    --chrome-bin)
      CHROME_BIN="${2:?--chrome-bin requires a value}"
      shift 2
      ;;
    --pick)
      PICK_PROFILE=1
      shift
      ;;
    --list-profiles)
      LIST_PROFILES=1
      shift
      ;;
    --no-prompt)
      NO_PROMPT=1
      shift
      ;;
    -h|--help)
      cat <<'EOF'
Usage: start-chrome.sh [options]
  --cdp-port <port>       Loopback CDP port (default: 9222, env: CDP_PORT)
  --profile-dir <dir>     Dedicated Chrome --user-data-dir (env: PROFILE_DIR)
  --profile <name>        Chrome --profile-directory name, e.g. "Default" or "Profile 1" (env: PROFILE_NAME)
  --pick                  Scan profiles in --profile-dir and prompt interactively
  --list-profiles         Scan and print profiles in --profile-dir, then exit
  --no-prompt             Never prompt interactively even when multiple profiles exist (env: NO_PROMPT=1)
  --url <url>             Initial URL (default: https://gemini.google.com/app, env: START_URL)
  --chrome-bin <path>     Chrome/Chromium binary path (env: CHROME_BIN)
EOF
      exit 0
      ;;
    *)
      echo "start-chrome.sh: unknown option: $1" >&2
      exit 2
      ;;
  esac
done

scan_profiles() {
  local dir="$1"
  [[ -d "$dir" ]] || return 0
  if command -v python3 >/dev/null 2>&1; then
    python3 - "$dir" <<'PY'
import json, os, sys

root = sys.argv[1]
excluded = {
    "system profile", "guest profile", "snapshots", "crashpad",
    "shadercache", "grshadercache", "graphitedawncache", "extensions",
    "widevinecdm", "hyphen-data", "safe browsing",
}
last_used = ""
by_dir = {}

local_state = os.path.join(root, "Local State")
if os.path.isfile(local_state):
    try:
        with open(local_state, "r", encoding="utf-8") as f:
            data = json.load(f)
        prof = data.get("profile") or {}
        lu = (prof.get("last_used") or "").strip()
        if lu and os.path.isdir(os.path.join(root, lu)):
            last_used = lu
        cache = prof.get("info_cache") or {}
        if isinstance(cache, dict):
            for d, meta in cache.items():
                if not d or d.lower() in excluded or "/" in d or "\\" in d or d.startswith("-"):
                    continue
                if not os.path.isdir(os.path.join(root, d)):
                    continue
                meta = meta if isinstance(meta, dict) else {}
                by_dir[d] = {
                    "dir": d,
                    "name": (meta.get("name") or "").strip() or d,
                    "email": (meta.get("user_name") or "").strip(),
                    "gaia": (meta.get("gaia_name") or "").strip(),
                }
    except Exception:
        pass

for entry in os.listdir(root):
    full = os.path.join(root, entry)
    if entry in by_dir or not os.path.isdir(full):
        continue
    if entry.lower() in excluded or entry.startswith("-"):
        continue
    if entry == "Default" or entry.startswith("Profile ") or os.path.isfile(os.path.join(full, "Preferences")):
        by_dir[entry] = {"dir": entry, "name": entry, "email": "", "gaia": ""}

def sort_key(item):
    d = item["dir"]
    if d == "Default":
        return (0, 0, "")
    if d.startswith("Profile "):
        rest = d[len("Profile "):].strip()
        if rest.isdigit():
            return (1, int(rest), d.lower())
    return (2, 1 << 62, d.lower())

for item in sorted(by_dir.values(), key=sort_key):
    label = item["dir"]
    if item["name"] and item["name"] != item["dir"]:
        label += f" — {item['name']}"
    if item["email"]:
        label += f" ({item['email']})"
    elif item["gaia"] and item["gaia"] != item["name"]:
        label += f" ({item['gaia']})"
    if item["dir"] == last_used:
        label += " [last used]"
    print(f"{item['dir']}\t{label}")
PY
  else
    local entry
    for entry in "$dir"/Default "$dir"/Profile\ *; do
      [[ -d "$entry" ]] || continue
      local base
      base="$(basename "$entry")"
      printf '%s\t%s\n' "$base" "$base"
    done
  fi
}

PROFILE_DIRS=()
PROFILE_LABELS=()
while IFS=$'\t' read -r pdir plabel; do
  [[ -n "$pdir" ]] || continue
  PROFILE_DIRS+=("$pdir")
  PROFILE_LABELS+=("$plabel")
done < <(scan_profiles "$PROFILE_DIR")

if [[ "$LIST_PROFILES" -eq 1 ]]; then
  echo "Chrome user-data-dir: ${PROFILE_DIR}"
  if [[ ! -d "$PROFILE_DIR" ]]; then
    echo "(directory does not exist yet)"
  elif [[ "${#PROFILE_DIRS[@]}" -eq 0 ]]; then
    echo "(no Chrome profiles found yet)"
  else
    for i in "${!PROFILE_LABELS[@]}"; do
      printf '  [%d] %s\n' "$((i + 1))" "${PROFILE_LABELS[$i]}"
    done
  fi
  exit 0
fi

if [[ -z "$PROFILE_NAME" ]]; then
  should_prompt=0
  if [[ "$PICK_PROFILE" -eq 1 && "${#PROFILE_DIRS[@]}" -gt 0 ]]; then
    should_prompt=1
  elif [[ "$NO_PROMPT" != "1" && -t 0 && "${#PROFILE_DIRS[@]}" -ge 2 ]]; then
    should_prompt=1
  fi

  if [[ "$should_prompt" -eq 1 ]]; then
    echo "Detected Chrome profiles in ${PROFILE_DIR}:"
    for i in "${!PROFILE_LABELS[@]}"; do
      printf '  [%d] %s\n' "$((i + 1))" "${PROFILE_LABELS[$i]}"
    done
    while true; do
      read -r -p "Select Chrome profile [1-${#PROFILE_DIRS[@]}, directory name, or Enter for last used/default]: " choice || break
      if [[ -z "$choice" ]]; then
        break
      fi
      if [[ "$choice" =~ ^[0-9]+$ ]] && (( choice >= 1 && choice <= ${#PROFILE_DIRS[@]} )); then
        PROFILE_NAME="${PROFILE_DIRS[$((choice - 1))]}"
        break
      fi
      matched=0
      for d in "${PROFILE_DIRS[@]}"; do
        if [[ "$d" == "$choice" ]]; then
          PROFILE_NAME="$d"
          matched=1
          break
        fi
      done
      if [[ "$matched" -eq 1 ]]; then
        break
      fi
      echo "Invalid selection '${choice}'. Enter 1-${#PROFILE_DIRS[@]} or an exact profile directory name." >&2
    done
  fi
fi

if [[ -n "$PROFILE_NAME" ]]; then
  if [[ "$PROFILE_NAME" == "." || "$PROFILE_NAME" == ".." || "$PROFILE_NAME" == -* || "$PROFILE_NAME" == */* || "$PROFILE_NAME" == *\\* ]]; then
    echo "start-chrome.sh: invalid Chrome profile directory name: ${PROFILE_NAME}" >&2
    exit 2
  fi
fi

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

CHROME_ARGS=(
  --remote-debugging-address=127.0.0.1
  --remote-debugging-port="$CDP_PORT"
  --user-data-dir="$PROFILE_DIR"
)
if [[ -n "$PROFILE_NAME" ]]; then
  CHROME_ARGS+=(--profile-directory="$PROFILE_NAME")
  echo "Launching Chrome CDP on 127.0.0.1:${CDP_PORT} (user-data-dir: ${PROFILE_DIR}, profile: ${PROFILE_NAME})"
else
  echo "Launching Chrome CDP on 127.0.0.1:${CDP_PORT} (profile: ${PROFILE_DIR})"
fi
CHROME_ARGS+=(
  --no-first-run
  --no-default-browser-check
  --disable-background-timer-throttling
  --disable-renderer-backgrounding
  --disable-backgrounding-occluded-windows
  "$START_URL"
)

exec "$CHROME_BIN" "${CHROME_ARGS[@]}"

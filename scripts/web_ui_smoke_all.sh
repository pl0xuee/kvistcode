#!/usr/bin/env bash
# Runs every real-browser smoke script of the desktop web UI (scripts/web_ui_smoke*.mjs) one after
# another against target/debug/kvistcode-server, then prints a PASS/FAIL table. Each script starts
# its own scratch server and headless Chrome on its own ports and removes them at the end; a
# failure doesn't stop the run. Exits non-zero if any script failed.
#
#   scripts/web_ui_smoke_all.sh [--build] [name ...]     names: base A B1 B2 C D E F G H I J followups phonescroll loadearlier
#
# --build first runs `npm ci && npm run build` in apps/remote, `npm ci && npm run build:web` in
# apps/desktop and `cargo build -p kvistcode-server` (it embeds both web apps). Needs Node 22+,
# python3, git and google-chrome-stable / chromium (or $CHROME). Logs go to target/web-ui-smoke/.
# SMOKE_TIMEOUT (seconds, default 600) caps each script.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
root=$(pwd)

build=0
names=()
for a in "$@"; do
  case "$a" in
    --build) build=1 ;;
    -h | --help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *) names+=("$a") ;;
  esac
done
[ ${#names[@]} -eq 0 ] && names=(base A B1 B2 C D E F G H I J followups phonescroll loadearlier)

# A private temp folder (the system /tmp can fill up), removed at the end.
mkdir -p "${XDG_CACHE_HOME:-$HOME/.cache}"
TMPDIR=$(mktemp -d -p "${XDG_CACHE_HOME:-$HOME/.cache}" kvt-smoke-all.XXXX)
export TMPDIR
trap 'rm -rf "$TMPDIR"' EXIT
# Never the real keyring or session bus, whatever a script forgets.
export KVISTCODE_SECRETS=memory DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent/bus

if [ -z "${CHROME:-}" ]; then
  for c in google-chrome-stable google-chrome chromium chromium-browser; do
    if command -v "$c" >/dev/null; then
      CHROME=$c
      break
    fi
  done
fi
[ -n "${CHROME:-}" ] || { echo "no Chrome or Chromium on PATH (set CHROME)" >&2; exit 2; }
export CHROME

if [ "$build" = 1 ]; then
  echo "== build"
  (cd apps/remote && npm ci --no-audit --no-fund && npm run build) || exit 2
  (cd apps/desktop && npm ci --no-audit --no-fund && npm run build:web) || exit 2
  cargo build -p kvistcode-server --locked || exit 2
fi
[ -x target/debug/kvistcode-server ] || { echo "target/debug/kvistcode-server is missing: run with --build" >&2; exit 2; }

logs=$root/target/web-ui-smoke
mkdir -p "$logs"
results=()
failed=0
for n in "${names[@]}"; do
  if [ "$n" = base ]; then script=scripts/web_ui_smoke.mjs; else script=scripts/web_ui_smoke_$n.mjs; fi
  if [ ! -f "$script" ]; then
    results+=("$(printf '%-5s %-5s %s' "$n" FAIL "no such script")")
    failed=1
    continue
  fi
  echo "== $n ($script)"
  start=$(date +%s)
  timeout --kill-after=30 "${SMOKE_TIMEOUT:-600}" node "$script" >"$logs/$n.log" 2>&1
  rc=$?
  took=$(($(date +%s) - start))
  # The pairing codes in the logs are spent or expire, but keep them out anyway.
  sed -i -E 's/(#pair=)[A-Za-z0-9_%.-]+/\1…/g' "$logs/$n.log"
  if [ $rc -eq 0 ]; then
    results+=("$(printf '%-5s %-5s %4ss' "$n" PASS "$took")")
    tail -n 3 "$logs/$n.log" | sed 's/^/   /'
  else
    results+=("$(printf '%-5s %-5s %4ss  exit %s, log: %s' "$n" FAIL "$took" "$rc" "${logs#"$root"/}/$n.log")")
    failed=1
    # The error first: a timeout message can carry a page dump longer than the tail.
    grep -m 5 -E '^(Error|.*Error:|.*timed out|\s*FAIL\b)' "$logs/$n.log" | cut -c1-300 | sed 's/^/   ! /'
    tail -n 40 "$logs/$n.log" | sed 's/^/   /'
  fi
done

echo
echo "web UI smoke results"
printf '%s\n' "${results[@]}"
exit $failed

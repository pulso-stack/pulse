#!/usr/bin/env bash
# page.yml, job `csp`: the dashboard page in headless Chrome with its Content-Security-Policy,
# on a desktop and on a phone viewport. Fails on any CSP violation, when the header is missing,
# or when the page script did not run (the CPU value is still the placeholder). It also
# checks that the AI card shows a waiting session and the two usage bars of Claude Code.
#
#   bash tests/ci/page-csp.sh <pulso-headless binary> <output dir>
#
# First a control: a data: page whose own policy blocks its inline script must be reported,
# so a silent Chrome cannot make this check pass by accident.
set -euo pipefail

bin="$1"
out="$2"
mkdir -p "$out"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Page CSP::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"

# run_chrome <name> <url> [extra Chrome args...]
# Loads <url>, lets the page run for 6 s of virtual time, writes the DOM to <name>.html and
# Chrome's log (console messages included) to <name>.log.
run_chrome() {
  local name="$1" url="$2"
  shift 2
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --enable-logging=stderr --v=0 --virtual-time-budget=6000 \
    --user-data-dir="$out/profile-$name" "$@" --dump-dom "$url" \
    > "$out/$name.html" 2> "$out/$name.log" || true
}

# Chrome's violation messages ("Refused to ... because it violates the following Content
# Security Policy directive", newer: "... violates the following ... The action has been
# blocked"). Matching the message text, not the words "Content-Security-Policy", which the
# control page's own URL contains. The automatic /favicon.ico request is left out: the page has
# no icon, the server answers 404 anyway, and a user sees nothing.
violations() {
  grep -E -i "violates the following Content Security Policy|Refused to (execute|apply|load|connect|evaluate|frame)" "$1" \
    | grep -v -i "favicon\.ico" || true
}

# --- Control ---------------------------------------------------------------------------------
control='data:text/html,<meta http-equiv="Content-Security-Policy" content="script-src '"'"'none'"'"'"><script>document.title="ran"</script>'
run_chrome control "$control"
if [ -z "$(violations "$out/control.log")" ]; then
  echo "::error title=Page CSP::Control failed: Chrome did not log the violation of a page that breaks its own policy, so this check cannot see violations."
  tail -n 40 "$out/control.log"
  exit 1
fi
echo "Control: Chrome reports CSP violations in its log."

# --- Server ----------------------------------------------------------------------------------
# One AI agent session waiting for the user, as `pulso --ai-hook` writes it, so the page also
# renders its AI card under the policy.
ai_dir="$out/ai"
mkdir -p "$ai_dir"
printf '{"tool":"claude","session":"csp-check","state":"waiting","since":%s}' "$(date +%s)" \
  > "$ai_dir/session-claude-csp-check.json"
# And Claude Code's plan usage, as `pulso --statusline` keeps it, for the usage bars.
now="$(date +%s)"
printf '{"tool":"claude","time":%s,"model":"Opus","fiveHour":{"used":62.0,"length":18000,"resetsAt":%s},"week":{"used":41.0,"length":604800,"resetsAt":%s}}' \
  "$now" "$((now + 3600))" "$((now + 86400))" > "$ai_dir/usage-claude.json"
"$bin" --fake-metrics --ai-dir "$ai_dir" --port auto > "$out/server.out" 2> "$out/server.log" &
server=$!
trap 'kill "$server" 2>/dev/null || true' EXIT
port=""
for _ in $(seq 1 100); do
  port="$(sed -n 's|^Pulso: server at http://localhost:\([0-9]*\)/$|\1|p' "$out/server.out" | head -n 1)"
  [ -n "$port" ] && break
  sleep 0.1
done
if [ -z "$port" ]; then
  echo "::error title=Page CSP::pulso-headless did not start."
  cat "$out/server.log"
  exit 1
fi
url="http://localhost:$port/"

header="$(curl -s -D - -o /dev/null "$url" | tr -d '\r' | sed -n 's/^[Cc]ontent-[Ss]ecurity-[Pp]olicy: //p')"
if [ -z "$header" ]; then
  echo "::error title=Page CSP::The page is served without a Content-Security-Policy header."
  exit 1
fi
echo "Policy: $header"

# The fake sampler reports ready only after its first tick (about one second); Chrome's virtual
# time would run all the page's polls before that.
ready=false
for _ in $(seq 1 100); do
  if curl -s "${url}api/stats" | grep -q '"ready":true'; then ready=true; break; fi
  sleep 0.1
done
if [ "$ready" != true ]; then
  echo "::error title=Page CSP::/api/stats never reported ready."
  exit 1
fi

# --- Desktop and phone -----------------------------------------------------------------------
failed=0
phone_ua='Mozilla/5.0 (Linux; Android 9; MIX 2) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36'
run_chrome desktop "$url" --window-size=1366,900
run_chrome phone "$url" --window-size=412,915 --user-agent="$phone_ua" --force-device-scale-factor=2.625
for name in desktop phone; do
  found="$(violations "$out/$name.log")"
  if [ -n "$found" ]; then
    echo "::error title=Page CSP ($name)::The page breaks its policy:"
    echo "$found"
    failed=1
  fi
  if ! grep -q -E 'id="cpuValue">[0-9]' "$out/$name.html"; then
    echo "::error title=Page CSP ($name)::The page script did not fill in the values (blocked or not run)."
    grep -o -E 'id="cpuValue">[^<]*' "$out/$name.html" || echo "(no cpuValue element in the DOM dump)"
    failed=1
  fi
  if ! grep -q -E 'class="card waiting" id="ai"' "$out/$name.html"; then
    echo "::error title=Page CSP ($name)::The AI card was not shown for a waiting session."
    grep -o -E '<section[^>]*id="ai"[^>]*>' "$out/$name.html" || echo "(no ai element in the DOM dump)"
    failed=1
  fi
  if [ "$(grep -o 'class="ai-window"' "$out/$name.html" | wc -l | tr -d '[:space:]')" != 2 ]; then
    echo "::error title=Page CSP ($name)::The AI card does not show the two usage bars (5 hours, week)."
    failed=1
  fi
  [ "$failed" -eq 0 ] && echo "$name: no violation, page script ran."
done
exit "$failed"

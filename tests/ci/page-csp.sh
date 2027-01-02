#!/usr/bin/env bash
# page.yml, job `csp`: the dashboard page in headless Chrome with its Content-Security-Policy,
# on a desktop and on a phone viewport. Fails on any CSP violation, when the header is missing,
# or when the page script did not run (the CPU value is still the placeholder). It also
# checks that the AI card shows a waiting session and the two usage bars of Claude Code, and
# that cards turned off (--hide-cards) are hidden, send no data and leave a clean layout.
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
server=""
trap '[ -z "$server" ] || kill "$server" 2>/dev/null || true' EXIT

# start_server <name> [extra pulso-headless args...]
# Stops the server started before, starts one with the fake sampler and the AI folder, waits
# until /api/stats reports ready and sets $url. Its output goes to <name>.out and <name>.err.
start_server() {
  local name="$1" port="" ready=false
  shift
  if [ -n "$server" ]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  "$bin" --fake-metrics --ai-dir "$ai_dir" --port auto "$@" > "$out/$name.out" 2> "$out/$name.err" &
  server=$!
  for _ in $(seq 1 100); do
    port="$(sed -n 's|^Pulso: server at http://localhost:\([0-9]*\)/$|\1|p' "$out/$name.out" | head -n 1)"
    [ -n "$port" ] && break
    sleep 0.1
  done
  if [ -z "$port" ]; then
    echo "::error title=Page CSP::pulso-headless did not start ($name)."
    cat "$out/$name.err"
    exit 1
  fi
  url="http://localhost:$port/"
  # The fake sampler reports ready only after its first tick (about one second); Chrome's
  # virtual time would run all the page's polls before that.
  for _ in $(seq 1 100); do
    if curl -s "${url}api/stats" | grep -q '"ready":true'; then ready=true; break; fi
    sleep 0.1
  done
  if [ "$ready" != true ]; then
    echo "::error title=Page CSP::/api/stats never reported ready ($name)."
    exit 1
  fi
}

start_server server

header="$(curl -s -D - -o /dev/null "$url" | tr -d '\r' | sed -n 's/^[Cc]ontent-[Ss]ecurity-[Pp]olicy: //p')"
if [ -z "$header" ]; then
  echo "::error title=Page CSP::The page is served without a Content-Security-Policy header."
  exit 1
fi
echo "Policy: $header"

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

# --- Hidden cards ----------------------------------------------------------------------------
# The cards the user turned off: /api/stats lists them, sends no data for them and still keeps
# the strict contract; the page hides them and lays out the rest, without a violation.

# The classes of the page's #app element in a DOM dump (nothing when the dump has none, so the
# class checks below report it).
app_classes() {
  grep -o -E '<div id="app" class="[^"]*"' "$1" | head -n 1 | sed -e 's/.*class="//' -e 's/"$//' || true
}

# check_hidden <name> <cards turned off, with commas> <classes wanted> <classes not wanted>
#              [more options of pulso-headless]
check_hidden() {
  local name="$1" list="$2" wanted="$3" unwanted="$4" stats found classes card class
  start_server "server-$name" --hide-cards "$list" "${@:5}"
  stats="$(curl -s "${url}api/stats")"
  if ! printf '%s' "$stats" | grep -q -F "\"hidden\":[\"${list//,/\",\"}\"]"; then
    echo "::error title=Page cards ($name)::/api/stats does not list the hidden cards: $stats"
    failed=1
  fi
  if ! "$bin" --check-contract "$url" --strict > "$out/contract-$name.out" 2>&1; then
    echo "::error title=Page cards ($name)::The sample with hidden cards breaks the strict contract."
    cat "$out/contract-$name.out"
    failed=1
  fi
  run_chrome "$name" "$url" --window-size=412,915 --user-agent="$phone_ua" --force-device-scale-factor=2.625
  found="$(violations "$out/$name.log")"
  if [ -n "$found" ]; then
    echo "::error title=Page cards ($name)::The page breaks its policy:"
    echo "$found"
    failed=1
  fi
  for card in clock ai cpu ram gpu net processes disks weather; do
    case ",$list," in
      *",$card,"*)
        if ! grep -q -F "data-card=\"$card\" hidden" "$out/$name.html"; then
          echo "::error title=Page cards ($name)::The $card card is turned off but the page shows it."
          failed=1
        fi ;;
      *)
        if grep -q -F "data-card=\"$card\" hidden" "$out/$name.html"; then
          echo "::error title=Page cards ($name)::The $card card is on but the page hides it."
          failed=1
        fi ;;
    esac
  done
  classes="$(app_classes "$out/$name.html")"
  for class in $wanted; do
    case " $classes " in
      *" $class "*) ;;
      *) echo "::error title=Page cards ($name)::#app lacks the class $class (it has: $classes)."; failed=1 ;;
    esac
  done
  for class in $unwanted; do
    case " $classes " in
      *" $class "*) echo "::error title=Page cards ($name)::#app has the class $class (it has: $classes)."; failed=1 ;;
    esac
  done
}

# Clock, GPU, Network and Top processes off: three cards and the AI card are left.
check_hidden some clock,gpu,net,processes,weather "m3 has-ai" "has-top m5"
some_stats="$(curl -s "${url}api/stats")"
if printf '%s' "$some_stats" | grep -q -F '"processes":'; then
  echo "::error title=Page cards (some)::/api/stats names programs although their card is off."
  failed=1
fi
for want in '"host":""' '"gpu":null' '"net":{"down":0,"up":0}'; do
  if ! printf '%s' "$some_stats" | grep -q -F "$want"; then
    echo "::error title=Page cards (some)::/api/stats still has data of a hidden card (expected $want)."
    failed=1
  fi
done
if ! grep -q -E 'id="cpuValue">[0-9]' "$out/some.html"; then
  echo "::error title=Page cards (some)::The CPU card is on but shows no value."
  failed=1
fi
if ! grep -q -F 'id="gpuValue">--<' "$out/some.html"; then
  echo "::error title=Page cards (some)::The hidden GPU card was filled in."
  failed=1
fi

# Top processes on (it is off in a new installation): six cards, and one line for each program.
check_hidden busy clock,weather "m6 has-ai" "has-top m5" --top-processes
if [ "$(grep -o 'class="process-row"' "$out/busy.html" | wc -l | tr -d '[:space:]')" != 5 ] || ! grep -q -F '>example-browser<' "$out/busy.html"; then
  echo "::error title=Page cards (busy)::The Top processes card does not list the five programs."
  failed=1
fi

# The Weather card (also off in a new installation): a photo from Pulso, without a violation.
check_hidden sky clock,gpu,net,processes "m4 has-ai" "has-top m5" --weather
if ! grep -q -F 'src="sky/rain.webp"' "$out/sky.html"; then
  echo "::error title=Page cards (sky)::The Weather card does not show its photo."
  failed=1
fi
# The same photo behind the clock, while that card is off.
check_hidden clock-sky gpu,net,processes,weather "m3 has-ai has-top" "m5" --weather
if ! grep -q -E 'id="clockSky"[^>]* src="sky/rain.webp"' "$out/clock-sky.html" || grep -q -E 'id="clockWeather" hidden' "$out/clock-sky.html"; then
  echo "::error title=Page cards (clock-sky)::The clock does not show the weather over its photo."
  failed=1
fi
for photo in sun sun-cloud cloud fog rain storm snow moon moon-cloud; do
  if [ "$(curl -s -o /dev/null -w '%{http_code} %{content_type}' "${url}sky/$photo.webp")" != '200 image/webp' ]; then
    echo "::error title=Page cards (sky)::The photo $photo is not served."
    failed=1
  fi
done

# Every card off: the page says so instead of staying empty.
check_hidden none clock,ai,cpu,ram,gpu,net,processes,disks,weather "m0" "has-top has-ai m5"
if ! grep -q -F '<p id="empty">Every card is turned off' "$out/none.html"; then
  echo "::error title=Page cards (none)::The page does not say that every card is turned off."
  failed=1
fi
# --- Claude Code without usage numbers -------------------------------------------------------
# A session but no usage file, as when Claude Code runs only in its desktop app: one line says
# where the numbers come from, and there are no bars.
# The line as the page shows it: the text alone is in the page's own script as well.
hint='class="ai-hint">Claude plan usage shows after an answer in a terminal.<'
if grep -q -F "$hint" "$out/desktop.html"; then
  echo "::error title=Page AI usage::The page asks for a terminal although there are usage numbers."
  failed=1
fi
mkdir -p "$out/ai-no-usage"
cp "$ai_dir/session-claude-csp-check.json" "$out/ai-no-usage/"
ai_dir="$out/ai-no-usage"
start_server server-nousage
run_chrome nousage "$url" --window-size=412,915 --user-agent="$phone_ua" --force-device-scale-factor=2.625
if ! "$bin" --check-contract "$url" --strict > "$out/contract-nousage.out" 2>&1; then
  echo "::error title=Page AI usage::The sample without usage numbers breaks the strict contract."
  cat "$out/contract-nousage.out"
  failed=1
fi
if ! grep -q -F "$hint" "$out/nousage.html" || grep -q -F 'class="ai-window"' "$out/nousage.html" || [ -n "$(violations "$out/nousage.log")" ]; then
  echo "::error title=Page AI usage::The page does not explain the missing usage numbers, shows bars, or breaks its policy."
  failed=1
fi
[ "$failed" -eq 0 ] && echo "hidden cards: listed, emptied, hidden by the page; missing usage numbers explained; no violation."
exit "$failed"

#!/usr/bin/env bash
# page.yml, job `csp`: the layout of the dashboard page on a phone, in landscape and in
# portrait, with a full AI card (six sessions and the two usage bars of Claude Code), a 12-hour
# clock and a long date. Fails when the clock, the date, the status, a card's value or a row of
# the AI card is cut off, when the clock is not on one line, or when the AI card takes more than
# half of the height in landscape. On lower landscape screens only the top card and the sessions are
# checked. In landscape the sessions must be on the left of the AI card and the plan limits on the
# right, also when Codex's limits are shown; in portrait the limits are below the sessions.
#
# Not checked, because a screen this small has no room for them in this state: the charts, the
# small info lines, the list of disks, and, in portrait, the end of the AI card when Codex's usage
# is shown as well.
#
#   bash tests/ci/page-layout.sh <pulso-headless binary> <output dir>
#
# The page is measured from a copy of index.html (a `file:` page) with two scripts added: one
# answers the page's requests with the JSON that pulso-headless served, one measures the
# elements and writes the result into the DOM, which Chrome then dumps. The served page cannot
# be measured this way: its Content-Security-Policy allows no added script.
#
# Each direction has a control first: the same page with the old rules must be reported as cut
# off, so a measurement that sees nothing cannot make this check pass by accident.
set -euo pipefail

bin="$1"
out="$2"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
page="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/index.html"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Page layout::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"

# --- Server ----------------------------------------------------------------------------------
# Six sessions (the most the server reports) and Claude Code's plan usage.
ai_dir="$out/ai"
mkdir -p "$ai_dir"
now="$(date +%s)"
for n in 1 2 3 4 5 6; do
  printf '{"tool":"claude","session":"s%s-layout","state":"working","since":%s}' "$n" "$((now - n * 60))" \
    > "$ai_dir/session-claude-s$n-layout.json"
done
printf '{"tool":"claude","time":%s,"model":"Opus","fiveHour":{"used":100.0,"length":18000,"resetsAt":%s},"week":{"used":41.0,"length":604800,"resetsAt":%s}}' \
  "$now" "$((now + 14400))" "$((now + 86400))" > "$ai_dir/usage-claude.json"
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
  echo "::error title=Page layout::pulso-headless did not start."
  cat "$out/server.log"
  exit 1
fi

# The fake sampler reports ready only after its first tick (about one second).
ready=false
for _ in $(seq 1 100); do
  if curl -s "http://localhost:$port/api/stats" -o "$out/stats.json" && grep -q '"ready":true' "$out/stats.json"; then
    ready=true
    break
  fi
  sleep 0.1
done
if [ "$ready" != true ]; then
  echo "::error title=Page layout::/api/stats never reported ready."
  exit 1
fi
sessions="$(grep -o '"state":"working"' "$out/stats.json" | wc -l | tr -d '[:space:]' || true)"
if [ "$sessions" != 6 ] || ! grep -q '"fiveHour"' "$out/stats.json" || ! grep -q '"week"' "$out/stats.json"; then
  echo "::error title=Page layout::/api/stats does not hold the six sessions and the two usage windows."
  cat "$out/stats.json"
  exit 1
fi
if grep -q -i '</script' "$out/stats.json"; then
  echo "::error title=Page layout::The JSON cannot be put into a script element."
  exit 1
fi

# --- The two added scripts -------------------------------------------------------------------
# Before the page script: every request of the page gets the saved JSON, with a new time, so
# the page keeps showing "connected". The time is a fixed evening with a long date, and the
# clock and the date are written the en-US way whatever the language of this Chrome is, so the
# top card always holds its widest text ("10:28 PM", "Wednesday, September 30").
{
  printf '<script type="application/json" id="layoutStats">'
  cat "$out/stats.json"
  printf '</script>\n'
  cat <<'EOF'
<script>
(function () {
  var stats = JSON.parse(document.getElementById('layoutStats').textContent);
  var time = Date.prototype.toLocaleTimeString, date = Date.prototype.toLocaleDateString;
  Date.prototype.toLocaleTimeString = function (locales, options) { return time.call(this, 'en-US', options); };
  Date.prototype.toLocaleDateString = function (locales, options) { return date.call(this, 'en-US', options); };
  var polls = 0;
  window.fetch = function () {
    polls += 1;
    stats.time = '2026-09-30T22:28:' + (polls < 10 ? '0' : '') + polls;
    return Promise.resolve({ ok: true, status: 200, json: function () { return Promise.resolve(stats); } });
  };
})();
</script>
EOF
} > "$out/before.html"

# After the page script: an element is cut off when it has no height or reaches outside its
# card (cards hide what does not fit).
cat > "$out/after.html" <<'EOF'
<script>
setTimeout(function () {
  var cut = [];
  var check = function (el, name) {
    var a = el.getBoundingClientRect(), b = el.closest('.card').getBoundingClientRect();
    var inside = a.height > 0 && a.width > 0 && a.top >= b.top - 0.5 && a.bottom <= b.bottom + 0.5 &&
      a.left >= b.left - 0.5 && a.right <= b.right + 0.5;
    if (!inside) cut.push(name);
  };
  ['clock', 'date', 'status', 'cpuValue', 'ramValue', 'gpuValue', 'downValue', 'upValue', 'aiTitle'].concat(document.getElementById('clockWeather').hidden ? [] : ['weatherIcon', 'weatherTemp', 'weatherRange'], document.getElementById('weather').hidden ? [] : ['skyPlace', 'skyTemp', 'skyName', 'skyRange']).forEach(function (id) {
    check(document.getElementById(id), id);
  });
  // In the strip the city and the range are there when there is room, not below the line.
  var line = document.getElementById('clockWeather'), range = document.getElementById('weatherRange');
  if (!line.hidden && document.querySelector('#app.strip') && range.getBoundingClientRect().bottom > line.getBoundingClientRect().bottom + 1) cut.push('weatherRange');
  // Around a wide clock or AI card the others are low: a small line is whole or not there, never cut in half.
  var checkInfo = function (name) {
    if (!document.querySelector('#app.flow')) return;
    ['ramInfo', 'gpuInfo'].forEach(function (id) {
      var el = document.getElementById(id);
      if (getComputedStyle(el).visibility === 'hidden' || !el.getClientRects().length) return;
      if (el.clientHeight < el.scrollHeight - 2) cut.push(name + id);
      check(el, name + id);
    });
  };
  checkInfo('');
  var rows = document.querySelectorAll('#aiList .ai-row, #aiList .bar');
  rows.forEach(function (el, i) { check(el, 'ai' + (i + 1)); });
  // A text that does not fit its line ends in dots, or runs out of its box.
  document.querySelectorAll('#aiList .name, #aiList .note, #aiList .pill, #aiList .label, #aiList .pace, #aiList .reset').forEach(function (el, i) {
    if (el.scrollWidth > el.clientWidth + 1) cut.push('aiText' + (i + 1));
  });
  // The label of a working session keeps its colour when another session waits.
  var card = document.getElementById('ai'), pill = document.querySelector('#aiList .working .pill');
  var colour = function () { return pill ? getComputedStyle(pill).backgroundColor : 'none'; };
  var calm = colour();
  card.classList.add('waiting');
  if (calm === 'none' || colour() !== calm) cut.push('aiLabelColour');
  card.classList.remove('waiting');
  // Where the plan limits are, seen from the sessions.
  var sessions = [], limits = [];
  document.querySelectorAll('#aiList .ai-row').forEach(function (el) {
    (el.closest('.ai-usage') ? limits : sessions).push(el.getBoundingClientRect());
  });
  var all = function (test) { return sessions.length > 0 && limits.length > 0 && sessions.every(function (s) { return limits.every(function (l) { return test(s, l); }); }); };
  var place = all(function (s, l) { return l.left >= s.right; }) && limits[0].top <= sessions[0].top + 1 ? 'right'
    : all(function (s, l) { return l.top >= s.bottom && Math.abs(l.left - s.left) < 1; }) ? 'below' : 'mixed';
  var ai = document.getElementById('ai').getBoundingClientRect();
  var app = document.getElementById('app').getBoundingClientRect();
  var clock = document.getElementById('clock');
  // Cycle a single live page through the built-in themes, then an older sample.
  // Keep this separate from the negative controls and deliberately short viewports.
  var sample = JSON.parse(document.getElementById('layoutStats').textContent);
  if ((innerWidth === 785 && innerHeight === 393) || (innerWidth === 393 && innerHeight === 785)) {
    var initial = getComputedStyle(document.body).backgroundColor;
    ['aurora', 'orbita', 'serra', 'terminal', 'blocos', 'blueprint', 'transit', 'hifi', 'riso', undefined].forEach(function (name) {
      sample.theme = name;
      render(sample);
      fitClock();
      var root = document.documentElement;
      if (root.dataset.theme !== name || (getComputedStyle(document.body).backgroundColor === initial) !== !name) {
        cut.push('theme-' + name);
      }
      ['clock', 'date', 'status', 'cpuValue', 'ramValue', 'gpuValue', 'downValue', 'upValue'].forEach(function (id) {
        check(document.getElementById(id), name + '-' + id);
      });
      checkInfo(name + '-');
      // The CPU card draws its chart, and a session that waits, or a lost connection, does not look like the usual.
      var chart = document.getElementById('cpuChart'), look = function (el) { var s = getComputedStyle(el); return s.backgroundColor + s.color; };
      if (chart.clientHeight && !chart.getContext('2d').getImageData(0, 0, chart.width, chart.height).data.some(Boolean)) cut.push(name + '-chart');
      var row = document.querySelector('#aiList .ai-row'), label = row.querySelector('.pill'), status = document.getElementById('status');
      var looks = ['idle', 'working', 'done', 'waiting'].map(function (state) { row.className = 'ai-row ' + state; return look(row) + look(label); });
      if (looks.indexOf(looks[3]) !== 3 || looks[1] === looks[2]) cut.push(name + '-states');
      row.className = 'ai-row working';
      var online = look(status);
      status.classList.add('off');
      if (look(status) === online) cut.push(name + '-off');
      status.classList.remove('off');
    });
  }
  window.parent.postMessage([
    'viewport=' + window.innerWidth + 'x' + window.innerHeight,
    'landscape=' + window.matchMedia('(orientation: landscape)').matches,
    'status=' + document.getElementById('status').textContent,
    'clock=' + document.getElementById('clock').textContent,
    'clock-size=' + Math.round(parseFloat(getComputedStyle(clock).fontSize)),
    'clock-lines=' + Math.round(clock.getBoundingClientRect().height / parseFloat(getComputedStyle(clock).fontSize)),
    'date=' + document.getElementById('date').textContent,
    'programs=' + (document.getElementById('processes').hidden ? 'hidden' : 'shown'),
    'ai-rows=' + rows.length,
    'kiro-credits=' + document.querySelector('#aiList .name').textContent.includes('Kiro · 0.75 cr'),
    'ai-limits=' + place,
    'ai-share=' + Math.round(100 * ai.height / app.height),
    'cut=' + (cut.length ? cut.join(',') : 'none'),
    ''
  ].join('\n'), '*');
}, 3000);
</script>
EOF

# The page asks for the system font, which is another one on every machine. The copy names one:
# Liberation Sans comes with Chrome on Linux and is as wide as Arial.
cat > "$out/font.html" <<'EOF'
<style>
  body { font-family: "Liberation Sans", Arial, sans-serif; }
</style>
EOF

# What the page gets to see; a case can put another file here.
before="$out/before.html"

# make_page <name> [extra file put before </head>]
# Writes <name>-page.html, the copy of index.html with the font and the two scripts, and
# <name>-frame.html, which shows that copy in a frame of the size of the phone screen and
# writes the lines the copy sends into its own DOM. A frame, because Chrome does not make
# every window size. The page script starts at the only line that is exactly "<script>".
make_page() {
  awk -v before="$before" -v after="$out/after.html" -v font="$out/font.html" -v head="${2:-}" '
    $0 == "</head>" { while ((getline line < font) > 0) print line }
    $0 == "</head>" && head != "" { while ((getline line < head) > 0) print line }
    $0 == "<script>" { while ((getline line < before) > 0) print line }
    { print }
    $0 == "</script>" { while ((getline line < after) > 0) print line }
  ' "$page" > "$out/$1-page.html"
  if [ "$(grep -c 'id="layoutStats"' "$out/$1-page.html")" != 1 ] || [ "$(grep -c 'window.parent.postMessage' "$out/$1-page.html")" != 1 ] ||
     [ "$(grep -c '"Liberation Sans"' "$out/$1-page.html")" != 1 ]; then
    echo "::error title=Page layout::index.html changed shape: the font and the two test scripts were not added exactly once."
    exit 1
  fi
  cat > "$out/$1-frame.html" <<EOF
<!DOCTYPE html>
<meta charset="utf-8">
<body style="margin:0">
<iframe src="$1-page.html" style="display:block;border:0;width:${width}px;height:${height}px"></iframe>
<script>
window.addEventListener('message', function (event) {
  var result = document.createElement('pre');
  result.id = 'layout';
  result.textContent = String(event.data);
  document.body.appendChild(result);
});
</script>
EOF
}

# measure <name>
# Lets the page run for 6 s of virtual time and writes the measured lines to <name>.txt.
measure() {
  local name="$1"
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --enable-logging=stderr --v=0 --virtual-time-budget=6000 \
    --user-data-dir="$out/profile-$name" --window-size=1000,700 \
    --dump-dom "file://$out/$name-frame.html" > "$out/$name.html" 2> "$out/$name.log" || true
  sed -n '/<pre id="layout"/,/<\/pre>/p' "$out/$name.html" | sed -e 's/<[^>]*>//g' -e '/^$/d' > "$out/$name.txt"
  echo "--- $name"
  cat "$out/$name.txt"
}

value() { sed -n "s/^$2=//p" "$out/$1.txt" | head -n 1; }

# check_control <name>
# The page with the old rules must be reported as cut off.
check_control() {
  local name="$1"
  if [ "$(value "$name" viewport)" != "${width}x$height" ] || [ "$(value "$name" landscape)" != "$landscape" ] || [ "$(value "$name" ai-rows)" != 9 ] || [ "$(value "$name" cut)" = none ] || [ -z "$(value "$name" cut)" ] || [ "$(value "$name" clock-lines)" != 2 ] || [ "$(value "$name" ai-limits)" != below ]; then
    echo "::error title=Page layout::Control failed ($name): the page with the old rules was not reported as cut off with a clock on two lines, so this check cannot see a broken layout."
    tail -n 20 "$out/$name.log"
    exit 1
  fi
  echo "Control ($name): a cut-off layout is reported."
}

# check_place <name> <shape of the AI card>
# The plan limits are to the right of the sessions in landscape and below them in portrait and in the
# tall AI card.
check_place() {
  local want=below
  if [ "$landscape" = true ] && [ "$2" != tall ]; then want=right; fi
  if [ "$(value "$1" ai-limits)" != "$want" ]; then
    echo "::error title=Page layout::The plan limits are '$(value "$1" ai-limits)', not '$want' of the sessions ($1)."
    failed=1
  fi
}

# check_clock <name>
# The clock must not shrink to make room for less important lines.
check_clock() {
  local size
  size="$(value "$1" clock-size)"
  if ! [[ "$size" =~ ^[0-9]+$ ]] || [ "$size" -lt 40 ]; then
    echo "::error title=Page layout::The clock is only ${size:-?} px high in $1 (at least 40)."
    failed=1
  fi
}

# check_page <name> [number of rows and bars in the AI card] [shape of the AI card]
# The page as it is must show everything. Sets failed=1 when it does not.
check_page() {
  local name="$1" rows="${2:-9}"
  check_place "$name" "${3:-wide}"
  check_clock "$name"
  if [ "$(value "$name" viewport)" != "${width}x$height" ] || [ "$(value "$name" landscape)" != "$landscape" ] || [ "$(value "$name" status)" != connected ] || [ "$(value "$name" ai-rows)" != "$rows" ]; then
    echo "::error title=Page layout::The page did not render the six sessions and the usage bars ($name)."
    tail -n 20 "$out/$name.log"
    failed=1
  fi
  if [ "$(value "$name" cut)" != none ]; then
    echo "::error title=Page layout::Cut off in $name: $(value "$name" cut)"
    failed=1
  fi
  if [ "$(value "$name" clock-lines)" != 1 ]; then
    echo "::error title=Page layout::The clock is not on one line ($name)."
    failed=1
  fi
}

cat > "$out/old-rules.html" <<'EOF'
<style>
  @media (orientation: landscape) {
    #app.has-ai { grid-template-rows: 1fr auto; }
    #aiList { column-count: 1; }
    #aiList.split { display: block; }
    #aiList.split .ai-limits { margin-top: 0; }
    #aiList.many .ai-row { padding: 1.5px 0; line-height: 19px; }
    #clock { font-size: clamp(48px, 8.5vw, 150px) !important; white-space: normal !important; }
  }
  @media (orientation: portrait) {
    #clock { font-size: clamp(64px, 22vw, 130px) !important; white-space: normal !important; }
    #app.has-ai:not(.m0) .net-row { gap: 14px; }
    #app.has-ai:not(.m0) .net-row .value { font-size: clamp(24px, 7vw, 44px); }
  }
</style>
EOF
failed=0

# --- Landscape -------------------------------------------------------------------------------
# The screen of the Mi MIX 2 in landscape and in full screen: 2160 x 1080 pixels at 2.75.
width=785
height=393
landscape=true
make_page control "$out/old-rules.html"
measure control
check_control control
make_page landscape
measure landscape
check_page landscape
# One Kiro row alongside the five other sessions. The credits must fit the phone.
sed 's/"tool":"claude"/"tool":"kiro","lastTurnCredits":0.75/' "$out/before.html" > "$out/before-kiro.html"
before="$out/before-kiro.html"
make_page landscape-kiro
measure landscape-kiro
check_page landscape-kiro
if [ "$(value landscape-kiro kiro-credits)" != true ]; then
  echo "::error title=Page layout::The Kiro session lacks its reported turn credits."
  failed=1
fi
before="$out/before.html"
share="$(value landscape ai-share)"
if ! [[ "$share" =~ ^[0-9]+$ ]] || [ "$share" -gt 50 ]; then
  echo "::error title=Page layout::The AI card takes ${share:-?} % of the height in landscape (at most 50)."
  failed=1
fi

# The limits of Codex as well, as high as those of Claude Code.
sed -E 's/("usage":\[)(\{"tool":")claude("[^]]*\})\]/\1\2claude\3,\2codex\3]/' "$out/before.html" > "$out/before-both.html"
if ! grep -q '"usage":\[{"tool":"claude".*{"tool":"codex"' "$out/before-both.html"; then
  echo "::error title=Page layout::The sample with the limits of both tools was not made."
  exit 1
fi
before="$out/before-both.html"
make_page landscape-both
measure landscape-both
check_page landscape-both 12
before="$out/before.html"

# The shapes of the clock and of the AI card.
# shape_case <name> <clock shape> <AI shape> <rows and bars> <order> <sample>
shape_case() {
  sed "s/\"ready\":true/\"ready\":true,\"clockShape\":\"$2\",\"aiShape\":\"$3\",\"order\":[\"${5//,/\",\"}\"]/" "$6" > "$out/before-$1.html"
  if ! grep -q "\"clockShape\":\"$2\",\"aiShape\":\"$3\",\"order\":\[\"" "$out/before-$1.html"; then
    echo "::error title=Page layout::The sample $1 was not made."
    exit 1
  fi
  before="$out/before-$1.html"
  make_page "$1"
  measure "$1"
  check_page "$1" "$4" "$3"
  before="$out/before.html"
}
shape_case wide-clock wide wide 9 ai,cpu,ram,clock,gpu,net,processes,disks "$out/before.html"
shape_case both-between wide wide 9 cpu,ram,clock,gpu,net,ai,processes,disks "$out/before.html"
shape_case ai-between tall wide 9 clock,cpu,ram,gpu,ai,net,processes,disks "$out/before.html"
shape_case ai-tall tall tall 9 clock,cpu,ram,gpu,net,processes,disks,ai "$out/before.html"
shape_case ai-tall-wide-clock wide tall 9 ai,cpu,ram,gpu,clock,net,processes,disks "$out/before.html"
shape_case ai-tall-two-tools wide tall 12 ai,cpu,ram,gpu,clock,net,processes,disks "$out/before-both.html"
shape_case ai-tall-below-clock wide tall 12 clock,ai,cpu,ram,gpu,net,processes,disks "$out/before-both.html"

# The weather in the clock card, tall and wide.
sed 's/"ready":true/"ready":true,"weather":{"place":"Santo Antonio do Exemplo","temp":-12,"high":31,"low":-19,"code":61,"day":false,"age":5}/' "$out/before.html" > "$out/before-weather.html"
if ! grep -q '"weather":{"place"' "$out/before-weather.html"; then
  echo "::error title=Page layout::The sample with the weather was not made."
  exit 1
fi
# The same in its own card: no card is off. With Top processes that is every card.
sed -e 's/,"hidden":\[[^]]*\]//' "$out/before-weather.html" > "$out/before-sky.html"
sed -i -e 's/,"hidden":\[[^]]*\]//' -e 's/"weather":{"place"/"hidden":["weather"],"weather":{"place"/' "$out/before-weather.html"
before="$out/before-sky.html"
make_page landscape-sky
measure landscape-sky
check_page landscape-sky
before="$out/before-weather.html"
make_page landscape-weather
measure landscape-weather
check_page landscape-weather
shape_case weather-strip wide wide 9 ai,cpu,ram,clock,gpu,net,processes,disks "$out/before-weather.html"
before="$out/before.html"

# Lower screens: 360 is the height of many phones, 320 is this phone with the bars of the browser
# on the screen. The other cards have no room for everything here, but the clock, the date, the
# status and the AI card must still show, and the clock must not shrink to make room for less
# important lines.
for height in 360 320; do
  name="landscape-$height"
  make_page "$name"
  measure "$name"
  cut="$(value "$name" cut)"
  if [ "$(value "$name" viewport)" != "${width}x$height" ] || [ "$(value "$name" ai-rows)" != 9 ] || [ -z "$cut" ] || [ "$(value "$name" clock-lines)" != 1 ]; then
    echo "::error title=Page layout::The page did not render, or the clock is not on one line ($name)."
    tail -n 20 "$out/$name.log"
    failed=1
  fi
  check_place "$name" wide
  case ",$cut," in
    *,clock,* | *,date,* | *,status,* | *,ai*)
      echo "::error title=Page layout::Cut off in $name: $cut"
      failed=1
      ;;
  esac
  check_clock "$name"
done

# --- Portrait --------------------------------------------------------------------------------
# The same screen, upright.
width=393
height=785
landscape=false
make_page control-portrait "$out/old-rules.html"
measure control-portrait
check_control control-portrait
make_page portrait
measure portrait
check_page portrait
before="$out/before-sky.html"
make_page portrait-sky
measure portrait-sky
check_page portrait-sky
before="$out/before-weather.html"
make_page portrait-weather
measure portrait-weather
check_page portrait-weather
before="$out/before.html"
# A taller phone: the rules for portrait must still apply to it.
width=412
height=915
make_page portrait-tall
measure portrait-tall
check_page portrait-tall
# The page of an older server (the script version in windows/ and macos/ serves this same file): it
# sends neither the list of hidden cards nor programs, so there must be no empty card for them.
sed -e 's/,"hidden":\[[^]]*\]//' -e 's/,"processes":\[[^]]*\]//' "$out/before.html" > "$out/before-old.html"
if grep -q -E '"(hidden|processes)":' "$out/before-old.html"; then
  echo "::error title=Page layout::The sample of an older server still names cards."
  exit 1
fi
before="$out/before-old.html"
make_page old-server
measure old-server
check_page old-server
if [ "$(value old-server programs)" != hidden ]; then
  echo "::error title=Page layout::The page shows an empty Top processes card for an older server."
  failed=1
fi
before="$out/before.html"
# A narrow phone. It has no room for all the cards, but every text of the AI card must fit its line.
width=320
height=640
make_page portrait-narrow
measure portrait-narrow
cut="$(value portrait-narrow cut)"
if [ "$(value portrait-narrow viewport)" != "${width}x$height" ] || [ "$(value portrait-narrow ai-rows)" != 9 ] || [ -z "$cut" ]; then
  echo "::error title=Page layout::The page did not render (portrait-narrow)."
  tail -n 20 "$out/portrait-narrow.log"
  failed=1
fi
case ",$cut," in
  *,ai*)
    echo "::error title=Page layout::Cut off in portrait-narrow: $cut"
    failed=1
    ;;
esac

[ "$failed" -eq 0 ] && echo "Nothing is cut off in landscape (the AI card takes $share % of the height) or in portrait."
exit "$failed"

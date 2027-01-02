#!/usr/bin/env bash
# page.yml, job `csp`: the dashboard page with the user's own boxes (`boxes` in /api/stats).
#
#   bash tests/ci/card-boxes.sh <output dir>
#
# Random arrangements without gaps, with every theme, on phones in landscape and portrait and on a
# tablet: each card is in its box and none is over another, the time and the values are whole, a
# smaller line is whole or not there, and a session that waits for the user is never out of sight
# (it is listed or counted). Half of the arrangements have the weather beside the clock: it is whole or
# not there, and a small clock card loses the date before the temperature. When the AI card has nothing to show, or a card is off, the others close
# the gap. Without boxes, or when a card on the screen has none, the page arranges the cards exactly as
# it did before. A control first: a page whose texts do not adapt must be reported.
#
# Runs from a copy (a `file:` page) with two scripts added, as card-order.sh does.
set -euo pipefail

out="$1"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Card boxes::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"
failed=0

cat > "$out/before.html" <<'EOF'
<script>
window.fetch = function () { return Promise.reject(new Error('no server in this test')); };
</script>
EOF
cat > "$out/after.html" <<'EOF'
<script>
setTimeout(function () {
  var seed = 20270101;
  var random = function () { seed = seed * 16807 % 2147483647; return seed / 2147483647; };
  var element = function (name) { return document.getElementById(name === 'clock' ? 'top' : name); };
  var app = document.getElementById('app'), W = app.clientWidth, H = app.clientHeight, GAP = 10;
  var sessions = ['working', 'waiting', 'done', 'waiting', 'idle', 'waiting'].map(function (state, i) { return { tool: i % 2 ? 'claude' : 'codex', id: 's' + i + 'x9', state: state, age: 60 + i * 600 }; });
  var sample = {
    ready: true, time: '2026-09-30T22:28:01', host: 'EXAMPLE-DESKTOP', uptime: 93784, error: null,
    cpu: { total: 100, cores: [20, 50, 30, 60, 10, 90, 100, 5] }, ram: { used: 15.9e9, total: 17e9 }, net: { down: 987.6e6, up: 123.4e6 },
    gpu: { name: 'GPU', usage: 100, temp: 87, memUsed: 11.9e9, memTotal: 12.9e9 },
    disks: [{ name: 'C:', label: 'System', total: 5e11, free: 2e11, usage: 60 }, { name: 'D:', label: 'Archive', total: 2e12, free: 1e10, usage: 99 }],
    weather: { place: 'Santo Antonio do Exemplo', temp: -12, high: 31, low: -19, code: 95, day: true, age: 5 },
    processes: ['browser', 'a-long-program-name', 'editor', 'tool', 'x'].map(function (name, i) { return { name: name, cpu: 99 - i * 9, ram: 9.9e9 / (i + 1) }; })
  };
  var ai = { sessions: sessions, usage: [{ tool: 'claude', age: 5, model: 'Opus', fiveHour: { used: 100, length: 18000, resetsIn: 14400 }, week: { used: 41, length: 604800, resetsIn: 86400 } }] };
  // Cuts the screen in two again and again, one part for each card.
  var cut = function (names, x, y, w, h, out) {
    if (names.length === 1) { out[names[0]] = [x, y, w, h]; return true; }
    var n = 1 + Math.floor(random() * (names.length - 1)), part = .2 + random() * .6, flat = w / 90 > h / 40 * (.5 + random());
    if (flat) { var left = Math.round((w - GAP) * part); if (left < 90 || w - GAP - left < 90) return false; return cut(names.slice(0, n), x, y, left, h, out) && cut(names.slice(n), x + left + GAP, y, w - left - GAP, h, out); }
    var top = Math.round((h - GAP) * part);
    if (top < 40 || h - GAP - top < 40) return false;
    return cut(names.slice(0, n), x, y, w, top, out) && cut(names.slice(n), x, y + top + GAP, w, h - top - GAP, out);
  };
  var arrangement = function () {
    for (;;) {
      var names = CARDS.slice().sort(function () { return random() - .5; }), out = {};
      if (cut(names, 0, 0, W, H, out)) {
        // In ten-thousandths, with half a gap around each card, so that they touch. Borders are rounded, not sizes.
        Object.keys(out).forEach(function (name) {
          var q = out[name], x = function (v) { return Math.round(v * 10000 / (W + GAP)); }, y = function (v) { return Math.round(v * 10000 / (H + GAP)); };
          out[name] = [x(q[0]), y(q[1]), x(q[0] + q[2] + GAP) - x(q[0]), y(q[1] + q[3] + GAP) - y(q[1])];
        });
        return out;
      }
    }
  };
  var boxOf = function (name) { var b = element(name).getBoundingClientRect(), a = app.getBoundingClientRect(); return [b.left - a.left, b.top - a.top, b.width, b.height]; };
  var all = function () { return CARDS.filter(function (name) { return !element(name).hidden; }); };
  var inside = function (el, card) {
    var range = document.createRange(); range.selectNodeContents(el);
    var t = range.getBoundingClientRect(), b = el.getBoundingClientRect(), q = card.getBoundingClientRect();
    return b.width > 0 && b.height > 0 && t.left >= q.left - 1 && t.right <= q.right + 1 && b.top >= q.top - 1.5 && b.bottom <= q.bottom + 1.5;
  };
  var problems = [], cases = 0, portrait = innerHeight > innerWidth, side = portrait ? 'portrait' : 'landscape';
  var check = function (what, full) {
    cases += 1;
    var bad = function (text) { problems.push(what + ' / ' + text); };
    var names = all(), rects = {}, area = 0;
    if (!app.classList.contains('boxes')) bad('the boxes are not used');
    names.forEach(function (name) { var q = rects[name] = boxOf(name); area += (q[2] + GAP) * (q[3] + GAP); if (q[0] < -1 || q[1] < -1 || q[0] + q[2] > W + 1 || q[1] + q[3] > H + 1) bad(name + ' is off the screen'); });
    names.forEach(function (a, i) { names.slice(i + 1).forEach(function (b) { var p = rects[a], q = rects[b]; if (p[0] < q[0] + q[2] - 1 && q[0] < p[0] + p[2] - 1 && p[1] < q[1] + q[3] - 1 && q[1] < p[1] + p[3] - 1) bad(a + ' is over ' + b); }); });
    // The gap between neighbours is the same on every screen.
    if (full) names.forEach(function (a) { names.forEach(function (b) { var p = rects[a], q = rects[b], space = q[0] - p[0] - p[2]; if (a !== b && space > -1 && space < GAP * 3 && Math.abs(space - GAP) > 1.5 && p[1] < q[1] + q[3] - 1 && q[1] < p[1] + p[3] - 1) bad('the gap between ' + a + ' and ' + b + ' is ' + space.toFixed(1)); }); });
    if (full && area < (W + GAP) * (H + GAP) * .985) bad('a gap is left open, ' + Math.round(100 * area / (W + GAP) / (H + GAP)) + ' % is used');
    var must = { clock: ['clock'], cpu: ['cpuValue'], ram: ['ramValue'], gpu: ['gpuValue'], weather: ['skyTemp'], net: ['downValue', 'upValue'] };
    names.forEach(function (name) {
      var card = element(name);
      (must[name] || []).forEach(function (id) { if (!inside(document.getElementById(id), card)) bad(id + ' is cut off'); });
      ['.info', '#date', '#host', '#status', '#hint', '#weatherIcon', '#weatherTemp', '#weatherRange', '#skyPlace', '#skyName', '#skyRange', '.title'].forEach(function (selector) {
        card.querySelectorAll(selector).forEach(function (el) {
          var b = el.getBoundingClientRect(), q = card.getBoundingClientRect();
          if (b.height && (b.bottom > q.bottom + 1.5 || b.top < q.top - 1.5 || b.right > q.right + 1.5)) bad(name + ' ' + selector + ' is half cut');
        });
      });
      if (name === 'clock' && !document.getElementById('clockWeather').hidden && document.getElementById('date').getClientRects().length && !document.getElementById('weatherTemp').getClientRects().length) bad('the date is there without the weather');
      if (name === 'clock' && document.getElementById('weatherIcon').getClientRects().length && document.getElementById('weatherIcon').getBoundingClientRect().left < document.getElementById('clockWeather').getBoundingClientRect().left - 1) bad('the weather icon is over its line');
      if (name === 'clock' && card.classList.contains('sky') !== (!document.getElementById('clockWeather').hidden && !sample.weather.plain)) bad('the photo is not as the user chose');
      if (name === 'weather' && !document.getElementById('clockWeather').hidden) bad('the weather is there twice');
      if (name === 'processes' || name === 'disks') {
        var value = name === 'disks' ? '.disk-row .label span' : '.process-row b', seen = Array.from(card.querySelectorAll(value)).filter(function (el) { return inside(el, card); });
        if (!seen.length) bad(name + ' shows no row');
      }
      if (name === 'ai') {
        var waiting = Array.from(card.querySelectorAll('.ai-row.waiting')), shown = waiting.filter(function (row) { return inside(row.querySelector('.pill'), card); });
        var count = document.getElementById('aiCount'), counted = count.getClientRects().length && inside(count, card) && /^3 waiting/.test(count.textContent);
        if (waiting.length && shown.length < waiting.length && !counted) bad('a waiting session is out of sight');
      }
    });
  };
  var draw = function () { render(sample); render(sample); fitClock(); };
  var automatic = function () { return all().map(function (name) { return name + boxOf(name).map(Math.round).join() + getComputedStyle(element(name)).padding; }).join(' ') + document.getElementById('cpuValue').getBoundingClientRect().height; };
  [undefined, 'aurora', 'orbita', 'serra', 'terminal', 'blocos', 'blueprint', 'transit', 'hifi', 'riso'].forEach(function (theme) {
    sample.theme = theme; sample.hidden = []; sample.ai = ai; delete sample.boxes;
    draw();
    var before = automatic();
    for (var i = 0; i < 8; i += 1) {
      // In its own card, and beside the clock while that card is off.
      sample.weather.side = i % 4 === 1 ? 'right' : undefined;
      sample.weather.plain = i % 8 > 4 ? true : undefined;
      var off = i % 2 ? ['weather'] : [];
      var boxes = arrangement(), what = (theme || 'classic') + ' ' + i;
      sample.ai = ai; sample.hidden = off; sample.boxes = {}; sample.boxes[side] = boxes;
      draw(); check(what, !off.length);
      if (!off.length) all().forEach(function (name) { var q = boxOf(name), want = boxes[name], px = [want[0] * (W + GAP), want[1] * (H + GAP), want[2] * (W + GAP), want[3] * (H + GAP)].map(function (v) { return v / 10000; }); if (Math.abs(q[0] - px[0]) > 2 || Math.abs(q[1] - px[1]) > 2 || Math.abs(q[2] + GAP - px[2]) > 2 || Math.abs(q[3] + GAP - px[3]) > 2) problems.push(what + ' / ' + name + ' is not in its box'); });
      delete sample.ai; draw(); check(what + ' without AI', true);
      sample.ai = ai; sample.hidden = ['gpu', 'clock'].concat(off); draw(); check(what + ' without two cards', true);
    }
    // One card has no box: the page arranges the cards, and as if there had never been any.
    sample.hidden = []; delete boxes.net; sample.boxes = {}; sample.boxes[side] = boxes;
    draw();
    if (app.classList.contains('boxes') || automatic() !== before) problems.push((theme || 'classic') + ' / a card without a box does not bring back the automatic layout');
    delete sample.boxes; draw();
    if (automatic() !== before) problems.push((theme || 'classic') + ' / the automatic layout is not as it was');
  });
  // What is not an arrangement is none.
  [7, 'x', [], {}, { landscape: 7, portrait: 7 }, { landscape: { cpu: 'x' }, portrait: { cpu: [0, 0, 1e9, 5] } }].forEach(function (value) { sample.boxes = value; draw(); if (app.classList.contains('boxes')) problems.push('used: ' + JSON.stringify(value)); });
  window.parent.postMessage(['viewport=' + innerWidth + 'x' + innerHeight, 'cases=' + cases, 'problems=' + problems.length].concat(problems.slice(0, 20)).join('\n'), '*');
}, 500);
</script>
EOF
printf '<style>#app.boxes#app #metrics .card .value { font-size: 60px !important; }</style>\n' > "$out/no-fit.html"

# check_page <name> <width> <height> <control|check>
check_page() {
  local name="$1" width="$2" height="$3" head=/dev/null problems
  [ "$4" = control ] && head="$out/no-fit.html"
  awk -v before="$out/before.html" -v after="$out/after.html" -v head="$head" '
    $0 == "</head>" { while ((getline line < head) > 0) print line }
    $0 == "<script>" { while ((getline line < before) > 0) print line }
    { print }
    $0 == "</script>" { while ((getline line < after) > 0) print line }
  ' "$root/index.html" > "$out/$name-page.html"
  cat > "$out/$name.html" <<EOF
<!DOCTYPE html>
<meta charset="utf-8">
<body style="margin:0">
<iframe src="$name-page.html" style="display:block;border:0;width:${width}px;height:${height}px"></iframe>
<script>
window.addEventListener('message', function (event) {
  var result = document.createElement('pre');
  result.id = 'result';
  result.textContent = '\n' + event.data + '\n';
  document.body.appendChild(result);
});
</script>
EOF
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --allow-file-access-from-files --enable-logging=stderr --v=0 --virtual-time-budget=30000 \
    --user-data-dir="$out/profile-$name" --window-size=1400,1000 \
    --dump-dom "file://$out/$name.html" > "$out/$name.dom" 2> "$out/$name.log" || true
  sed -n '/<pre id="result"/,/<\/pre>/p' "$out/$name.dom" | sed -e 's/<[^>]*>//g' -e '/^$/d' > "$out/$name.txt"
  echo "--- $name"
  cat "$out/$name.txt"
  problems="$(sed -n 's/^problems=//p' "$out/$name.txt")"
  if ! grep -q -x "viewport=${width}x$height" "$out/$name.txt" || ! grep -q -x 'cases=240' "$out/$name.txt" || [ -z "$problems" ]; then
    echo "::error title=Card boxes::The page did not run all its cases ($name)."
    tail -n 20 "$out/$name.log"
    failed=1
  elif [ "$4" = control ] && [ "$problems" = 0 ]; then
    echo "::error title=Card boxes::Control failed: values that do not fit are not reported."
    failed=1
  elif [ "$4" = check ] && [ "$problems" != 0 ]; then
    echo "::error title=Card boxes::$problems problems with the user's own boxes ($name)."
    failed=1
  fi
}
check_page control 891 411 control
check_page landscape 891 411 check
check_page low 780 360 check
check_page portrait 411 891 check
check_page tablet 1280 800 check

[ "$failed" -eq 0 ] && echo "The cards are in the user's boxes, and nothing is cut off."
exit "$failed"

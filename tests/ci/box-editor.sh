#!/usr/bin/env bash
# page.yml, job `csp`: the cards as boxes in the Pulso window (crates/pulso-app/ui).
#
#   bash tests/ci/box-editor.sh <output dir>
#
# 1. arrange.js, which says where the cards go: thousands of random moves and changes of size. No card may
#    be over another, off the screen or too small, and the screen stays full.
# 2. The automatic arrangement of arrange.js against the one of the dashboard page (index.html), for random
#    orders, shapes and cards: the first change in the window must not make the cards jump.
# 3. The window: a card is moved and made larger with the pointer and with the keys, Escape cancels, a card
#    is turned off and on, a refused arrangement is put back, and "Automatic layout" works.
#
# Runs from copies (`file:` pages) with scripts added, as card-order.sh does. The pointer events are made by
# the script; that a real mouse works needs a person.
set -euo pipefail

out="$1"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ui="$root/crates/pulso-app/ui"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Box editor::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"
failed=0

# run_page <name>: loads <name>.html; the lines it writes go to <name>.txt.
run_page() {
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --allow-file-access-from-files --enable-logging=stderr --v=0 --virtual-time-budget=40000 \
    --user-data-dir="$out/profile-$1" --window-size=1000,1600 \
    --dump-dom "file://$out/$1.html" > "$out/$1.dom" 2> "$out/$1.log" || true
  sed -n '/<pre id="result"/,/<\/pre>/p' "$out/$1.dom" | sed -e 's/<[^>]*>//g' -e '/^$/d' > "$out/$1.txt"
  echo "--- $1"
  cat "$out/$1.txt"
}
# no_problems <name> <cases>
no_problems() {
  if ! grep -q -x "cases=$2" "$out/$1.txt" || ! grep -q -x 'problems=0' "$out/$1.txt"; then
    echo "::error title=Box editor::$1: not all cases ran, or some have problems."
    tail -n 20 "$out/$1.log"
    failed=1
  fi
}
cp "$ui/app.js" "$ui/arrange.js" "$ui/app.css" "$out/"

# --- arrange.js ------------------------------------------------------------------------------
cat > "$out/logic.html" <<'EOF'
<!DOCTYPE html>
<meta charset="utf-8">
<body>
<script src="arrange.js"></script>
<script>
(function () {
var seed = 20270101, problems = [], cases = 0, empty = 0, W = 871, H = 391, A = PulsoArrange;
var random = function () { seed = seed * 16807 % 2147483647; return seed / 2147483647; };
var cards = ['clock', 'ai', 'cpu', 'ram', 'gpu', 'net', 'processes', 'disks', 'weather'];
var check = function (what, set, count) {
  cases += 1;
  var names = Object.keys(set), rest = A.empty(set, W, H);
  empty += rest;
  if (names.length !== count) { problems.push(what + ': a card is missing'); }
  if (!A.clean(set, W, H)) { problems.push(what + ': over another card or off the screen'); }
  if (names.some(function (name) { return set[name][2] < A.MIN[0] - 1 || set[name][3] < A.MIN[1] - 1; })) { problems.push(what + ': too small'); }
  if (rest > 0.08) { problems.push(what + ': ' + Math.round(100 * rest) + ' % is empty'); }
};
var joined = function (answer, name) { var set = {}; Object.keys(answer.set).forEach(function (other) { set[other] = answer.set[other]; }); set[name] = answer.box; return set; };
for (var run = 0; run < 400; run += 1) {
  var set = A.automatic(cards, { clock: random() < .5 ? 'tall' : 'wide', ai: random() < .5 ? 'tall' : 'wide' }, false, W, H);
  check('automatic', set, 9);
  for (var i = 0; i < 6; i += 1) {
    var names = Object.keys(set), name = names[Math.floor(random() * names.length)], q = set[name], kind = random(), answer;
    if (kind < .45) { answer = A.move(set, name, [random() * (W - q[2]), random() * (H - q[3]), q[2], q[3]], W, H); }
    else if (kind < .9) {
      var left = Math.min(W - 90, Math.max(0, q[0] + (random() - .5) * 200)), top = Math.min(H - 40, Math.max(0, q[1] + (random() - .5) * 140));
      var right = Math.min(W, Math.max(left + 90, q[0] + q[2] + (random() - .5) * 200)), bottom = Math.min(H, Math.max(top + 40, q[1] + q[3] + (random() - .5) * 140));
      answer = A.finish(A.resize(set, name, [left, top, right - left, bottom - top], W, H), name, W, H);
    } else {
      var others = {};
      names.forEach(function (other) { if (other !== name) { others[other] = set[other]; } });
      others = A.tidy(others, W, H);
      check('turned off', others, names.length - 1);
      answer = A.enter(others, name, q, W, H);
    }
    if (!answer) { problems.push('no answer'); continue; }
    set = joined(answer, name);
    check(kind < .45 ? 'moved' : kind < .9 ? 'another size' : 'turned on', set, names.length);
  }
}
// Cards that do not change size while others can move: the row shifts, as on a home screen.
var row = { ai: [0, 56, 252, 335], clock: [0, 0, 871, 46], cpu: [262, 56, 196, 162], ram: [468, 56, 196, 162], gpu: [674, 56, 197, 162], net: [262, 228, 196, 163], disks: [468, 228, 196, 163], processes: [674, 228, 197, 163] };
var shifted = joined(A.move(row, 'cpu', [660, 60, 196, 162], W, H), 'cpu');
if (!(shifted.ram[0] < shifted.gpu[0] && shifted.gpu[0] < shifted.cpu[0]) || Math.abs(shifted.ram[2] - 196) > 3) { problems.push('the row does not shift: ' + JSON.stringify(shifted)); }
var home = joined(A.move(row, 'cpu', [290, 60, 196, 162], W, H), 'cpu');
if (Object.keys(row).some(function (name) { return Math.abs(home[name][0] - row[name][0]) > 1; })) { problems.push('a small move stirs the others'); }
var out = document.createElement('pre');
out.id = 'result';
out.textContent = '\n' + ['cases=' + (cases > 2800 ? 'all' : cases), 'empty on average: ' + (100 * empty / cases).toFixed(2) + ' %', 'problems=' + problems.length].concat(problems.slice(0, 20)).join('\n') + '\n';
document.body.appendChild(out);
}());
</script>
EOF
run_page logic
no_problems logic all

# --- The automatic arrangement, here and on the page ------------------------------------------
cat > "$out/before.html" <<'EOF'
<script src="arrange.js"></script>
<script>
window.fetch = function () { return Promise.reject(new Error('no server in this test')); };
</script>
EOF
cat > "$out/after.html" <<'EOF'
<script>
setTimeout(function () {
  var seed = 7, problems = [], cases = 0, sum = 0, app = document.getElementById('app'), W = app.clientWidth, H = app.clientHeight;
  var random = function () { seed = seed * 16807 % 2147483647; return seed / 2147483647; };
  var sample = {
    ready: true, time: '2026-09-30T22:28:01', host: 'EXAMPLE-PC', uptime: 93784, error: null, theme: 'aurora',
    cpu: { total: 37, cores: [20, 50] }, ram: { used: 9e9, total: 17e9 }, net: { down: 1.2e6, up: 3e5 }, gpu: null,
    disks: [{ name: 'C:', label: null, total: 5e11, free: 2e11, usage: 60 }], processes: [{ name: 'example', cpu: 1, ram: 1e8 }],
    weather: { place: 'Santo Antonio do Exemplo', temp: -12, high: 31, low: -19, code: 95, day: true, age: 5 },
    ai: { sessions: [{ tool: 'claude', id: 'a1', state: 'working', age: 60 }], usage: [{ tool: 'claude', age: 5, model: 'Opus', fiveHour: { used: 10, length: 18000, resetsIn: 14400 }, week: { used: 41, length: 604800, resetsIn: 86400 } }] }
  };
  document.getElementById('hint').style.display = 'none';   // as in full screen
  for (var i = 0; i < 150; i += 1) {
    var order = i % 5 ? CARDS.slice().sort(function () { return random() - .5; }) : CARDS.slice();
    var off = CARDS.filter(function () { return random() < .2; }), on = order.filter(function (name) { return off.indexOf(name) < 0; });
    if (!on.length) { off = []; on = order; }
    var clock = random() < .5 ? 'tall' : 'wide', ai = random() < .5 ? 'tall' : 'wide';
    sample.order = order; sample.hidden = off; sample.clockShape = clock; sample.aiShape = ai;
    render(sample); render(sample); fitClock();
    var guess = PulsoArrange.automatic(on, { clock: clock, ai: ai }, order.join() === CARDS.join(), W, H), frame = app.getBoundingClientRect(), worst = 0, where = '';
    on.forEach(function (name) {
      var b = document.getElementById(name === 'clock' ? 'top' : name).getBoundingClientRect(), q = guess[name], real = [b.left - frame.left, b.top - frame.top, b.width, b.height];
      real.forEach(function (value, k) { var away = Math.abs(value - q[k]); if (away > worst) { worst = away; where = name; } });
    });
    cases += 1; sum += worst;
    if (worst > 48) { problems.push(on.join() + ' ' + clock + '+' + ai + ': ' + where + ' is ' + Math.round(worst) + ' px away'); }
  }
  window.parent.postMessage(['cases=' + cases, 'on average ' + Math.round(sum / cases) + ' px apart', 'problems=' + problems.length].concat(problems.slice(0, 20)).join('\n'), '*');
}, 500);
</script>
EOF
for size in 891x411 411x891; do
  awk -v before="$out/before.html" -v after="$out/after.html" '
    $0 == "<script>" { while ((getline line < before) > 0) print line }
    { print }
    $0 == "</script>" { while ((getline line < after) > 0) print line }
  ' "$root/index.html" > "$out/compare-page.html"
  cat > "$out/compare-$size.html" <<EOF
<!DOCTYPE html>
<meta charset="utf-8">
<body style="margin:0">
<iframe src="compare-page.html" style="display:block;border:0;width:${size%x*}px;height:${size#*x}px"></iframe>
<script>
window.addEventListener('message', function (event) {
  var result = document.createElement('pre');
  result.id = 'result';
  result.textContent = '\n' + event.data + '\n';
  document.body.appendChild(result);
});
</script>
EOF
  run_page "compare-$size"
  no_problems "compare-$size" 150
done

# --- The window ------------------------------------------------------------------------------
cat > "$out/window-before.html" <<'EOF'
<script>
var calls = [], refuse = false;
var cards = ['clock', 'ai', 'cpu', 'ram', 'gpu', 'net', 'processes', 'disks', 'weather'];
var state = {
  status: { key: 'x', text: 'x', dot: 'ok', buttons: [] }, view: 'status', rows: [], helpPanel: false,
  phone: null, port: 8080, platform: 'windows', version: 'x', closeHint: false, selftest: false, weather: { search: 'idle', cities: [], failing: false },
  ai: { places: [], found: false, waiting: 'off', usage: 'off' },
  settings: { theme: 'classic', cards: {}, cardOrder: cards.slice(), clockShape: 'wide', aiShape: 'tall', cardBoxes: {}, weather: { on: false } }
};
cards.forEach(function (name) { state.settings.cards[name] = name !== 'weather'; });
window.__TAURI__ = { core: { invoke: function (command, args) {
  return new Promise(function (done, fail) {
    setTimeout(function () {
      if (command === 'get_texts') { done([['cards.cpu', 'CPU']]); return; }
      if (command === 'get_state') { done(JSON.parse(JSON.stringify(state))); return; }
      calls.push(args.action.replace('set_card_', '') + (args.action === 'set_card_boxes' ? '' : '=' + args.value));
      if (refuse) { fail('no'); return; }
      if (args.action === 'set_card_boxes') { state.settings.cardBoxes = JSON.parse(args.value); }
      else if (args.action.indexOf('set_card_') === 0) { state.settings.cards[args.action.slice(9)] = args.value === 'on'; }
      done({ text: null });
    }, 30);
  });
} } };
</script>
EOF
cat > "$out/window-after.html" <<'EOF'
<script>
(async function () {
  var lines = [], wait = function (ms) { return new Promise(function (done) { setTimeout(done, ms); }); };
  var screen = document.getElementById('screen');
  var box = function (name) { return screen.querySelector('.box[data-card="' + name + '"]'); };
  var rect = function (name) { return box(name).getBoundingClientRect(); };
  // What the saved boxes are like: no overlap, no gap, inside the screen.
  var saved = function (side) {
    var set = state.settings.cardBoxes[side];
    if (!set) { return side + ' automatic'; }
    var on = Object.keys(set).filter(function (name) { return state.settings.cards[name]; }), area = 0, over = false;
    on.forEach(function (a, i) {
      var p = set[a];
      area += p[2] * p[3];
      if (p[0] + p[2] > 10000 || p[1] + p[3] > 10000) { over = true; }
      on.slice(i + 1).forEach(function (b) { var q = set[b]; if (p[0] < q[0] + q[2] - 30 && q[0] < p[0] + p[2] - 30 && p[1] < q[1] + q[3] - 30 && q[1] < p[1] + p[3] - 30) { over = true; } });
    });
    return side + ' ' + on.length + ' boxes, ' + (over ? 'OVERLAP' : 'no overlap') + ', ' + (area > 9.7e7 ? 'full' : Math.round(area / 1e6) + ' % full');
  };
  var send = function (type, target, x, y) { target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', button: type === 'pointermove' ? -1 : 0, clientX: x, clientY: y })); };
  var drag = async function (name, edge, dx, dy, end) {
    var q = rect(name), x = edge.indexOf('w') >= 0 ? q.left + 1 : edge.indexOf('e') >= 0 && edge !== 'move' ? q.right - 1 : q.left + q.width / 2, y = edge.indexOf('n') >= 0 ? q.top + 1 : edge.indexOf('s') >= 0 ? q.bottom - 1 : q.top + q.height / 2;
    send('pointermove', screen, x, y);
    var part = screen.getAttribute('data-part');
    send('pointerdown', screen, x, y);
    for (var i = 1; i <= 10; i += 1) { send('pointermove', screen, x + dx * i / 10, y + dy * i / 10); }
    await wait(200);
    if (end === 'Escape') { document.body.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Escape' })); }
    send('pointerup', screen, x + dx, y + dy);
    return part;
  };
  var step = async function (name, action) { calls.length = 0; var said = await action(); await wait(1500); lines.push(name + ': ' + (said ? '[' + said + '] ' : '') + (calls.join(' ') || 'nothing sent') + ' | ' + saved('landscape')); };
  var place = function (name) { return state.settings.cardBoxes.landscape[name]; };
  await wait(1000);
  document.getElementById('cards').open = true;
  await wait(300);
  lines.push('boxes: ' + screen.querySelectorAll('.box').length + ', automatic button: ' + !document.getElementById('screen-auto').hidden);
  var width = rect('gpu').left - rect('cpu').left;
  await step('a click moves nothing', function () { return drag('cpu', 'move', 1, 1); });
  await step('moved', function () { return drag('cpu', 'move', width, 0); });
  lines.push('the order changed: ' + (place('cpu')[0] > place('gpu')[0] && place('gpu')[0] > place('ai')[0]) + ', list only switches: ' + document.getElementById('cards').classList.contains('own-boxes'));
  var before = place('cpu').slice();
  await step('larger by a corner', function () { return drag('cpu', 'sw', -60, 30); });
  lines.push('larger: ' + (place('cpu')[2] > before[2] + 500 && place('cpu')[3] > before[3] + 500));
  before = place('net').slice();
  await step('narrower by a border', function () { return drag('ai', 'e', -50, 0); });
  lines.push('the neighbour took the room: ' + (place('net')[0] < before[0] - 300));
  await step('cancelled', function () { return drag('disks', 'move', -100, -60, 'Escape'); });
  await step('turned off', function () { document.querySelector('[data-action="set_card_ram"]').click(); });
  lines.push('boxes: ' + screen.querySelectorAll('.box').length + ', its place is kept: ' + !!place('ram'));
  await step('turned on', function () { document.querySelector('[data-action="set_card_ram"]').click(); });
  await step('keys', function () { box('gpu').focus(); ['ArrowDown', 'ArrowDown'].forEach(function (name) { box('gpu').dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: name })); }); });
  lines.push('the focus stays: ' + (document.activeElement === box('gpu')) + ', said: ' + /\d+ %, \d+ %, \d+ %, \d+ %$/.test(document.getElementById('card-moved').textContent));
  before = JSON.stringify(state.settings.cardBoxes);
  refuse = true;
  var left = rect('cpu').left;
  await step('refused', function () { return drag('cpu', 'move', -150, 0); });
  refuse = false;
  lines.push('put back: ' + (Math.abs(rect('cpu').left - left) < 1 && JSON.stringify(state.settings.cardBoxes) === before));
  document.querySelector('[data-side="portrait"]').click();
  await wait(100);
  lines.push('upright: ' + (screen.offsetHeight > screen.offsetWidth) + ', automatic button: ' + !document.getElementById('screen-auto').hidden);
  document.querySelector('[data-side="landscape"]').click();
  await step('automatic', function () { document.getElementById('screen-auto').click(); });
  lines.push('automatic button: ' + !document.getElementById('screen-auto').hidden + ', list only switches: ' + document.getElementById('cards').classList.contains('own-boxes'));
  var result = document.createElement('pre');
  result.id = 'result';
  result.textContent = '\n' + lines.join('\n') + '\n';
  document.body.appendChild(result);
})();
</script>
EOF
awk -v before="$out/window-before.html" -v after="$out/window-after.html" '
  $0 == "<script src=\"app.js\"></script>" { while ((getline line < before) > 0) print line }
  { print }
  $0 == "<script src=\"app.js\"></script>" { while ((getline line < after) > 0) print line }
' "$ui/index.html" > "$out/window.html"
cat > "$out/window.expected" <<'EOF'
boxes: 8, automatic button: false
a click moves nothing: [move] nothing sent | landscape automatic
moved: [move] boxes | landscape 8 boxes, no overlap, full
the order changed: true, list only switches: true
larger by a corner: [sw] boxes | landscape 8 boxes, no overlap, full
larger: true
narrower by a border: [e] boxes | landscape 8 boxes, no overlap, full
the neighbour took the room: true
cancelled: [move] nothing sent | landscape 8 boxes, no overlap, full
turned off: ram=off boxes | landscape 7 boxes, no overlap, full
boxes: 7, its place is kept: true
turned on: boxes ram=on | landscape 8 boxes, no overlap, full
keys: boxes boxes | landscape 8 boxes, no overlap, full
the focus stays: true, said: true
refused: [move] boxes | landscape 8 boxes, no overlap, full
put back: true
upright: true, automatic button: false
automatic: boxes | landscape automatic
automatic button: false, list only switches: false
EOF
run_page window
if ! diff -u "$out/window.expected" "$out/window.txt" > "$out/window.diff"; then
  echo "::error title=Box editor::The boxes do not behave as expected in the window."
  cat "$out/window.diff"
  tail -n 20 "$out/window.log"
  failed=1
fi

[ "$failed" -eq 0 ] && echo "The cards are moved and resized in the window, and the others make room."
exit "$failed"

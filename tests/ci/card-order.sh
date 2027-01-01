#!/usr/bin/env bash
# page.yml, job `csp`: the order of the cards.
#
#   bash tests/ci/card-order.sh <output dir>
#
# 1. The window (crates/pulso-app/ui): a card is dragged by its handle and by its text, a drag is
#    cancelled, a card is moved with the keyboard, a refused order is put back, and "Original order"
#    works. A drag must not turn a card on or off. The two buttons for the shape of the clock work and
#    do not move or switch its row.
# 2. The dashboard page (index.html), on a phone in portrait and in landscape, with every theme and
#    several orders: the cards are where the order says, inside the screen and not over each other.
#    In landscape a tall clock is at the left or right, and a wide one is a strip in its place, also
#    as the first or last card, with its texts and the values of the cards not cut off.
#    A control first: the page without the rule that places the cards must be reported.
#
# Both run from a copy (a `file:` page) with two scripts added, one that answers the page's requests
# and one that acts and writes its lines into the DOM, which Chrome then dumps. The pointer events
# are made by the script; that a real mouse and a real finger work needs a person.
set -euo pipefail

out="$1"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Card order::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"

# run_page <name>: loads <name>.html; the lines it writes go to <name>.txt.
run_page() {
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --allow-file-access-from-files --enable-logging=stderr --v=0 --virtual-time-budget=20000 \
    --user-data-dir="$out/profile-$1" --window-size=1000,900 \
    --dump-dom "file://$out/$1.html" > "$out/$1.dom" 2> "$out/$1.log" || true
  sed -n '/<pre id="result"/,/<\/pre>/p' "$out/$1.dom" | sed -e 's/<[^>]*>//g' -e '/^$/d' > "$out/$1.txt"
  echo "--- $1"
  cat "$out/$1.txt"
}
failed=0

# --- The window ------------------------------------------------------------------------------
cp "$root/crates/pulso-app/ui/app.js" "$root/crates/pulso-app/ui/app.css" "$out/"
cat > "$out/window-before.html" <<'EOF'
<script>
var calls = [], refuse = false;
var cards = ['clock', 'ai', 'cpu', 'ram', 'gpu', 'net', 'processes', 'disks'];
var state = {
  status: { key: 'x', text: 'x', dot: 'ok', buttons: [] }, view: 'status', rows: [], helpPanel: false,
  phone: null, port: 8080, platform: 'windows', version: 'x', closeHint: false, selftest: false,
  ai: { places: [], found: false, waiting: 'off', usage: 'off' },
  settings: { theme: 'classic', cards: {}, cardOrder: cards.slice(), clockShape: 'tall' }
};
cards.forEach(function (name) { state.settings.cards[name] = true; });
window.__TAURI__ = { core: { invoke: function (command, args) {
  return new Promise(function (done, fail) {
    setTimeout(function () {
      if (command === 'get_texts') { done([['cards.clock', 'Clock'], ['cards.move', 'Move'], ['cards.shape', 'Shape']]); return; }
      if (command === 'get_state') { done(JSON.parse(JSON.stringify(state))); return; }
      calls.push(args.action + '=' + args.value);
      if (refuse) { fail('no'); return; }
      if (args.action === 'set_card_order') { state.settings.cardOrder = args.value.split(','); }
      if (args.action === 'set_clock_shape') { state.settings.clockShape = args.value; }
      done({ text: null });
    }, 30);
  });
} } };
</script>
EOF
cat > "$out/window-after.html" <<'EOF'
<script>
(async function () {
  var lines = [];
  var wait = function (ms) { return new Promise(function (done) { setTimeout(done, ms); }); };
  var row = function (name) { return document.querySelector('.card-row[data-card="' + name + '"]'); };
  var step = async function (name, action) {
    calls.length = 0;
    await action();
    await wait(1500);
    var order = Array.from(document.querySelectorAll('.card-row')).map(function (el) { return el.dataset.card; });
    lines.push(name + ': ' + order.join(' ') + ' | ' + (calls.join(' ') || 'nothing sent'));
  };
  var send = function (type, target, y, kind) {
    target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, pointerType: kind || 'mouse', button: type === 'pointermove' ? -1 : 0, clientX: 40, clientY: y }));
  };
  var middle = function (el) { var box = el.getBoundingClientRect(); return box.top + box.height / 2; };
  // Presses on `from`, moves to the middle of the row `to` in ten steps and ends with `end`.
  var drag = function (from, to, end, kind) {
    var start = middle(from), stop = middle(row(to));
    send('pointerdown', from, start, kind);
    for (var i = 1; i <= 10; i += 1) { send('pointermove', from, start + (stop - start) * i / 10, kind); }
    if (end === 'Escape') { key(document.body, 'Escape'); }
    send(end === 'pointercancel' ? end : 'pointerup', from, stop, kind);
    if (end !== 'pointercancel') { from.click(); }   // the browser sends a click after the button is up
  };
  var key = function (target, name) { target.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: name })); };
  await wait(1000);
  document.getElementById('cards').open = true;
  var text = function (name) { return row(name).querySelector('span'); };
  var grip = function (name) { return row(name).querySelector('.grip'); };
  await step('handle', function () { drag(grip('net'), 'cpu'); });
  await step('text', function () { drag(text('clock'), 'disks'); });
  await step('finger on the text', function () { drag(text('ai'), 'gpu', 'pointercancel', 'touch'); });
  await step('finger on the handle', function () { drag(grip('ai'), 'cpu', 'pointerup', 'touch'); });
  await step('escape', function () { drag(grip('gpu'), 'net', 'Escape'); });
  await step('cancelled', function () { drag(grip('gpu'), 'net', 'pointercancel'); });
  await step('click', function () { text('cpu').click(); });
  await step('keys', function () { grip('clock').focus(); key(grip('clock'), 'ArrowUp'); key(grip('clock'), 'ArrowUp'); key(grip('clock'), 'ArrowDown'); });
  lines.push('focus: ' + document.activeElement.getAttribute('aria-label') + ', said: ' + document.getElementById('card-moved').textContent);
  refuse = true;
  await step('refused', function () { key(grip('clock'), 'Home'); });
  refuse = false;
  lines.push('original order offered: ' + !document.getElementById('card-reset').hidden);
  await step('original', function () { document.querySelector('#card-reset button').click(); });
  lines.push('original order offered: ' + !document.getElementById('card-reset').hidden);
  var shape = function () {
    return Array.from(document.querySelectorAll('#clock-shape button')).map(function (el) { return el.dataset.value + '=' + el.getAttribute('aria-pressed'); }).join(' ');
  };
  lines.push('shape: ' + shape() + ', name: ' + document.getElementById('clock-shape').getAttribute('aria-label'));
  await step('wide', function () { document.querySelector('#clock-shape [data-value="wide"]').click(); });
  lines.push('shape: ' + shape() + ', clock card on: ' + row('clock').querySelector('input').checked);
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
' "$root/crates/pulso-app/ui/index.html" > "$out/window.html"
cat > "$out/window.expected" <<'EOF'
handle: clock ai net cpu ram gpu processes disks | set_card_order=clock,ai,net,cpu,ram,gpu,processes,disks
text: ai net cpu ram gpu processes disks clock | set_card_order=ai,net,cpu,ram,gpu,processes,disks,clock
finger on the text: ai net cpu ram gpu processes disks clock | nothing sent
finger on the handle: net cpu ai ram gpu processes disks clock | set_card_order=net,cpu,ai,ram,gpu,processes,disks,clock
escape: net cpu ai ram gpu processes disks clock | nothing sent
cancelled: net cpu ai ram gpu processes disks clock | nothing sent
click: net cpu ai ram gpu processes disks clock | set_card_cpu=off
keys: net cpu ai ram gpu processes clock disks | set_card_order=net,cpu,ai,ram,gpu,processes,clock,disks
focus: Move Clock, said: Clock: 7 / 8
refused: net cpu ai ram gpu processes clock disks | set_card_order=clock,net,cpu,ai,ram,gpu,processes,disks
original order offered: true
original: clock ai cpu ram gpu net processes disks | set_card_order=clock,ai,cpu,ram,gpu,net,processes,disks
original order offered: false
shape: tall=true wide=false, name: Shape
wide: clock ai cpu ram gpu net processes disks | set_clock_shape=wide
shape: tall=false wide=true, clock card on: true
EOF
run_page window
# The first move with the keys is sent at once and the last one after it, or only the last one.
sed -E 's/^(keys: .*\| ).*(set_card_order=[^ ]*)$/\1\2/' "$out/window.txt" > "$out/window.seen"
if ! diff -u "$out/window.expected" "$out/window.seen" > "$out/window.diff"; then
  echo "::error title=Card order::The cards do not move as expected in the window."
  cat "$out/window.diff"
  tail -n 20 "$out/window.log"
  failed=1
fi

# --- The dashboard page ----------------------------------------------------------------------
cat > "$out/page-before.html" <<'EOF'
<script>
window.fetch = function () { return Promise.reject(new Error('no server in this test')); };
</script>
EOF
cat > "$out/page-after.html" <<'EOF'
<script>
setTimeout(function () {
  var sample = {
    ready: true, time: '2026-09-30T22:28:01', host: 'EXAMPLE-PC', uptime: 93784, error: null,
    cpu: { total: 37, cores: [20, 50, 30, 60] }, ram: { used: 9e9, total: 17e9 }, net: { down: 1.2e6, up: 3e5 },
    gpu: { name: 'GPU', usage: 24, temp: 47, memUsed: 6e8, memTotal: 6e9 },
    disks: [{ name: 'C:', label: null, total: 5e11, free: 2e11, usage: 60 }],
    ai: { sessions: [{ tool: 'claude', id: 'a1', state: 'working', age: 60 }] },
    processes: [{ name: 'example', cpu: 1, ram: 1e8 }]
  };
  var small = function (name) { return name !== 'clock' && name !== 'ai'; };
  var near = function (a, b) { return Math.abs(a - b) < 3; };
  var portrait = innerHeight > innerWidth, problems = [], cases = 0;
  var orders = [
    undefined,
    'cpu,ram,clock,gpu,net,ai,processes,disks',
    'cpu,ram,gpu,net,processes,disks,clock,ai',
    'ai,clock,net,cpu,disks,ram,gpu,processes',
    'disks,ai,net,clock,cpu,processes,gpu,ram',
    'ai,cpu,processes,gpu,clock,net,ram,disks',
    'cpu,ram,gpu,net,ai,processes,disks,clock'
  ];
  var hidden = [['processes'], [], ['processes', 'gpu'], ['clock', 'processes'], ['cpu', 'ram', 'gpu', 'net', 'processes', 'disks']];
  [undefined, 'wide'].forEach(function (shape) {
  [undefined, 'aurora', 'orbita', 'serra', 'terminal', 'blocos'].forEach(function (theme) {
    orders.forEach(function (order) {
      hidden.forEach(function (off) {
        cases += 1;
        sample.clockShape = shape; sample.theme = theme; sample.hidden = off; sample.order = order && order.split(',');
        render(sample); render(sample); fitClock();
        var bad = function (what) { problems.push([shape || 'tall', theme || 'classic', order || 'original', 'without ' + off.join('+'), what].join(' / ')); };
        var want = (order ? order.split(',') : CARDS).filter(function (name) { return off.indexOf(name) < 0; });
        var boxes = want.map(function (name) {
          var box = document.getElementById(name === 'clock' ? 'top' : name).getBoundingClientRect();
          return { name: name, left: box.left, top: box.top, right: box.right, bottom: box.bottom };
        });
        boxes.forEach(function (a, i) {
          if (a.right - a.left < 50 || a.bottom - a.top < 20) bad(a.name + ' has no room');
          if (a.left < 0 || a.top < 0 || a.right > innerWidth + 1 || a.bottom > innerHeight + 1) bad(a.name + ' is off the screen');
          boxes.slice(i + 1).forEach(function (b) {
            if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) bad(a.name + ' is over ' + b.name);
          });
        });
        var read = boxes.slice().sort(function (a, b) { return near(a.top, b.top) ? a.left - b.left : a.top - b.top; }).map(function (box) { return box.name; });
        // Landscape: the clock and the AI card have their own places, checked below.
        if (portrait ? read.join() !== want.join() : read.filter(small).join() !== want.filter(small).join()) bad('shown as ' + read.join());
        var at = function (name) { return boxes.find(function (box) { return box.name === name; }); };
        var others = boxes.filter(function (box) { return small(box.name); });
        if (!portrait && at('ai') && boxes.length > 1) {
          var above = want[0] === 'ai';
          if (boxes.some(function (box) { return box.name !== 'ai' && (above ? box.top < at('ai').bottom : box.bottom > at('ai').top); })) bad('the AI card is not ' + (above ? 'above' : 'below'));
        }
        if (!portrait && at('clock') && others.length) {
          var list = order ? order.split(',') : CARDS, place = list.indexOf('clock'), clock = at('clock');
          if (!shape) {
            var right = others.filter(function (box) { return list.indexOf(box.name) < place; }).length * 2 > others.length;
            // On a large screen the clock of Aurora is a banner: above the cards, or below them.
            var banner = theme === 'aurora' && innerWidth >= 700 && innerHeight >= 550;
            var start = banner ? 'top' : 'left', end = banner ? 'bottom' : 'right';
            if (others.some(function (box) { return right ? box[end] > clock[start] : box[start] < clock[end]; })) bad('the clock is not at the ' + (right ? end : start));
          } else {
            if (clock.right - clock.left < innerWidth - 30 || clock.bottom - clock.top > innerHeight / 4) bad('the clock is not a strip');
            if (others.some(function (box) { return list.indexOf(box.name) < place ? box.bottom > clock.top : box.top < clock.bottom; })) bad('the clock is not in its place');
            ['clock', 'date', 'host', 'status', 'cpuValue', 'ramValue', 'gpuValue', 'downValue', 'upValue'].forEach(function (id) {
              var el = document.getElementById(id), card = el.closest('.card');
              if (card.hidden) return;
              // The width of the text, because a long one runs out of its box, and the height of its line.
              var range = document.createRange(); range.selectNodeContents(el);
              var a = range.getBoundingClientRect(), line = el.getBoundingClientRect(), b = card.getBoundingClientRect();
              if (a.width < 1 || a.left < b.left || a.right > b.right + 1 || line.bottom > b.bottom + 1 || line.top < b.top - 1) bad(id + ' is cut off');
            });
          }
        }
      });
    });
  });
  });
  // A damaged list: unknown, repeated and missing names.
  sample.hidden = []; sample.order = ['battery', 'net', 'net', 7, 'clock'];
  render(sample);
  if (cardOrder.join() !== 'net,clock,ai,cpu,ram,gpu,processes,disks') problems.push('a damaged list gives ' + cardOrder.join());
  sample.order = 'cpu';
  render(sample);
  if (cardOrder.join() !== CARDS.join()) problems.push('a list that is none gives ' + cardOrder.join());
  // A shape this page does not know is the tall one, and so is none (an older server).
  sample.clockShape = 'round';
  render(sample);
  if (clockShape !== 'tall') problems.push('an unknown shape gives ' + clockShape);
  window.parent.postMessage(['viewport=' + innerWidth + 'x' + innerHeight, 'cases=' + cases, 'problems=' + problems.length].concat(problems.slice(0, 20)).join('\n'), '*');
}, 500);
</script>
EOF
printf '<style>#metrics .card { order: 0 !important; }</style>\n' > "$out/no-order.html"

# check_page <name> <width> <height> <control|check>
check_page() {
  local name="$1" width="$2" height="$3" head=/dev/null problems
  [ "$4" = control ] && head="$out/no-order.html"
  awk -v before="$out/page-before.html" -v after="$out/page-after.html" -v head="$head" '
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
  run_page "$name"
  problems="$(sed -n 's/^problems=//p' "$out/$name.txt")"
  if ! grep -q -x "viewport=${width}x$height" "$out/$name.txt" || ! grep -q -x 'cases=420' "$out/$name.txt" || [ -z "$problems" ]; then
    echo "::error title=Card order::The page did not run all its cases ($name)."
    tail -n 20 "$out/$name.log"
    failed=1
  elif [ "$4" = control ] && [ "$problems" = 0 ]; then
    echo "::error title=Card order::Control failed: cards that ignore the order are not reported."
    failed=1
  elif [ "$4" = check ] && [ "$problems" != 0 ]; then
    echo "::error title=Card order::$problems problems with the order of the cards ($name)."
    failed=1
  fi
}
check_page control 393 785 control
check_page portrait 393 785 check
check_page landscape-control 785 393 control
check_page landscape 785 393 check
check_page low 740 360 check
check_page small 640 360 check
check_page tablet 1280 800 check

[ "$failed" -eq 0 ] && echo "The cards move in the window and the page follows their order."
exit "$failed"

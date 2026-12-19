#!/usr/bin/env bash
# page.yml, job `csp`: the button in the corner of the dashboard page that turns the page on a
# phone whose screen does not turn by itself.
#
#   bash tests/ci/page-turn.sh <output dir>
#
# A headless Chrome has no phone screen to turn, so the page runs from a copy of index.html (a
# `file:` page) with two scripts added: one stands in for full screen and for the screen
# direction and writes down what the page asks for, one taps the page and the button. Five
# cases: a phone, a computer without a touch screen, a browser that refuses to turn, a browser
# that cannot turn at all, and a browser that refuses full screen.
# Every case is compared with the full list of expected lines, so a page that does nothing fails.
#
# Not checked here: that a real phone turns. That needs a phone.
set -euo pipefail

out="$1"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
page="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/index.html"

chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || true)"
if [ -z "$chrome" ]; then
  echo "::error title=Page turn::No Chrome or Chromium found on the runner."
  exit 1
fi
echo "Chrome: $("$chrome" --version)"

cat > "$out/before.html" <<'EOF'
<script>
var mode = document.documentElement.getAttribute('data-mode');
var calls = [];
(function () {
  var full = null;
  var direction = { type: 'portrait-primary' };
  direction.lock = function (to) {
    if (!full) return Promise.reject(new DOMException('not in full screen', 'SecurityError'));
    calls.push('lock:' + to);
    if (mode === 'refused') return Promise.reject(new DOMException('no', 'NotSupportedError'));
    direction.type = to + '-primary';
    return Promise.resolve();
  };
  if (mode === 'old') delete direction.lock;
  var changed = function () { document.dispatchEvent(new Event('fullscreenchange')); };
  Object.defineProperty(navigator, 'maxTouchPoints', { value: mode === 'mouse' ? 0 : 5 });
  Object.defineProperty(screen, 'orientation', { value: direction });
  Object.defineProperty(document, 'fullscreenElement', { get: function () { return full; } });
  Element.prototype.requestFullscreen = function () {
    calls.push('full');
    if (mode === 'nofull') return Promise.reject(new TypeError('full screen refused'));
    full = this;
    changed();
    return Promise.resolve();
  };
  window.leaveFullScreen = function () { full = null; direction.type = 'portrait-primary'; changed(); };
  window.fetch = function () { return Promise.reject(new Error('no server in this test')); };
})();
</script>
EOF

cat > "$out/after.html" <<'EOF'
<script>
(async function () {
  var lines = [];
  var button = document.getElementById('turn');
  var wait = function (ms) { return new Promise(function (done) { setTimeout(done, ms); }); };
  // What a finger in that corner would hit: the button, or the page behind it.
  var corner = function () {
    var at = document.elementFromPoint(window.innerWidth - 42, window.innerHeight - 42);
    return button.contains(at) ? 'button' : 'page';
  };
  var step = async function (name, action) {
    calls.length = 0;
    action();
    await wait(1000);
    lines.push(name + ': ' + (calls.join(' ') || 'nothing') + ', corner=' + corner());
  };
  var tapPage = function () { document.getElementById('app').click(); };
  var tapButton = function () { button.click(); };
  await step('start', function () {});
  if (mode === 'mouse' || mode === 'old') {
    await step('tap the page', tapPage);
  } else {
    await wait(6000);
    await step('untouched for a while', function () {});
    await step('tap the button', tapButton);
    if (mode === 'phone') {
      await wait(6000);
      await step('after a while', function () {});
      await step('tap the page', tapPage);
      await step('tap the button again', tapButton);
      await step('and again', tapButton);
    }
    await step('leave full screen', leaveFullScreen);
    await step('tap the page after that', tapPage);
  }
  var result = document.createElement('pre');
  result.id = 'result';
  result.textContent = '\n' + lines.join('\n') + '\n';
  document.body.appendChild(result);
})();
</script>
EOF

# run_case <mode>: the page with the two scripts; the lines it wrote go to <mode>.txt.
run_case() {
  local mode="$1"
  awk -v before="$out/before.html" -v after="$out/after.html" -v mode="$mode" '
    /^<html / { sub(/<html /, "<html data-mode=\"" mode "\" ") }
    $0 == "<script>" { while ((getline line < before) > 0) print line }
    { print }
    $0 == "</script>" { while ((getline line < after) > 0) print line }
  ' "$page" > "$out/$mode-page.html"
  "$chrome" --headless=new --no-sandbox --disable-gpu --no-first-run --no-default-browser-check \
    --disable-extensions --enable-logging=stderr --v=0 --virtual-time-budget=30000 \
    --user-data-dir="$out/profile-$mode" --window-size=1000,700 \
    --dump-dom "file://$out/$mode-page.html" > "$out/$mode.html" 2> "$out/$mode.log" || true
  sed -n '/<pre id="result"/,/<\/pre>/p' "$out/$mode.html" | sed -e 's/<[^>]*>//g' -e '/^$/d' > "$out/$mode.txt"
}

cat > "$out/phone.expected" <<'EOF'
start: nothing, corner=button
untouched for a while: nothing, corner=page
tap the button: full lock:landscape, corner=button
after a while: nothing, corner=page
tap the page: nothing, corner=button
tap the button again: lock:portrait, corner=button
and again: lock:landscape, corner=button
leave full screen: nothing, corner=button
tap the page after that: full lock:landscape, corner=button
EOF
cat > "$out/mouse.expected" <<'EOF'
start: nothing, corner=page
tap the page: full, corner=page
EOF
cat > "$out/refused.expected" <<'EOF'
start: nothing, corner=button
untouched for a while: nothing, corner=page
tap the button: full lock:landscape, corner=page
leave full screen: nothing, corner=page
tap the page after that: full, corner=page
EOF

cp "$out/mouse.expected" "$out/old.expected"
cat > "$out/nofull.expected" <<'EOF'
start: nothing, corner=button
untouched for a while: nothing, corner=page
tap the button: full, corner=button
leave full screen: nothing, corner=button
tap the page after that: full, corner=button
EOF

failed=0
for mode in phone mouse refused old nofull; do
  run_case "$mode"
  echo "--- $mode"
  cat "$out/$mode.txt"
  if ! diff -u "$out/$mode.expected" "$out/$mode.txt" > "$out/$mode.diff"; then
    echo "::error title=Page turn::The button does not work as expected ($mode)."
    cat "$out/$mode.diff"
    tail -n 20 "$out/$mode.log"
    failed=1
  fi
done
[ "$failed" -eq 0 ] && echo "The button turns the page, hides again, and is absent where it cannot work."
exit "$failed"

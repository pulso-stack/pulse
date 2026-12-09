#!/usr/bin/env bash
# release-rust.yml, job `test-macos` (plan 6.4): tests the exact release dmg on the
# GitHub-hosted macOS runner (macos-15-intel: the x86_64 slice runs).
#
#   VERSION=0.1.0-beta.1 OUT_DIR=... bash tests/ci/release-test-macos.sh Pulso-<version>-macOS.dmg
#
#   - the dmg mounts read-only and holds Pulso.app, the Applications link and How-to-open.txt;
#   - the ad-hoc signature verifies (codesign --strict); both architectures are present;
#   - Info.plist: bundle id, LSUIElement, LSMinimumSystemVersion 12.0, short version X.Y.Z;
#   - headless smoke: `pulso --headless --port 18090`; the stats must not come from the fake
#     sampler (pulso-metrics uses it on macOS until M3: such a dmg must not be released), then
#     tests/smoke.ps1 (pwsh) against it, then SIGTERM; it must end within 15 s;
#   - window self-test (`--ui-selftest`, plain state), as app.yml does.
set -euo pipefail

dmg="${1:?dmg path}"
version="${VERSION:?VERSION is required}"
out="${OUT_DIR:?OUT_DIR is required}"
core="${version%%-*}"
mkdir -p "$out"
failures=0
fail() { echo "::error title=Release test (macOS)::$1"; failures=$((failures + 1)); }

mnt="$(mktemp -d)/Pulso"
hdiutil attach -nobrowse -readonly -mountpoint "$mnt" "$dmg" >/dev/null
pid=""
cleanup() {
  if [ -n "$pid" ]; then kill -9 "$pid" 2>/dev/null || true; fi
  hdiutil detach "$mnt" -force >/dev/null 2>&1 || true
}
trap cleanup EXIT

app="$mnt/Pulso.app"
bin="$app/Contents/MacOS/pulso"
plist="$app/Contents/Info.plist"
[ -d "$app" ] || fail "Pulso.app is not in the dmg"
[ -L "$mnt/Applications" ] || fail "the Applications link is not in the dmg"
[ -f "$mnt/How-to-open.txt" ] || fail "How-to-open.txt is not in the dmg"
codesign --verify --strict --verbose=2 "$app" || fail "codesign --verify --strict failed"
lipo -verify_arch x86_64 arm64 "$bin" || fail "the binary is not universal (x86_64 + arm64)"

check_plist() {
  local key="$1" want="$2" got
  got="$(plutil -extract "$key" raw -o - "$plist" 2>/dev/null || true)"
  [ "$got" = "$want" ] || fail "Info.plist $key is '$got', expected '$want'"
}
check_plist CFBundleIdentifier io.github.pulso-stack.pulso
check_plist LSUIElement true
check_plist LSMinimumSystemVersion 12.0
check_plist CFBundleShortVersionString "$core"
check_plist CFBundleExecutable pulso
for arch in x86_64 arm64; do
  minos="$(otool -arch "$arch" -l "$bin" | awk '/LC_BUILD_VERSION/ {found=1} found && $1 == "minos" {print $2; exit}' || true)"
  echo "minos($arch)=${minos:-unknown}"
done

# Headless smoke.
port=18090
"$bin" --headless --port "$port" > "$out/headless.log" 2>&1 &
pid=$!
ready=false
for _ in $(seq 1 120); do
  kill -0 "$pid" 2>/dev/null || break
  if curl -fsS --max-time 5 "http://localhost:$port/api/stats" 2>/dev/null | grep -Eq '"ready"[[:space:]]*:[[:space:]]*true'; then
    ready=true
    break
  fi
  sleep 0.5
done
if [ "$ready" = true ]; then
  stats="$(curl -fsS --max-time 5 "http://localhost:$port/api/stats" || true)"
  if printf '%s' "$stats" | grep -Eq '"label"[[:space:]]*:[[:space:]]*"Fake"'; then
    fail "the macOS build serves the fake sampler (M3 macOS metrics not merged): the dmg must not be released"
  fi
  pwsh -NoProfile -File tests/smoke.ps1 -Url "http://localhost:$port" | tee "$out/smoke-pwsh.txt" \
    || fail "tests/smoke.ps1 failed"
else
  fail "--headless did not serve a ready /api/stats within 60 s"
fi
if kill -0 "$pid" 2>/dev/null; then
  kill -TERM "$pid"
  for _ in $(seq 1 30); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.5
  done
  if kill -0 "$pid" 2>/dev/null; then
    fail "--headless did not end within 15 s of SIGTERM"
    kill -9 "$pid" 2>/dev/null || true
  fi
fi
wait "$pid" 2>/dev/null || true
pid=""

# Window self-test (plain state).
json="$out/selftest-plain.json"
"$bin" --ui-selftest "$json" > "$out/selftest.log" 2>&1 &
pid=$!
code=timeout
for _ in $(seq 1 240); do
  if ! kill -0 "$pid" 2>/dev/null; then
    if wait "$pid"; then code=0; else code=$?; fi
    break
  fi
  sleep 0.5
done
if [ "$code" = timeout ]; then kill -9 "$pid" 2>/dev/null || true; fi
pid=""
if [ "$code" != 0 ] || ! grep -q '"selftest_ok": true' "$json" 2>/dev/null; then
  fail "window self-test failed (exit $code)"
fi
cp -R "$HOME/Library/Logs/Pulso" "$out/pulso-logs" 2>/dev/null || true

echo "::notice title=Release test (macOS)::$(basename "$dmg") failures=$failures headless_ready=$ready selftest_exit=$code"
[ "$failures" -eq 0 ]

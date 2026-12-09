#!/usr/bin/env bash
# rust-core.yml, job `contract`: the Rust server keeps the v0 contract (plan 3.5 and 6.2).
# Run from the repository root after `cargo build --locked -p pulso-cli`:
#   SMOKE_SHELLS="powershell pwsh" V0_SERVER=windows bash tests/ci/contract.sh
#
#   SMOKE_SHELLS  shells that run tests/smoke.ps1, unchanged, against the Rust server:
#                 `powershell` (Windows PowerShell 5.1, must finish in under 30 s) and/or `pwsh`
#   V0_SERVER     `windows` (windows/server.ps1) or `macos` (macos/server.pl): the v0 server is
#                 started read-only from the checkout and checked with the v0-compatible
#                 schema; empty = no v0 comparison
#
# Works with the bash 3.2 of macOS and with Git Bash on Windows.
set -euo pipefail

shells="${SMOKE_SHELLS:?SMOKE_SHELLS is required}"
v0="${V0_SERVER:-}"
logs="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/pulso-contract"
rust_port=18080
v0_port=18081

bin=target/debug/pulso-headless
if [ -f "$bin.exe" ]; then bin="$bin.exe"; fi
if [ ! -f "$bin" ]; then
  echo "::error title=Contract::$bin is missing: run cargo build --locked -p pulso-cli first."
  exit 1
fi

mkdir -p "$logs"
rust_pid=""
v0_pid=""

finish() {
  status=$?
  if [ -n "$rust_pid" ]; then kill "$rust_pid" 2>/dev/null || true; fi
  if [ -n "$v0_pid" ]; then kill "$v0_pid" 2>/dev/null || true; fi
  if [ "$status" -ne 0 ]; then
    for log in "$logs"/*.log; do
      [ -f "$log" ] || continue
      echo "::group::$log"
      tail -n 200 "$log" || true
      echo "::endgroup::"
    done
  fi
  exit "$status"
}
trap finish EXIT

echo "== Rust server with fake metrics on port $rust_port"
"$bin" --fake-metrics --port "$rust_port" > "$logs/pulso-headless.log" 2>&1 &
rust_pid=$!

# Waits for the first complete sample (up to 30 s), then checks it.
"$bin" --check-contract "http://localhost:$rust_port"
"$bin" --check-contract "http://localhost:$rust_port" --strict

for shell in $shells; do
  echo "== tests/smoke.ps1 with $shell"
  started=$SECONDS
  case "$shell" in
    powershell) powershell -NoProfile -ExecutionPolicy Bypass -File tests/smoke.ps1 -Url "http://localhost:$rust_port" ;;
    pwsh) pwsh -NoProfile -File tests/smoke.ps1 -Url "http://localhost:$rust_port" ;;
    *) echo "::error title=Contract::unknown shell '$shell' in SMOKE_SHELLS"; exit 1 ;;
  esac
  took=$((SECONDS - started))
  echo "smoke.ps1 with $shell took ${took}s"
  if [ "$shell" = powershell ] && [ "$took" -ge 30 ]; then
    echo "::error title=Contract::smoke.ps1 on Windows PowerShell 5.1 took ${took}s; the limit is 30 s."
    exit 1
  fi
done

# The Rust server must still be the process started above (it did not crash and restart).
if ! kill -0 "$rust_pid" 2>/dev/null; then
  echo "::error title=Contract::pulso-headless stopped during the tests."
  exit 1
fi

case "$v0" in
  "") echo "== no v0 comparison on this runner" ;;
  windows)
    echo "== v0 PowerShell server on port $v0_port (read-only, from the checkout)"
    powershell -NoProfile -ExecutionPolicy Bypass -File windows/server.ps1 -Port "$v0_port" > "$logs/v0-server.log" 2>&1 &
    v0_pid=$!
    ;;
  macos)
    echo "== v0 Perl server on port $v0_port (read-only, from the checkout)"
    /usr/bin/perl macos/server.pl --port "$v0_port" > "$logs/v0-server.log" 2>&1 &
    v0_pid=$!
    ;;
  *) echo "::error title=Contract::unknown V0_SERVER '$v0'"; exit 1 ;;
esac

if [ -n "$v0_pid" ]; then
  # TODO(M3): macOS RAM parity (plan 6.2, contract row): the median of 10 paired samples of
  # the Rust server within 3% of this v0 Perl server. It needs the real macOS sampler; until
  # then the Rust server here runs with --fake-metrics. Extend this block, not a second job.
  # The same schema on both servers: what v0 sends, the Rust server may send.
  "$bin" --check-contract "http://localhost:$v0_port"
  "$bin" --check-contract "http://localhost:$rust_port"
  # The strict contract is the Rust server's alone; v0 is expected to break it
  # (floats for integers, empty cores), which shows the two schemas really differ.
  if "$bin" --check-contract "http://localhost:$v0_port" --strict > "$logs/v0-strict.log" 2>&1; then
    echo "::notice title=Contract::The v0 server also keeps the strict schema on this runner."
  else
    echo "v0 breaks the strict schema, as expected:"
    tail -n 5 "$logs/v0-strict.log" || true
  fi
fi

echo "Contract: all checks passed."

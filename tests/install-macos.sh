#!/usr/bin/env bash
# Install layer on macOS (plan 6.2 `build-macos`, milestone M7 minimal / M8 full).
# Usage: bash tests/install-macos.sh <path to the pulso binary> [out dir]
#
#   - `pulso --install` writes the LaunchAgent io.github.pulso-stack.pulso (plutil -lint, label,
#     --autostart, RunAtLoad, no KeepAlive);
#   - `pulso --install` from a path under /Volumes is refused (translocation guard): checked
#     only when a disk image can be made (hdiutil), else reported as skipped;
#   - `pulso --uninstall` (the in-app uninstall) leaves no plist, no Application Support/Pulso
#     and no Logs/Pulso.
# Every key fact is a ::notice; failures are ::error and make the script exit 1.
set -uo pipefail

exe="${1:?usage: install-macos.sh <pulso binary> [out dir]}"
out="${2:-out}"
mkdir -p "$out"
failures=0
plist="$HOME/Library/LaunchAgents/io.github.pulso-stack.pulso.plist"
support="$HOME/Library/Application Support/Pulso"
logs="$HOME/Library/Logs/Pulso"

pass() { echo "PASS  $1"; echo "::notice title=install-macos::$1"; }
fail() { echo "FAIL  $1"; echo "::error title=install-macos::$1"; failures=$((failures + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2"; fi; }

rm -f "$plist"
"$exe" --install
code=$?
check '[ "$code" -eq 0 ]' "--install exit code $code (expected 0)"
check '[ -f "$plist" ]' "LaunchAgent written: $plist"
if [ -f "$plist" ]; then
  cp "$plist" "$out/"
  check 'plutil -lint "$plist" >/dev/null' "plutil -lint accepts the LaunchAgent"
  check 'grep -q "<string>io.github.pulso-stack.pulso</string>" "$plist"' "LaunchAgent label io.github.pulso-stack.pulso"
  check 'grep -q "<string>--autostart</string>" "$plist"' "LaunchAgent starts pulso --autostart"
  check 'grep -q "<key>RunAtLoad</key>" "$plist"' "LaunchAgent has RunAtLoad"
  check '! grep -q "KeepAlive" "$plist"' "LaunchAgent has no KeepAlive"
fi

dmg="$out/translocation-test.dmg"
if hdiutil create -quiet -size 64m -fs HFS+ -volname PulsoInstallTest "$dmg" &&
   mount_point="$(hdiutil attach -nobrowse "$dmg" | awk -F'\t' '/\/Volumes\// {print $NF}')" &&
   [ -n "$mount_point" ]; then
  cp "$exe" "$mount_point/pulso"
  "$mount_point/pulso" --install
  code=$?
  check '[ "$code" -ne 0 ]' "--install from $mount_point is refused (exit code $code)"
  hdiutil detach -quiet "$mount_point" || true
else
  echo "::notice title=install-macos::translocation check skipped (no disk image could be made)"
fi
rm -f "$dmg"

"$exe" --uninstall
code=$?
check '[ "$code" -eq 0 ]' "--uninstall exit code $code (expected 0)"
check '[ ! -e "$plist" ]' "no LaunchAgent after uninstall"
check '[ ! -e "$support" ]' "no Application Support/Pulso after uninstall"
check '[ ! -e "$logs" ]' "no Logs/Pulso after uninstall"

if [ "$failures" -gt 0 ]; then
  echo "install-macos: $failures failure(s)"
  exit 1
fi
echo "install-macos: all checks passed"

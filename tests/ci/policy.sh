#!/usr/bin/env bash
# rust-core.yml, job `policy`: structure rules of the workspace (plan 3.1, 3.6, 6.2).
# Text checks only: no compiler, no network. Run from the repository root:
#   bash tests/ci/policy.sh
# Every violation is printed as `file:line: message`; the script fails at the end if there is any.
set -uo pipefail

failures=0

fail() {
  # fail <file> <line> <message>
  failures=$((failures + 1))
  echo "$1:$2: $3"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then
    echo "::error file=$1,line=$2,title=Policy::$3"
  fi
}

section() { echo; echo "== $1"; }

# Files of the working tree (tracked or not yet committed), never ignored ones.
files() { git ls-files --cached --others --exclude-standard -- "$@" | sort -u; }

# scan <label> <extended-regex> <file>...
# Reports every line whose code part (the text before a `//` comment) matches the regex.
scan() {
  local label="$1" regex="$2" f hits
  shift 2
  for f in "$@"; do
    [ -f "$f" ] || continue
    hits="$(awk -v re="$regex" '{ code = $0; sub(/\/\/.*$/, "", code); if (code ~ re) print NR }' "$f")"
    for n in $hits; do fail "$f" "$n" "$label"; done
  done
}

mapfile -t rust_files < <(files ':(glob)crates/**/*.rs')
# Test data (captured fixtures, golden files) records what the capture used; it is not code.
mapfile -t crate_text < <(files 'crates' | grep -E '\.(rs|toml|json|js|html|css)$' \
  | grep -v -E '/tests/(fixtures|golden)/')
mapfile -t crate_manifests < <(files ':(glob)crates/*/Cargo.toml')

# ---------------------------------------------------------------------------
section "Toolchain: rust-toolchain.toml and the workflows agree with mise.toml"

mise_rust="$(sed -n 's/^rust[[:space:]]*=.*version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' mise.toml | head -n 1)"
[ -n "$mise_rust" ] || fail mise.toml 1 "no exact rust version found in [tools]"
if [ -f rust-toolchain.toml ]; then
  channel="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' rust-toolchain.toml | head -n 1)"
  if [ "$channel" != "$mise_rust" ]; then
    fail rust-toolchain.toml 1 "channel \"$channel\" differs from rust \"$mise_rust\" in mise.toml"
  fi
else
  fail rust-toolchain.toml 1 "missing (rustup users need it; channel must equal rust in mise.toml)"
fi

mise_min="$(sed -n 's/^min_version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' mise.toml | head -n 1)"
[ -n "$mise_min" ] || fail mise.toml 1 "min_version is missing"
for wf in .github/workflows/*.yml; do
  uses="$(grep -cE '^[[:space:]]*-?[[:space:]]*uses:[[:space:]]*jdx/mise-action@[0-9a-f]{40}([[:space:]]|$)' "$wf")"
  any="$(grep -cE '^[[:space:]]*-?[[:space:]]*uses:[[:space:]]*jdx/mise-action@' "$wf")"
  pins="$(grep -cE "^[[:space:]]+version:[[:space:]]*[\"']?${mise_min}[\"']?[[:space:]]*(#.*)?\$" "$wf")"
  if [ "$any" != "$uses" ]; then
    fail "$wf" 1 "jdx/mise-action must be pinned by a full commit SHA"
  fi
  if [ "$uses" != "$pins" ]; then
    fail "$wf" 1 "every jdx/mise-action step must pin mise with version: \"$mise_min\" (min_version of mise.toml); found $pins for $uses steps"
  fi
done
echo "rust $mise_rust, mise $mise_min"

# ---------------------------------------------------------------------------
section "unsafe: only in the OS layers, and every use explained with // SAFETY:"

for f in "${rust_files[@]}"; do
  case "$f" in
    crates/pulso-metrics/src/windows/* | crates/pulso-metrics/src/macos/* | \
    crates/pulso-install/src/windows/* | crates/pulso-install/src/macos/* | \
    crates/pulso-app/src/*) allowed=1 ;;
    *) allowed=0 ;;
  esac
  out="$(awk -v allowed="$allowed" '
    {
      raw = $0; code = $0; sub(/\/\/.*$/, "", code)
      if (raw ~ /SAFETY:/) last_safety = NR
      if (code ~ /(^|[^A-Za-z0-9_])unsafe([^A-Za-z0-9_]|$)/) {
        if (!allowed) { print NR ": unsafe is not allowed in this file"; next }
        # Declarations document their contract in a `# Safety` section instead.
        if (code ~ /unsafe[ \t]+(fn|extern|trait)([^A-Za-z0-9_]|$)/) next
        if (last_safety == 0 || NR - last_safety > 8)
          print NR ": unsafe without a // SAFETY: comment on the lines just above"
      }
    }' "$f")"
  while IFS= read -r line; do
    [ -n "$line" ] && fail "$f" "${line%%:*}" "${line#*: }"
  done <<< "$out"
done

for lib in crates/pulso-core/src/lib.rs crates/pulso-adb/src/lib.rs; do
  if [ ! -f "$lib" ]; then
    fail "$lib" 1 "missing"
  elif ! grep -q '^#!\[forbid(unsafe_code)\]' "$lib"; then
    fail "$lib" 1 "must start with #![forbid(unsafe_code)]"
  fi
done

# ---------------------------------------------------------------------------
section "No PowerShell or cmd in the crates"

for f in "${crate_text[@]}"; do
  [ -f "$f" ] || continue
  hits="$(grep -n -i -E '"[^"]*(powershell|pwsh)[^"]*"|"cmd(\.exe)?"|(^|[^a-z0-9_])cmd(\.exe)?[[:space:]]+/[ck]([^a-z0-9_]|$)' "$f" | cut -d: -f1)"
  for n in $hits; do fail "$f" "$n" "PowerShell / cmd must not be used from the Rust version"; done
done

# ---------------------------------------------------------------------------
section "ureq: only crates/pulso-adb/src/fetch.rs and crates/pulso-weather/src/http.rs"

others=()
for f in "${rust_files[@]}"; do
  case "$f" in crates/pulso-adb/src/fetch.rs | crates/pulso-weather/src/http.rs) ;; *) others+=("$f") ;; esac
done
scan "ureq may only be used in crates/pulso-adb/src/fetch.rs and crates/pulso-weather/src/http.rs" \
  '(^|[^A-Za-z0-9_])ureq::|(^|[^A-Za-z0-9_])(use|extern[ \t]+crate)[ \t]+ureq([^A-Za-z0-9_]|$)' "${others[@]}"

for f in "${crate_manifests[@]}"; do
  case "$f" in crates/pulso-adb/Cargo.toml | crates/pulso-weather/Cargo.toml) continue ;; esac
  hits="$(grep -n -E '^[[:space:]]*ureq[[:space:]]*(=|\.)' "$f" | cut -d: -f1)"
  for n in $hits; do fail "$f" "$n" "only pulso-adb and pulso-weather may depend on ureq"; done
done

# The weather: two hosts, HTTPS only, no redirect. A new host is a new promise to the user
# (CODE_SIGNING.md, Privacy), so it must be added here and there.
weather_http=crates/pulso-weather/src/http.rs
weather_hosts="$(grep -o -h -E 'https?://[A-Za-z0-9.-]+' "$weather_http" | sort -u | tr '\n' ' ')"
[ "$weather_hosts" = "https://api.open-meteo.com https://geocoding-api.open-meteo.com " ] ||
  fail "$weather_http" 1 "the weather may only ask the two Open-Meteo hosts, not: $weather_hosts"
for host in api.open-meteo.com geocoding-api.open-meteo.com; do
  grep -q -F "`$host`" CODE_SIGNING.md || fail CODE_SIGNING.md 1 "the privacy statement must name $host"
done
grep -q -F '.https_only(true)' "$weather_http" && grep -q -F '.max_redirects(0)' "$weather_http" ||
  fail "$weather_http" 1 "the weather needs https_only(true) and max_redirects(0)"

# ---------------------------------------------------------------------------
section "std::process::Command: only in the allowlisted files"

others=()
for f in "${rust_files[@]}"; do
  case "$f" in
    crates/*/tests/*) ;;   # integration tests may start the binaries under test
    crates/pulso-metrics/src/windows/gpu_nvidia_smi.rs | \
    crates/pulso-metrics/src/macos/gpu_ioreg.rs | \
    crates/pulso-metrics/src/macos/host_clock.rs | \
    crates/pulso-adb/src/server.rs | \
    crates/pulso-install/src/windows/uninstall.rs | \
    crates/pulso-install/src/windows/wsl.rs | \
    crates/pulso-install/src/macos/uninstall.rs | \
    crates/pulso-install/src/macos/launch_agent.rs | \
    crates/pulso-install/src/macos/listener_owner.rs | \
    crates/pulso-app/src/opener.rs) ;;
    *) others+=("$f") ;;
  esac
done
scan "std::process::Command is only allowed in the files listed in tests/ci/policy.sh (plan 3.1)" \
  'process::Command|(^|[^A-Za-z0-9_])Command::new' "${others[@]}"

# ---------------------------------------------------------------------------
section "Release: the workspace version has its hand-written notes"

ws_version="$(tr -d '\r' < Cargo.toml | sed -n '/^\[workspace\.package\]/,/^\[/s/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
if [ -z "$ws_version" ]; then
  fail Cargo.toml 1 "no version in [workspace.package]"
else
  notes_out="$(VERSION="$ws_version" TAG="v$ws_version" SIGNED=false MACOS=false PRERELEASE=true REPO=pulso-stack/pulse bash tests/ci/release-notes.sh 2> /dev/null || true)"
  for heading in "## What's new" '## Known limits' '## Download' '## Check your download'; do
    [ "$(tr -d '\r' <<< "$notes_out" | grep -cxF "$heading")" = 1 ] ||
      fail .github/release-notes-template.md 1 "the notes of $ws_version need '$heading' exactly once (.github/release-notes/$ws_version.md)"
  done
fi

# ---------------------------------------------------------------------------
section "index.html: no external resources, same bytes on every OS"

if [ -f index.html ]; then
  hits="$(grep -n -i -E "[a-z][a-z0-9+.-]*://|(src|href|action)[[:space:]]*=[[:space:]]*[\"']?//|url\\([[:space:]]*[\"']?//|@import" index.html | cut -d: -f1)"
  for n in $hits; do fail index.html "$n" "the page must not reference any URL (everything is inline)"; done
else
  fail index.html 1 "missing"
fi
if ! grep -q -E '^index\.html[[:space:]].*eol=lf' .gitattributes; then
  fail .gitattributes 1 "needs the line 'index.html text eol=lf' so the embedded page has the same bytes on every runner"
fi

# ---------------------------------------------------------------------------
section "App window: no HTML injection sinks, production features only"

mapfile -t ui_files < <(files 'crates/pulso-app/ui')
for f in "${ui_files[@]}"; do
  [ -f "$f" ] || continue
  hits="$(grep -n -E 'innerHTML|insertAdjacentHTML|document\.write|(^|[^A-Za-z0-9_.])eval[[:space:]]*\(' "$f" | cut -d: -f1)"
  for n in $hits; do fail "$f" "$n" "innerHTML / insertAdjacentHTML / eval / document.write are not allowed in the app UI"; done
done

app_manifest=crates/pulso-app/Cargo.toml
if [ -f "$app_manifest" ]; then
  # Declared on the tauri dependency itself (here, or in [workspace.dependencies] when this
  # manifest inherits it), never on a command line: every build is a production build.
  if ! grep -q 'custom-protocol' "$app_manifest" &&
     ! { grep -q -E '^[[:space:]]*tauri[[:space:]]*(=.*workspace[[:space:]]*=[[:space:]]*true|\.workspace[[:space:]]*=[[:space:]]*true)' "$app_manifest" &&
         grep -q -E '^tauri[[:space:]]*=.*custom-protocol' Cargo.toml; }; then
    fail "$app_manifest" 1 "the tauri dependency must enable the \"custom-protocol\" feature in a manifest"
  fi
  hits="$(grep -n 'test-seams' "$app_manifest" | grep -v -E '^[0-9]+:[[:space:]]*#' | cut -d: -f1)"
  for n in $hits; do fail "$app_manifest" "$n" "the test-seams feature of pulso-adb must stay off in pulso-app"; done
else
  fail "$app_manifest" 1 "missing"
fi

# ---------------------------------------------------------------------------
section "Release: provenance is also published as Pulso-<version>.intoto.jsonl and verified"

# OpenSSF Scorecard (Signed-Releases) gives full marks only to releases with a *.intoto.jsonl
# asset; the attest job writes it and checks it with gh attestation verify --bundle.
release_wf=.github/workflows/release-rust.yml
if [ -f "$release_wf" ]; then
  n="$(grep -n -E '^[[:space:]]+intoto="\$ASSETS/Pulso-\$VERSION\.intoto\.jsonl"' "$release_wf" | cut -d: -f1 | head -n 1)"
  if [ -z "$n" ]; then
    fail "$release_wf" 1 "the attest job must write the provenance bundle to \$ASSETS/Pulso-\$VERSION.intoto.jsonl"
  elif ! grep -q -E 'for bundle in "\$provenance" "\$intoto"; do' "$release_wf"; then
    fail "$release_wf" "$n" "Pulso-\$VERSION.intoto.jsonl must be checked with gh attestation verify --bundle"
  fi
else
  fail "$release_wf" 1 "missing"
fi

# ---------------------------------------------------------------------------
section "Workflows: a run on main is never cancelled by the next push"

# With one group for the branch, two merges in a row leave the first commit of main without
# results, and the group also drops what waits in its queue. A group of its own avoids both.
for wf in .github/workflows/*.yml; do
  wf_text="$(tr -d '\r' < "$wf")"
  sed -n '/^on:/,/^[a-z]*:/p' <<< "$wf_text" | grep -q -E '^  push:' || continue
  sed -n '/^on:/,/^permissions:/p' <<< "$wf_text" | grep -q -E 'branches: \[main\]' || continue
  grep -q -E '^  cancel-in-progress: true' <<< "$wf_text" || continue
  grep -q -E '^  group: .*\|\| github\.run_id \}\}$' <<< "$wf_text" ||
    fail "$wf" 1 "the concurrency group must end in '|| github.run_id' (pushes to main)"
done

# ---------------------------------------------------------------------------
section "Release: signed tags only, and nothing permanent before the approval"

# Every job that can write something outside its own run waits for the owner.
release_text="$(tr -d '\r' < "$release_wf")"
for job in sign-windows attest publish; do
  block="$(sed -n "/^  $job:$/,/^  [a-z]/p" <<< "$release_text")"
  grep -qxF '    environment: release' <<< "$block" || fail "$release_wf" 1 "$job must run in the environment release"
done
bash tests/ci/release-check-test.sh || fail tests/ci/release-check.sh 1 "tests/ci/release-check-test.sh failed"

# ---------------------------------------------------------------------------
section "App: every phase of tests/ui-windows.ps1 runs in exactly one part, and every part runs"

# The parts are named in three places that must agree: the values of -Part, the phase table of
# the script and the matrix of the ui-windows job. `all` is every phase, for the release.
ui_test=tests/ui-windows.ps1
app_wf=.github/workflows/app.yml
if [ -f "$ui_test" ] && [ -f "$app_wf" ]; then
  ui_text="$(tr -d '\r' < "$ui_test")"
  ui_values="$(sed -n "s/^[[:space:]]*\[ValidateSet(\(.*\))\]\[string\]\$Part = 'all',\{0,1\}\$/\1/p" <<< "$ui_text" \
    | tr ',' '\n' | tr -d "' " | grep -v -x all | sort)"
  # "<phase>=<part>", one line per entry of the table
  ui_table="$(sed -n "/^\$phaseParts = /,/^}/s/^[[:space:]]*'\([^']*\)'[[:space:]]*=[[:space:]]*'\([^']*\)'\$/\1=\2/p" <<< "$ui_text")"
  ui_parts="$(sed 's/.*=//' <<< "$ui_table" | sort -u)"
  ui_blocks="$(sed -n "s/^if (Enter-Phase '\([^']*\)') {\$/\1/p" <<< "$ui_text" | sort)"
  # Sorted but not made unique: a part or a phase that is there twice is a difference too.
  ui_matrix="$(sed -n '/^  ui-windows:/,/^  [a-z]/s/^[[:space:]]*- part:[[:space:]]*\([^[:space:]]*\).*/\1/p' "$app_wf" | sort)"
  [ -n "$ui_table" ] || fail "$ui_test" 1 "the phase table \$phaseParts was not found"
  if [ "$ui_values" != "$ui_parts" ]; then
    fail "$ui_test" 1 "the values of -Part (${ui_values//$'\n'/, }) differ from the parts of \$phaseParts (${ui_parts//$'\n'/, })"
  fi
  if [ "$(sed 's/=.*//' <<< "$ui_table" | sort)" != "$ui_blocks" ]; then
    fail "$ui_test" 1 "every phase of \$phaseParts needs exactly one 'if (Enter-Phase ...)' block, and every block a phase"
  fi
  if [ "$ui_matrix" != "$ui_parts" ]; then
    fail "$app_wf" 1 "the ui-windows job runs the parts (${ui_matrix//$'\n'/, }); the script has (${ui_parts//$'\n'/, })"
  fi
  if ! grep -q -E 'ui-windows\.ps1 .*-Part "\$env:PART"' "$app_wf"; then
    fail "$app_wf" 1 "the ui-windows job must pass its part to the script"
  fi
else
  fail "$ui_test" 1 "missing (or $app_wf)"
fi

# ---------------------------------------------------------------------------
section "Install: the shipped and ci-hooks builds each run their own tests"

install_wf=.github/workflows/install.yml
install_text="$(tr -d '\r' < "$install_wf")"
for job in shipped-windows install-windows; do
  block="$(sed -n "/^  $job:$/,/^  [a-z]/p" <<< "$install_text")"
  grep -qxF '    needs: gate' <<< "$block" || fail "$install_wf" 1 "$job must depend directly on the gate"
  invocation="$(sed -n 's|^        run: ./tests/install-windows.ps1 ||p' <<< "$block")"
  if [ "$job" = shipped-windows ]; then
    grep -qxF '        run: ./tests/ci/build-windows.ps1 -OutDir "$env:RUNNER_TEMP/shipped"' <<< "$block" ||
      fail "$install_wf" 1 "the shipped build needs the PE inventory gate"
    [[ "$invocation" == '-ShippedOnly -Exe "$env:RUNNER_TEMP/shipped/pulso.exe" -OutDir '* ]] ||
      fail "$install_wf" 1 "the shipped build must reject --quiet"
  else
    grep -qxF '          cargo build --release --locked -p pulso-app --features ci-hooks' <<< "$block" ||
      fail "$install_wf" 1 "the install suite needs the ci-hooks build"
    [[ "$invocation" == '-Exe "$env:RUNNER_TEMP/ci-hooks/pulso.exe" -OutDir '* && "$invocation" != *-ShippedOnly* ]] ||
      fail "$install_wf" 1 "ci-hooks must run the full install suite"
  fi
done

# ---------------------------------------------------------------------------
section "Text files: no control characters"

# A backslash sequence expanded by a tool on the way into a file (`\b` in `Git\bin\bash.exe`
# became two backspaces in the README) is invisible in a rendered page and in most diffs.
# Tab, line feed and carriage return are the only control characters a text file may hold.
# Not covered: a file git takes for binary (a NUL in its first 8000 bytes) is skipped whole.
# Test data (captured fixtures, golden files, fuzz seeds) records what was captured.
ctl_hits="$(LC_ALL=C git -c core.quotePath=false grep -n -I -P --untracked --exclude-standard \
  '[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]' -- . \
  ':(exclude,glob)**/tests/fixtures/**' ':(exclude,glob)**/tests/golden/**' \
  ':(exclude)fuzz/corpus-seed' 2>&1)"
case $? in
  0)
    while IFS=: read -r f n _; do
      [ -n "$f" ] && fail "$f" "$n" "control character in a text file (a backslash sequence was probably expanded)"
    done <<< "$ctl_hits"
    ;;
  1) ;; # no match
  *) fail tests/ci/policy.sh 1 "the control character check could not run: ${ctl_hits%%$'\n'*}" ;;
esac

# ---------------------------------------------------------------------------
section "Area workflows: their required result cannot be skipped by accident"

for name in app install adb rust-metrics-win; do
  wf=".github/workflows/$name.yml"
  grep -qF "bash tests/ci/changed.sh $wf" "$wf" || fail "$wf" 1 "the job gate must run tests/ci/changed.sh with this file"
  # The job `result` must always run (a skipped required check counts as passed), wait for every
  # other job, and hand over the result of each one, `gate` first.
  text="$(tr -d '\r' < "$wf")"
  block="$(sed -n '/^  result:$/,/^  [a-z]/p' <<< "$text")"
  needs="$(sed -n 's/^    needs: \[\(.*\)\]$/\1/p' <<< "$block" | tr -d ' ')"
  wanted=""
  for job in ${needs//,/ }; do wanted="$wanted \${{ needs.$job.result }}"; done
  others="$(sed -n '/^jobs:$/,$p' <<< "$text" | sed -n 's/^  \([a-z][a-z-]*\):$/\1/p' | grep -v -x -e result -e adb-pin | tr '\n' ',')"
  grep -qx '    if: always()' <<< "$block" || fail "$wf" 1 "the job result needs 'if: always()'"
  grep -qF 'bash tests/ci/result.sh' <<< "$block" || fail "$wf" 1 "the job result must run tests/ci/result.sh"
  grep -qxF "          RESULTS:$wanted" <<< "$block" || fail "$wf" 1 "RESULTS must hold the result of every job in needs, in that order"
  [ "$others" = "$needs," ] || fail "$wf" 1 "the job result must wait for every job, gate first: ${others%,}"
  # `pull_request:` with nothing on its line and nothing indented below it.
  tr -d '\r' < "$wf" | awk '/^  pull_request:[[:space:]]*(#.*)?$/ { found = 1; getline; if (/^    /) found = 0 } END { exit !found }' ||
    fail "$wf" 1 "pull_request must have no filter: the result is a required check"
done
bash tests/ci/changed-test.sh || fail tests/ci/changed.sh 1 "tests/ci/changed-test.sh failed"

# ---------------------------------------------------------------------------
echo
if [ "$failures" -gt 0 ]; then
  echo "Policy: $failures violation(s)."
  exit 1
fi
echo "Policy: all rules hold (${#rust_files[@]} Rust files checked)."

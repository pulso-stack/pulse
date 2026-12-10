#!/usr/bin/env bash
# rust-core.yml, job `deny`: keep osv-scanner.toml honest. Every ignored advisory must
#   - have a reason and an end date that has not passed;
#   - be listed below with the crates it is about;
#   - name crates that no shipped target compiles (normal or build dependencies), which is the
#     reason each entry gives. `cargo tree` resolves features, so a crate that is in Cargo.lock
#     only as an unused optional dependency is not reported here, while OSV still flags it.
set -uo pipefail

file=osv-scanner.toml
targets=(x86_64-pc-windows-msvc aarch64-apple-darwin x86_64-apple-darwin)

# Advisory id -> crates it concerns (space-separated).
declare -A crates=(
  [RUSTSEC-2026-0370]="zvariant"
  [RUSTSEC-2026-0371]="zbus_names"
  [RUSTSEC-2026-0372]="zvariant_derive"
  [RUSTSEC-2026-0543]="chrono"
)

failures=0
fail() { echo "::error title=osv-scanner.toml::$1"; failures=$((failures + 1)); }

today="$(date -u +%Y-%m-%d)"
ids=()
id="" until="" reason=""
check_entry() {
  [ -z "$id" ] && return
  ids+=("$id")
  [ -n "$reason" ] || fail "$id has no reason"
  if [ -z "$until" ]; then
    fail "$id has no ignoreUntil"
  elif [[ "$until" < "$today" ]]; then
    fail "$id: ignoreUntil $until has passed; look at the advisory again"
  fi
  [ -n "${crates[$id]+x}" ] || fail "$id is not listed in tests/ci/osv-ignores.sh"
}
while IFS= read -r line; do
  line="${line%$'\r'}"
  case "$line" in
    '[[IgnoredVulns]]') check_entry; id="" until="" reason="" ;;
    id\ =*) id="$(sed -E 's/^id = "(.*)"$/\1/' <<<"$line")" ;;
    ignoreUntil\ =*) until="$(sed -E 's/^ignoreUntil = ([0-9-]+).*$/\1/' <<<"$line")" ;;
    reason\ =*) reason="$(sed -E 's/^reason = "(.*)"$/\1/' <<<"$line")" ;;
  esac
done < "$file"
check_entry

for listed in "${!crates[@]}"; do
  printf '%s\n' "${ids[@]}" | grep -qx "$listed" || fail "$listed is listed in this script but not ignored in $file"
done

for id in "${ids[@]}"; do
  for crate in ${crates[$id]:-}; do
    for target in "${targets[@]}"; do
      if ! tree="$(cargo tree --locked --workspace --target "$target" -e normal,build --prefix none 2>/dev/null)"; then
        fail "cargo tree failed for $target"
        continue
      fi
      if printf '%s\n' "$tree" | grep -qE "^${crate} v[0-9]"; then
        fail "$id: $crate is compiled for $target, so the ignore reason is no longer true"
      fi
    done
  done
done

if [ "$failures" -ne 0 ]; then
  exit 1
fi
echo "osv-scanner.toml: ${#ids[@]} ignored advisories, none of their crates is compiled for a shipped target"

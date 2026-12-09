#!/usr/bin/env bash
# rust-core.yml, job `deny`: record how many crates each shipped target links or builds with
# (normal + build dependencies, dev-dependencies excluded), counted with `cargo tree --target`.
# M0 records the number as the provisional budget (plan section 8); nothing is enforced here,
# the hard limit comes after spike S1.
set -uo pipefail

summary="${GITHUB_STEP_SUMMARY:-/dev/stdout}"
targets=(x86_64-pc-windows-msvc aarch64-apple-darwin x86_64-apple-darwin)

{
  echo "### Package count per shipped target (provisional budget)"
  echo
  echo "| Target | Packages |"
  echo "| --- | --- |"
} >> "$summary"

for target in "${targets[@]}"; do
  if tree="$(cargo tree --locked --workspace --target "$target" -e normal,build --prefix none)"; then
    # One line per package occurrence: `name vX.Y.Z (notes)`. Keep `name vX.Y.Z`, count unique.
    count="$(printf '%s\n' "$tree" | sed 's/ (.*//' | grep -E '^[A-Za-z0-9_-]+ v[0-9]' | sort -u | wc -l | tr -d '[:space:]')"
  else
    count="unknown"
    echo "::warning title=Package count::cargo tree failed for $target; no number recorded."
  fi
  echo "$target: $count"
  echo "| \`$target\` | $count |" >> "$summary"
done

if [ -f Cargo.lock ]; then
  echo "Cargo.lock (all platforms): $(grep -c '^\[\[package\]\]' Cargo.lock)"
fi
exit 0

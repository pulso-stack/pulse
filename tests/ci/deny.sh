#!/usr/bin/env bash
# rust-core.yml, job `deny`: run cargo-deny and turn its diagnostics into public
# annotations (job logs need sign-in; check-run annotations do not).
set -uo pipefail

out="$(mktemp)"
cargo deny --locked --format json check advisories bans licenses sources 2>"$out"
status=$?

# Each stderr line is a JSON object; keep error/warning diagnostics.
jq -r '
  select(.type == "diagnostic")
  | .fields
  | select(.severity == "error" or .severity == "warning")
  | [
      (if .severity == "error" then "error" else "warning" end),
      ("cargo-deny " + (.code // "")),
      ((.message // "") + (if (.notes // []) | length > 0 then " | " + ((.notes // []) | join(" | ")) else "" end)
        + (if (.labels // []) | length > 0 then " | " + ((.labels // []) | map(.span // "" | tostring) | join(", ")) else "" end))
    ]
  | @tsv' "$out" 2>/dev/null \
| while IFS=$'\t' read -r level title message; do
    message="${message//'%'/'%25'}"
    message="${message//$'\r'/'%0D'}"
    message="${message//$'\n'/'%0A'}"
    title="${title//'%'/'%25'}"; title="${title//':'/'%3A'}"; title="${title//','/'%2C'}"
    echo "::${level} title=${title}::${message}"
  done

if [ "$status" -ne 0 ]; then
  # Fallback when the JSON could not be parsed: show the raw tail as one annotation.
  if ! jq -e 'select(.type == "diagnostic")' "$out" >/dev/null 2>&1; then
    tail_text="$(tail -n 20 "$out" | tr '\n' ' ')"
    echo "::error title=cargo-deny::${tail_text//'%'/'%25'}"
  fi
fi
exit "$status"

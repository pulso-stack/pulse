#!/usr/bin/env bash
# Job `gate` of the workflows that test one area (app, install, adb, Windows metrics): does this
# run have anything to test?
#
#   bash tests/ci/changed.sh .github/workflows/<name>.yml
#
# Their last job is a required check, so on a pull request these workflows always start: a
# workflow that a path filter keeps from starting would leave the check pending for ever. This
# script then compares the files of the pull request with the `paths:` list of the workflow (the
# same list that filters pushes to main) and writes `run=true` or `run=false`. Every other event
# runs everything. Anything unexpected is an error, never `run=false`.
#
# The checkout must hold the merge commit of the pull request and its parents (fetch-depth: 2):
# its first parent is main, so the difference is what the pull request brings.
set -euo pipefail

workflow="$1"
fail() { echo "::error title=Changed files::$1"; exit 1; }

run=true
if [ "${GITHUB_EVENT_NAME:-}" = pull_request ]; then
  [ -f "$workflow" ] || fail "There is no $workflow."
  # The items of the first `paths:` list, without quotes and comments.
  patterns=()
  while IFS= read -r item; do
    patterns+=(":(glob)$item")
  done < <(awk '
    /^    paths:[[:space:]]*\r?$/ { inside = 1; next }
    inside && /^      - / { sub(/^      - */, ""); sub(/[[:space:]]+#.*$/, ""); gsub(/[\047"\r]/, ""); sub(/[[:space:]]+$/, ""); print; next }
    inside && !/^[[:space:]]*(#.*)?\r?$/ { exit }
  ' "$workflow")
  [ "${#patterns[@]}" -gt 0 ] || fail "$workflow has no paths: list."
  for item in "${patterns[@]}"; do
    case "$item" in *'!'*) fail "$workflow: an excluding path is not supported here: $item" ;; esac
  done
  git rev-parse -q --verify 'HEAD^2^{commit}' > /dev/null || fail "This is not the merge commit of a pull request."
  changed="$(git diff --name-only --no-renames 'HEAD^1' HEAD -- "${patterns[@]}")"
  if [ -z "$changed" ]; then
    run=false
    echo "::notice title=Nothing to test here::The pull request changes none of the files listed in $workflow."
  else
    echo "Changed files of this area:"
    printf '%s\n' "$changed"
  fi
fi
echo "run=$run" >> "${GITHUB_OUTPUT:-/dev/stdout}"

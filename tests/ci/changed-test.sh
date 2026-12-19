#!/usr/bin/env bash
# Tests of changed.sh and result.sh in a small repository of their own. Run by policy.sh.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
failed=0
check() { # check <name> <expected> <actual>
  if [ "$2" != "$3" ]; then
    echo "FAIL: $1: expected [$2], got [$3]"
    failed=1
  fi
}

cd "$dir"
git init -q -b main .
git config user.name test
git config user.email test@example.invalid
git config commit.gpgsign false
git config core.autocrlf false
git config merge.directoryRenames false
mkdir -p .github/workflows crates/app/src crates/other docs
cat > .github/workflows/area.yml <<'Y'
on:
  push:
    branches: [main]
    paths:
      - 'crates/app/**'
      - "Cargo.lock"   # a comment
      # a line of its own
      - .github/workflows/area.yml
  pull_request:
jobs:
  x:
    steps:
      - 'docs/**'
Y
printf 'on:\n  pull_request:\n' > .github/workflows/nolist.yml
printf "on:\n  push:\n    paths:\n      - 'crates/**'\n      - '!crates/app/**'\n" > .github/workflows/excluding.yml
echo a > crates/app/src/a.rs
echo a > crates/other/a.rs
echo a > docs/a.md
echo a > Cargo.lock
git add -A
git commit -q -m base

# merge <branch> <command>: a branch with one change, merged as GitHub merges a pull request,
# while main went on with a change of the area that is not part of the pull request.
merge() {
  git checkout -q -B "$1" main
  eval "$2"
  git add -A
  git commit -q -m change
  git checkout -q -B "main-$1" main
  echo "$1" >> crates/app/src/main-only.rs
  git add -A
  git commit -q -m 'main goes on'
  git merge -q --no-ff -m merge "$1"
}
answer() { # answer <event> <workflow>
  local out
  if out="$(GITHUB_EVENT_NAME="$1" GITHUB_OUTPUT='' bash "$here/changed.sh" ".github/workflows/$2.yml" 2>&1)"; then
    printf '%s\n' "$out" | sed -n 's/^run=//p'
  else
    echo error
  fi
}

merge docs 'echo b >> docs/a.md; echo b >> crates/other/a.rs'
check 'only other files' false "$(answer pull_request area)"
check 'a push always runs' true "$(answer push area)"
check 'a manual run always runs' true "$(answer workflow_dispatch area)"
check 'a workflow without a list' error "$(answer pull_request nolist)"
check 'a list with an excluding path' error "$(answer pull_request excluding)"
check 'a missing workflow' error "$(answer pull_request gone)"
merge deep 'mkdir -p crates/app/src/deep; echo b > crates/app/src/deep/b.rs'
check 'a file deep in a listed folder' true "$(answer pull_request area)"
merge lock 'echo b >> Cargo.lock'
check 'a listed file with a comment' true "$(answer pull_request area)"
merge workflow 'echo "# b" >> .github/workflows/area.yml'
check 'the workflow itself' true "$(answer pull_request area)"
merge gone 'git rm -q crates/app/src/a.rs'
check 'a deleted file' true "$(answer pull_request area)"
merge moved 'git mv crates/app/src/a.rs docs/a.rs'
check 'a file moved out of the area' true "$(answer pull_request area)"
git checkout -q docs
check 'not a merge commit' error "$(answer pull_request area)"

result() { if RUN="$1" RESULTS="$2" bash "$here/result.sh" > /dev/null 2>&1; then echo pass; else echo fail; fi; }
check 'everything succeeded' pass "$(result true 'success success success')"
check 'nothing to test' pass "$(result false 'success skipped skipped')"
check 'a failed job' fail "$(result true 'success failure success')"
check 'a cancelled job' fail "$(result true 'success success cancelled')"
check 'a skipped job with something to test' fail "$(result true 'success success skipped')"
check 'a failed gate' fail "$(result '' 'failure skipped skipped')"
check 'no answer from the gate' fail "$(result '' 'success skipped skipped')"
check 'a failure although nothing was to test' fail "$(result false 'success failure')"
check 'no results' fail "$(result true '')"
check 'only the gate' fail "$(result true success)"

[ "$failed" -eq 0 ] && echo "changed.sh and result.sh: all cases pass."
exit "$failed"

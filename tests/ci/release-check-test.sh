#!/usr/bin/env bash
# Tests of release-check.sh in small repositories of their own, with keys made here. Run by policy.sh.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
failed=0

export GIT_CONFIG_GLOBAL="$dir/gitconfig" GIT_CONFIG_NOSYSTEM=1
touch "$GIT_CONFIG_GLOBAL"
git config --global init.defaultBranch main
git config --global user.name test
git config --global user.email test@example.invalid
git config --global core.autocrlf false
git config --global gpg.format ssh
ssh-keygen -q -t ed25519 -N '' -C '' -f "$dir/owner"
ssh-keygen -q -t ed25519 -N '' -C '' -f "$dir/stranger"

# origin: where the tags are pushed. work: the checkout of the run.
git init -q "$dir/origin"
cd "$dir/origin"
mkdir -p .github/release-notes
printf '[workspace.package]\nversion = "0.2.0"\n' > Cargo.toml
echo notes > .github/release-notes/0.2.0.md
echo "test@example.invalid namespaces=\"git\" $(cut -d' ' -f1,2 "$dir/owner.pub")" > .github/allowed_signers
git add . && git commit -q -m one
first="$(git rev-parse HEAD)"
git commit -q --allow-empty -m two
head="$(git rev-parse HEAD)"

sign() { git -c user.signingkey="$dir/$1.pub" tag -f -s -m release "$2" "$3" > /dev/null; }

# run <name> <accepted|refused> <text in the output> [commit of the run]
# Like the job: a fresh checkout with the commit, not the tag object, under the name of the tag.
run() {
  local sha="${4:-$head}" status=accepted text
  rm -rf "$dir/work"
  git clone -q --no-tags "$dir/origin" "$dir/work"
  git -C "$dir/work" checkout -q "$sha"
  git -C "$dir/work" tag v0.2.0 "$sha"
  text="$(cd "$dir/work" && EVENT=push REF_TYPE=tag TAG=v0.2.0 SHA="$sha" GITHUB_OUTPUT="$dir/out" bash "$here/release-check.sh" 2>&1)" || status=refused
  if [ "$status" != "$2" ] || [[ "$text" != *"$3"* ]]; then
    echo "FAIL: $1: $status, expected $2 with [$3]. Output: $text"
    failed=1
  fi
}

sign owner v0.2.0 HEAD
run "signed by the project's key" accepted ""

git tag -f v0.2.0 HEAD > /dev/null
run "a lightweight tag" refused "not an annotated tag"

git tag -f -a -m release v0.2.0 HEAD > /dev/null
run "an annotated tag without a signature" refused "not signed by a key"

sign stranger v0.2.0 HEAD
run "signed by another key" refused "not signed by a key"

# A good signature of another release, put under the new name.
sign owner v0.1.0 HEAD
git update-ref refs/tags/v0.2.0 "$(git rev-parse refs/tags/v0.1.0)"
run "a signed tag under another name" refused "signed under another name"

sign owner v0.2.0 "$first"
run "the tag was moved after the run started" refused "does not point to the commit"

# A key that is no longer in the file on main.
sign owner v0.2.0 "$head"
echo "test@example.invalid namespaces=\"git\" $(cut -d' ' -f1,2 "$dir/stranger.pub")" > .github/allowed_signers
git commit -q -a -m "another key"
run "a key that was removed from main" refused "not signed by a key"

git rm -q .github/allowed_signers && git commit -q -m "no keys"
run "no list of keys on main" refused "no .github/allowed_signers"

git checkout -q -b side "$first" && git commit -q --allow-empty -m side
sign owner v0.2.0 side
side="$(git rev-parse side)"
git checkout -q main
run "a commit that is not on main" refused "is not on main" "$side"

[ "$failed" -eq 0 ] && echo "release-check.sh: signed tags only."
exit "$failed"

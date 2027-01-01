#!/usr/bin/env bash
# release-rust.yml, job `check` (plan 6.4): decides what this run is and may do.
#
#   push of a tag   the tag is vX.Y.Z (release), vX.Y.Z-beta.N or vX.Y.Z-rc.N (pre-release),
#                   it equals the workspace version of Cargo.toml, the tagged commit is on main
#                   (needs a checkout with fetch-depth: 0), and the tag is signed by a key of
#                   .github/allowed_signers on main
#   workflow_dispatch  read-only dry run of the workspace version: nothing is attested,
#                   signed or published
#
# Environment: EVENT, REF_TYPE, TAG (github.ref_name), SHA, SIGNPATH_ORG_SET ("true"/"false").
# Step outputs (GITHUB_OUTPUT):
#   version         X.Y.Z or X.Y.Z-beta.N / X.Y.Z-rc.N (no "v")
#   core            X.Y.Z
#   release         true for a tag push (attest + publish), false for the dry run
#   prerelease      true for -beta.N / -rc.N tags
#   sign            true only for a full release tag with vars.SIGNPATH_ORGANIZATION_ID set
#   macos_optional  true only for pre-release tags: a macOS failure then leaves the dmg out
#                   of the pre-release instead of blocking it
#   epoch           commit time of SHA (SOURCE_DATE_EPOCH)
set -euo pipefail

event="${EVENT:?EVENT is required}"
sha="${SHA:?SHA is required}"
org_set="${SIGNPATH_ORG_SET:-false}"
out="${GITHUB_OUTPUT:-/dev/stdout}"

fail() {
  echo "::error title=Release check::$1"
  exit 1
}

# [workspace.package] version = "..." of the root Cargo.toml.
version="$(awk '
  /^\[/ { section = $0; next }
  section == "[workspace.package]" && $1 == "version" {
    line = $0
    sub(/^[^"]*"/, "", line)
    sub(/".*$/, "", line)
    print line
    exit
  }' Cargo.toml)"
[ -n "$version" ] || fail "No version in [workspace.package] of Cargo.toml."
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-(beta|rc)\.[0-9]+)?$'; then
  fail "The workspace version '$version' is not X.Y.Z, X.Y.Z-beta.N or X.Y.Z-rc.N."
fi
# release-notes.sh puts this file into the notes of the release.
[ -s ".github/release-notes/$version.md" ] || fail "There is no .github/release-notes/$version.md (see .github/release-notes-template.md)."
core="${version%%-*}"
prerelease=false
case "$version" in *-*) prerelease=true ;; esac

release=false
sign=false
macos_optional=false
case "$event" in
  push)
    [ "${REF_TYPE:-}" = tag ] || fail "A release starts from a tag, not from a ${REF_TYPE:-unknown} push."
    tag="${TAG:?TAG is required}"
    if ! printf '%s' "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-(beta|rc)\.[0-9]+)?$'; then
      fail "The tag '$tag' is not vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-rc.N."
    fi
    [ "$tag" = "v$version" ] || fail "The tag '$tag' does not equal the workspace version '$version' (Cargo.toml)."
    git rev-parse --verify --quiet refs/remotes/origin/main >/dev/null \
      || fail "origin/main is not in the checkout (fetch-depth: 0 is required)."
    git merge-base --is-ancestor "$sha" refs/remotes/origin/main \
      || fail "The tagged commit $sha is not on main."

    # The signature. Without it, a stolen token that can write could start a release from any
    # commit of main. The tag is fetched again, because actions/checkout stores the commit in
    # its place. The keys come from main, so a key that was removed no longer counts.
    git fetch --quiet --force --no-tags origin "refs/tags/$tag:refs/tags/$tag" \
      || fail "The tag '$tag' could not be fetched."
    [ "$(git cat-file -t "refs/tags/$tag")" = tag ] \
      || fail "The tag '$tag' is not an annotated tag, so it has no signature (git tag -s)."
    # A signature also covers the name and the commit in the tag: a signed tag of an older
    # release must not pass under a new name.
    [ "$(git cat-file tag "refs/tags/$tag" | sed -n '1,/^$/s/^tag //p')" = "$tag" ] \
      || fail "The tag '$tag' was signed under another name."
    [ "$(git rev-parse "refs/tags/$tag^{commit}")" = "$sha" ] \
      || fail "The tag '$tag' does not point to the commit of this run, $sha."
    signers="$(mktemp)"
    # Not `git show main:path`: Git Bash on Windows takes that for a list of paths.
    keys="$(git ls-tree refs/remotes/origin/main .github/allowed_signers | cut -f1 | cut -d" " -f3)"
    [ -n "$keys" ] || fail "There is no .github/allowed_signers on main."
    git cat-file blob "$keys" > "$signers"
    git -c gpg.ssh.allowedSignersFile="$signers" verify-tag "refs/tags/$tag" \
      || fail "The tag '$tag' is not signed by a key of .github/allowed_signers."
    rm -f "$signers"
    release=true
    if [ "$prerelease" = true ]; then
      macos_optional=true
    elif [ "$org_set" = true ]; then
      sign=true
    else
      echo "::warning title=Release check::Full release $tag without vars.SIGNPATH_ORGANIZATION_ID: the Windows file is published UNSIGNED."
    fi
    ;;
  workflow_dispatch)
    echo "::notice title=Release check::Dry run of $version: build, test, SBOM and checksums as workflow artifacts; nothing is attested, signed or published."
    ;;
  *) fail "Unexpected event '$event'." ;;
esac

epoch="$(git log -1 --format=%ct "$sha")"
[ -n "$epoch" ] || fail "No commit time for $sha."

{
  echo "version=$version"
  echo "core=$core"
  echo "release=$release"
  echo "prerelease=$prerelease"
  echo "sign=$sign"
  echo "macos_optional=$macos_optional"
  echo "epoch=$epoch"
} >> "$out"
echo "::notice title=Release check::version=$version release=$release prerelease=$prerelease sign=$sign macos_optional=$macos_optional epoch=$epoch"

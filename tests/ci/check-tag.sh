#!/usr/bin/env bash
# release-rust.yml, job `check` (M0 stub): the tag must be a version this project releases.
#   vX.Y.Z          release
#   vX.Y.Z-beta.N   public pre-release (owner decision 2026-12-07)
#   vX.Y.Z-rc.N     rehearsal
# M9 adds: the tag equals the workspace version, and the commit is on main.
set -euo pipefail

tag="${TAG:?TAG is required}"

if ! printf '%s' "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-(beta|rc)\.[0-9]+)?$'; then
  echo "::error title=Release tag::The tag is not vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-rc.N."
  exit 1
fi
echo "::notice title=Release (Rust)::Tag accepted. The release jobs arrive with milestone M9; nothing is built or published by this workflow yet."

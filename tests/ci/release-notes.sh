#!/usr/bin/env bash
# release-rust.yml, job `publish` (plan 6.4): the top of the release notes, with the hand-written
# part of this version from .github/release-notes/<version>.md. GitHub's generated notes (list of
# changes) are appended after it by `gh release create --generate-notes`.
#
#   VERSION SIGNED (true/false) MACOS (true/false) PRERELEASE (true/false) REPO TAG
#   bash tests/ci/release-notes.sh > notes.md
set -euo pipefail

version="${VERSION:?}"; signed="${SIGNED:?}"; macos="${MACOS:?}"; prerelease="${PRERELEASE:?}"
repo="${REPO:?}"; tag="${TAG:?}"
policy="https://github.com/$repo/blob/$tag/CODE_SIGNING.md"

if [ "$signed" != true ]; then
  cat <<NOTES
> [!WARNING]
> **The Windows file of this release is not code-signed yet.** Windows SmartScreen shows
> "Windows protected your PC" (choose "More info", then "Run anyway"), and on a PC with
> **Smart App Control** turned on Windows blocks it completely: Smart App Control only runs
> signed programs and has no "run anyway". Signing through SignPath Foundation is in progress;
> see the [Code signing policy]($policy).

NOTES
fi
if [ "$prerelease" = true ]; then
  cat <<NOTES
This is a **pre-release** ($version): a public test build of the Rust version of Pulso.

NOTES
fi
own="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/.github/release-notes/$version.md"
if [ -f "$own" ]; then
  cat "$own"
  echo
else
  echo "::warning title=Release notes::There is no .github/release-notes/$version.md." >&2
fi
cat <<NOTES
## Download

- Windows 10/11 (x64): \`Pulso-$version-Windows-Setup.exe\`. One file: it installs Pulso,
  and Pulso uninstalls itself from Windows Settings > Apps.
NOTES
if [ "$macos" = true ]; then
  cat <<NOTES
- macOS 12 or newer (Apple silicon and Intel): \`Pulso-$version-macOS.dmg\`. The app has no
  Apple Developer ID: the first time, open it with "Open Anyway" (see \`How-to-open.txt\`
  inside the dmg).
NOTES
else
  cat <<NOTES
- macOS: not included in this release yet.
NOTES
fi
cat <<NOTES

## Check your download

- \`SHA256SUMS.txt\`: SHA-256 of every file.
- Provenance (SLSA) and SBOM attestations signed by GitHub, also saved as
  \`Pulso-$version.sigstore.json\` (provenance) and \`Pulso-$version-Windows.spdx.sigstore.json\` (SBOM):
  \`gh attestation verify <file> --repo $repo\`
  (or with the saved bundle: \`gh attestation verify <file> --repo $repo --bundle Pulso-$version.sigstore.json\`).
- \`Pulso-$version.intoto.jsonl\`: the same SLSA provenance bundle as JSON Lines, for SLSA tooling;
  \`--bundle\` accepts it too.
- SBOMs (SPDX): \`Pulso-$version-Windows.spdx.json\`$( [ "$macos" = true ] && printf ', `Pulso-%s-macOS.spdx.json`' "$version" ), generated from the
  dependency list embedded in each binary.
NOTES
if [ "$signed" = true ]; then
  cat <<NOTES
- The Windows file is signed by SignPath Foundation; see the [Code signing policy]($policy).
NOTES
fi

<!--
Reference text for the hand-written sections of the release notes (What's new, Known limits).
Copy the sections below to .github/release-notes/<version>.md (0.1.0-beta.4.md, for example) in the
pull request that sets the version. tests/ci/release-notes.sh, in the publish job of
release-rust.yml, puts that file between the parts it writes itself (the not-signed warning, the
pre-release line, Download and Check your download), and GitHub's list of changes comes last. Do
not repeat those parts.
-->

## How to update

Open the new Setup file. It replaces the installed Pulso and keeps your settings.

## What's new

- ...

## Known limits

- ...
<!--
For any release tagged while tools/platform-tools.json has no "sha256" for windows and macos,
add this line:
- Pulso cannot download the Android tools in this build; use "Use Android tools from a folder..."
  in the window's Advanced section.
-->

Pulso has no update check. To hear about new versions, watch this repository's releases
(**Watch > Custom > Releases**).

Privacy: Pulso's only network transfer is the download of Google's Android platform-tools from
`dl.google.com`, after you agree; see the
[privacy statement](https://github.com/pulso-stack/pulse/blob/main/CODE_SIGNING.md#privacy).

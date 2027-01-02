# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

**Status.** Pulso is applying to SignPath Foundation. The test versions `0.1.0-beta.N` are
**not signed**, and their release notes say so at the top. The first signed release will be
`0.1.0`; every later full release (`vX.Y.Z` without a suffix) will be signed too.

## What is signed

Exactly one file per release: **`Pulso-X.Y.Z-Windows-Setup.exe`**.

- It is a single Windows executable. The same file is the installer, the application and the
  uninstaller; it contains no other program or library files and extracts none.
- It is built from the source code in this repository by the workflow
  [`.github/workflows/release-rust.yml`](.github/workflows/release-rust.yml), on GitHub-hosted
  runners, only from a version tag `vX.Y.Z` that points to a commit on `main` and is signed with
  the project's key. Pre-release tags (`-beta.N`, `-rc.N`) are never submitted for signing.
- The file sent to SignPath is the workflow's own build artifact. No file built on a developer's
  computer is ever signed.
- Product name (`Pulso`) and product version (the tag) are set in the file's metadata and
  enforced by the SignPath artifact configuration.
- Every signing request is approved manually by an approver (see Roles) after checking that it
  comes from the expected tag.
- Each release also carries `SHA256SUMS.txt`, an SBOM and a build provenance attestation; see
  [SECURITY.md](SECURITY.md#verifying-a-download) for how to verify them.

**Not signed with this certificate:**

- The macOS download (`Pulso-X.Y.Z-macOS.dmg`, planned). It will have an ad-hoc signature only
  and will not be notarized by Apple.
- Google's Android platform-tools (`adb`). Pulso does not contain or redistribute them. When
  needed, they are downloaded from Google (see Privacy) and carry Google's own signature.
- The scripts of the older PowerShell / Perl version in `windows/` and `macos/`.

## Roles

Pulso is a single-maintainer project. All roles are held by the same person, the owner of this
repository:

- **Committers and reviewers** (authors: may change the source code without further review;
  reviewers: review every change proposed by anyone else, for example pull requests):
  [@pulso-stack](https://github.com/pulso-stack)
- **Approvers** (approve each signing request):
  [@pulso-stack](https://github.com/pulso-stack)

Multi-factor authentication is enabled for this account on GitHub, and will be enabled on
SignPath when the account is created, before the first signed release. Changes from other
contributors reach `main` only through pull requests reviewed by the maintainer. The `main` branch
is protected by a repository ruleset (no direct pushes, no force pushes, no deletion), and the
`v*` release tags by another (they cannot be moved, force-pushed or deleted). Build scripts and
workflow files are part of the source code and are reviewed in the same way. If more maintainers
join, this section will list them and their roles.

<!--
Maintainer note: GitHub MFA on pulso-stack confirmed by the owner and the `protect-main` /
`protect-release-tags` rulesets checked on 2026-12-09. Change the SignPath sentence to the present
tense only when the SignPath account exists and has MFA on.
-->

## Privacy

This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it.

In detail:

- Pulso has no account, and Pulso's own code contains no telemetry, no crash reporting and no
  update check.
- The dashboard is served only on this computer (`127.0.0.1` / `[::1]`, name `localhost`). The
  phone reaches it through the USB cable (`adb reverse`), not through the network. The page shows
  the computer's name, clock, CPU, memory, GPU, network speed and disk usage; these values never
  leave the computer and the phone connected to it. The optional **Top processes** card, off by
  default, adds the names of the five programs that use the most processor time and memory: the
  name only, no path, command line or window title. Pulso asks Windows for its list of processes
  and opens none of them; while the card is off, it does not ask.
- **AI coding tools (optional, each switch off by default).** If the user turns them on, the
  page also shows whether Claude Code, Codex or Kiro is working, waiting for the user or done,
  the credits Kiro reported for the latest turn, and how
  much of the plan limits of Claude Code and Codex is used. Pulso reads this only from what those
  tools write or pass to it on this computer and makes no network request for it. For each session
  it keeps the session's id or a part of it (a random identifier), its state and when that began;
  for the limits, the usage percentages with their reset times and the model name. No prompt,
  answer, tool input, file name or folder name is kept or shown. To tell a turn that ends with
  a question from a finished one, Pulso looks at whether the last paragraph of the tool's last
  answer asks a question and keeps only the resulting state. The page shows the first 8
  characters of the session id to tell sessions apart. The README has the details under
  [AI coding agents](README.md#ai-coding-agents-optional).
- **Pulso's own code uses the network for two things only, each after the user agreed: a download
  and, if the user turns it on, the weather.** The download: Pulso needs Google's Android
  platform-tools (`adb`) to talk to the phone. If no usable copy is already on the computer,
  Pulso asks first (the install dialog and the **Get started** screen name Google's terms and
  link to them), and only after the user agrees it downloads the official archive from
  **`dl.google.com`** over HTTPS. Redirects to other hosts are refused, and the file is checked
  against a size and a SHA-256 value fixed in Pulso's source code before anything is extracted.
  The request is an ordinary file download: Pulso sends no identifier and no data about the user,
  the computer or the phone. Google's server sees what any download shows (IP address and time);
  Google's handling of that is described in the
  [Google Privacy Policy](https://policies.google.com/privacy). The user can instead choose
  **Use Android tools from a folder...** and point Pulso to an existing copy; then nothing
  is downloaded.
- **Weather (optional, off by default).** If the user turns it on and picks a city in the Pulso
  window, Pulso asks [Open-Meteo](https://open-meteo.com) over HTTPS for the weather of that city:
  `api.open-meteo.com` every 30 minutes, with the coordinates of the city rounded to about one
  kilometre, and `geocoding-api.open-meteo.com` when the user searches, with the text of the
  search. Redirects are refused. Pulso sends no identifier, no data about the computer or the
  phone, and never the user's own location, which it does not know. Open-Meteo sees the IP
  address and the time as well. It says that it uses them for technical reasons only, shares
  them with nobody and deletes its logs after 90 days ([terms](https://open-meteo.com/en/terms)).
  The phone asks nothing; it gets the result from the computer. While the weather is off, or
  has no city, Pulso makes no such request.
- Links in the app (this page, Google's terms, the help page, the Releases page and, when the
  WebView2 runtime is missing, Microsoft's download page for it) open in the user's browser only
  when clicked.
- **Components Pulso uses but did not write.** The window is drawn by the Microsoft Edge WebView2
  runtime, which comes with Windows 11 and current Windows 10; the phone is driven by Google's `adb`, which Pulso starts.
  Pulso does not ask either of them to contact any server, and the window loads only pages built
  into the program. Pulso also starts WebView2 with its own background traffic switched off
  (SmartScreen, component updates, domain reliability reports and pings), because a first
  measurement showed the runtime opening an HTTPS connection to Microsoft while the window was
  open. Their own behaviour is described by their vendors: the
  [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement) and the
  [Google Privacy Policy](https://policies.google.com/privacy). When Pulso checks the digital
  signature of NVIDIA's `nvidia-smi` before running it, it tells Windows to use only cached
  revocation data, so that check does not go to the network either. A measurement of these
  components on a clean machine is planned before `0.1.0`; its result will be written here.

## What Pulso changes, and uninstalling

Installing needs no administrator rights and changes only the current user's profile. The
install dialog says what will be done before it does it:

- copies the program to `%LOCALAPPDATA%\Programs\Pulso\`;
- adds a Start Menu shortcut and an entry under "Installed apps";
- if "Start Pulso when I sign in" is ticked (the default), adds one start-up entry for the
  current user;
- keeps settings in `%APPDATA%\Pulso\`, and logs, the phone journal and the downloaded Android
  tools in `%LOCALAPPDATA%\Pulso\`; the window's WebView2 profile is in
  `%LOCALAPPDATA%\io.github.pulso-stack.pulso\`.

While it runs, Pulso changes these things on the connected phone and puts them back when it quits:

- a USB port forwarding for the dashboard (`adb reverse`);
- the phone's stay-awake setting, if "Keep the phone screen on while plugged in" is on;
- the phone's two rotation settings, if "Keep the phone in landscape" is on (off by default).

It also opens one browser tab on the phone, which is not undone.
The README lists the details under
[What Pulso changes on your phone](README.md#what-pulso-changes-on-your-phone-and-how-it-is-undone).

Pulso changes a file of another program only if the user asks for it. The optional
**AI coding tools** switches for Claude Code are off by default, and the window says what will
be changed next to each **Allow and turn on** button. Pressing one adds Pulso's own entries to
Claude Code's user settings file (`.claude/settings.json` in the user's folder, and the same file
in each running WSL distribution where Claude Code is). For the waiting
status these are hook entries that run `pulso.exe --ai-hook`, which records the state and exits.
For the usage limits Pulso becomes the status line command; a status line the user already has
keeps working, because Pulso passes its input on to it. The user's entries and every other
setting stay as they are, and Pulso keeps a copy of the file as it was in its own data folder
(`%LOCALAPPDATA%\Pulso\`), removed when Pulso is uninstalled. **Turn off** removes only Pulso's
entries and puts the user's status line back. The two switches for Codex only read Codex's log
files and change no file of Codex. Kiro has its own switch to read recent session logs on
the host and in running WSL distributions. Pulso leaves Kiro's files unchanged.

**To uninstall on Windows:** open **Settings > Apps > Installed apps**, find **Pulso**, choose
**Uninstall** and confirm (or use **Help > Uninstall Pulso** in the Pulso window). Pulso quits,
puts the phone's setting back if the phone is connected, and removes the program, the shortcut,
the start-up entry, its settings, its logs and the Android tools it downloaded from the computer.
If the user turned on the Claude Code switches, it also removes its entries from Claude Code's
settings file and puts the user's status line back; if that file cannot be changed, the final
message says so.
If the phone is not connected, Pulso asks the user to plug it in or to continue anyway; in the
second case the user turns off **Stay awake** in the phone's Developer options and, if the
landscape option was used, turns auto-rotate back on.

**To uninstall on macOS** (when the macOS app is released): in Pulso choose
**Help > Uninstall Pulso**, confirm, then move **Pulso** from Applications to the Trash. This
also removes Pulso's entries from Claude Code's settings file. If the app was already moved to
the Trash, the [README](README.md#uninstall) lists what to delete by hand.

## Reporting a problem

- A security problem in Pulso: see [SECURITY.md](SECURITY.md).
- A signed file that you believe violates SignPath Foundation's conditions: tell the maintainer
  through the channel in [SECURITY.md](SECURITY.md), or report it to SignPath at
  `support@signpath.io` as described in their [terms](https://signpath.org/terms).

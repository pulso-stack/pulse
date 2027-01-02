<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-horizontal-dark.svg">
    <img src="assets/brand/logo-horizontal.svg" alt="Pulso" width="360">
  </picture>
</p>

[![CI](https://github.com/pulso-stack/pulse/actions/workflows/rust-core.yml/badge.svg)](https://github.com/pulso-stack/pulse/actions/workflows/rust-core.yml) [![CodeQL](https://github.com/pulso-stack/pulse/actions/workflows/codeql.yml/badge.svg)](https://github.com/pulso-stack/pulse/actions/workflows/codeql.yml) [![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/pulso-stack/pulse/badge)](https://scorecard.dev/viewer/?uri=github.com/pulso-stack/pulse) [![OpenSSF Best Practices](https://www.bestpractices.dev/projects/17850/badge)](https://www.bestpractices.dev/projects/17850) [![MIT License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

Turn an old Android phone into a live monitor for your computer. Plug the phone in with a USB
cable and it shows your PC's clock, CPU, memory, GPU, network and disks, updated every second.
No Wi-Fi, no account, and your computer's data stays on your computer and the phone.

<p align="center">
  <img src="assets/screenshots/dashboard.png" alt="The Pulso dashboard on a phone: clock, CPU, memory, GPU, network, disks, and a card where Claude Code waits for an answer, Codex is working, and the 5-hour and weekly limits of both are shown" width="720">
</p>

<p align="center"><sub>The dashboard as the phone shows it (example data). The <a href="#ai-coding-agents-optional">AI agents card</a> is optional and off until you turn it on.</sub></p>

## Download

**[Download Pulso from the Releases page](https://github.com/pulso-stack/pulse/releases/latest)**
and pick the file for your computer. No terminal needed. Test versions (`-beta`) are also listed
on [all releases](https://github.com/pulso-stack/pulse/releases).

> [!WARNING]
> **Test versions `0.1.0-beta.N` are not digitally signed.** The first signed version will be
> `0.1.0` (see the [Code signing policy](CODE_SIGNING.md)). Until then, on Windows:
> - If your PC has **Smart App Control** turned on, Windows blocks Pulso and offers no way to
>   continue. Wait for the signed `0.1.0`, or use the older script version described in
>   [For developers](#the-older-powershell--perl-version).
> - Otherwise you may see **"Windows protected your PC"** (SmartScreen). Click **More info** and
>   then **Run anyway**, but only if the file came from this repository's Releases page and its
>   checksum matches (see [Is this download legit?](#is-this-download-legit)).

### Windows

Needs Windows 10 (22H2) or Windows 11. No administrator rights.

1. Download **`Pulso-X.Y.Z-Windows-Setup.exe`** and open it.
2. Pulso asks **"Install Pulso on this PC?"** and says what it will do: install for your user
   only, start when you sign in (you can untick this), keep your phone screen on while it is
   plugged in, and, if needed, download Google's Android connection tools (about 8 MB). Press
   **Install**.
3. The Pulso window opens with a short checklist. Pulso lives next to the clock afterwards (the
   icon may be hidden behind the small `^` arrow). Right-click it for **Open Pulso**,
   **Show on phone**, **Preview on this PC**, **Start when I sign in** and **Quit Pulso**.

<p align="center">
  <img src="assets/screenshots/window.png" alt="The Pulso window with the setup checklist done and the dashboard showing on the phone" width="320">
</p>

There is one file: the same `Setup.exe` is the installer, the app and the uninstaller.

### macOS

Not available yet in the `0.1.0-beta` versions: the macOS app is planned and will be a
`Pulso-X.Y.Z-macOS.dmg` on the same Releases page. It will not be notarized by Apple, so macOS
will ask you to allow it once in **System Settings > Privacy & Security > Open Anyway**. Until
then, Mac users can run the [older Perl version](#the-older-powershell--perl-version).

### On the phone (Android)

1. Turn on **Developer options**: open **Settings > About phone** and tap **Build number**
   seven times (Xiaomi: **MIUI version**).
2. In **Developer options**, turn on **USB debugging**.
3. Plug the phone into the computer with a USB **data** cable (charge-only cables do not work).
4. Unlock the phone. It asks **"Allow USB debugging?"**. Tick "Always allow from this computer"
   and tap **Allow**.

The dashboard opens by itself in a browser on the phone. Tap the screen once for full screen.
A tap also shows a round button in the corner for a few seconds: it turns the page between upright
and landscape, also on a phone that does not turn by itself.
If no browser opens, the Pulso window says what to do.

## Code signing policy

Windows releases from `0.1.0` on will be signed through the free code signing program of
[SignPath Foundation](https://signpath.org). Exactly one file is signed per release, the
`Setup.exe`, and only when it was built by this repository's release workflow from a version
tag. Pulso has a single maintainer, who writes, reviews and approves every release. Read the
full [Code signing policy](CODE_SIGNING.md), including what is not signed and the privacy
statement.

## What Pulso changes on your phone, and how it is undone

Pulso changes at most four things on the phone. It writes down the first three before making them
and puts them back when you quit Pulso, when you uninstall it, and when it starts again after a
crash.

| Change | Why | How it is undone |
|---|---|---|
| A USB port forwarding (`adb reverse`) so that the phone's `localhost` reaches the PC | The dashboard travels over the cable, not over Wi-Fi | Removed when Pulso quits, and by itself when the cable is unplugged. A forwarding made by another tool is left alone. |
| "Stay awake while charging over USB", only if **Keep the phone screen on while plugged in** is on (the default) | The screen does not turn off while the dashboard shows | The original setting is put back when Pulso quits, but only if nobody changed it in the meantime. If the phone is not plugged in at that moment, Pulso does it the next time that phone is connected (for up to 30 days). |
| The screen rotation: auto-rotate off and the screen turned to landscape, only if **Keep the phone in landscape** is on (off by default) | The dashboard stays in landscape while the phone lies flat or stands on its side, also on a phone whose rotation sensor does not work | The two original settings are put back when Pulso quits and when you turn the option off, each one only if nobody changed it in the meantime. If the phone is not plugged in at that moment, Pulso does it the next time that phone is connected (for up to 30 days). |
| One browser tab with the dashboard | To show it | Not undone (a tab is harmless). Close it like any tab. |

If you want Pulso to leave the phone as it is when it quits, turn on **Leave the phone as it is
when Pulso quits** in the window's Advanced section.

To turn "Stay awake" off by hand (for example after the older script version): on the phone open
**Developer options** and turn off **Stay awake**.

To undo the landscape lock by hand: turn auto-rotate on in the phone's quick settings; the phone
then turns with its sensor again. Over adb, `adb shell settings put system user_rotation 0` turns
the screen upright and `adb shell settings put system accelerometer_rotation 1` turns auto-rotate
on. While the option is on, the whole phone stays in landscape, not only the dashboard. A phone
that is unplugged while the option is on stays in landscape until Pulso puts it back or you turn
auto-rotate on yourself. A phone you already hold in the other landscape (auto-rotate off) is
left on that side. With **Leave the phone as it is when Pulso quits** on, the rotation is left
as it is too.

## Updates

Pulso does not check for updates and never contacts any server for that. To hear about new
versions, watch the [Releases page](https://github.com/pulso-stack/pulse/releases) (on GitHub:
**Watch > Custom > Releases**). To update, download the new `Setup.exe` and open it: it replaces
the installed version.

## Uninstall

**Windows:** open **Settings > Apps > Installed apps**, find **Pulso**, choose **Uninstall** and
confirm (or, in the Pulso window, **Help > Uninstall Pulso**). Pulso quits, puts the phone's screen setting back if the phone is plugged in, and
removes the program, its Start Menu shortcut, its start-up entry, its settings and logs and the
Android tools it downloaded. If the phone is not plugged in, Pulso asks you to plug it in or to
continue anyway; in that case turn off **Stay awake** in the phone's Developer options yourself
and, if you used **Keep the phone in landscape**, turn auto-rotate back on.

**macOS:** planned with the macOS app (**Help > Uninstall Pulso**). If the app was moved to the
Trash first, delete `~/Library/Application Support/Pulso`, `~/Library/Logs/Pulso` and
`~/Library/LaunchAgents/io.github.pulso-stack.pulso.plist` by hand; if the Claude Code switches
were on, also remove the entries that run `pulso` from `~/.claude/settings.json`.

## Privacy

Pulso has no account, no telemetry, no crash reporting and no update check. The dashboard is
served only on this computer (`localhost`) and reaches the phone through the USB cable. **Pulso
uses the internet for two things only, and only after you agree.** The first is a download: if Google's Android platform-tools (`adb`) are not already
on the computer, and only after you agree (by pressing **Install** or **Get started**), it
downloads them from `dl.google.com` and checks them against a SHA-256 value fixed in Pulso's
source code. Pulso sends nothing about you, your computer or your phone with that request; Google
sees what any download shows (IP address and time), as described in the
[Google Privacy Policy](https://policies.google.com/privacy). You can avoid the download by
choosing **Use Android tools from a folder...** instead. The second is the weather,
which is off until you turn it on: then this PC asks [Open-Meteo](https://open-meteo.com) for the city
you chose every 30 minutes. Open-Meteo sees that city and your IP address. Links in the app (Google's terms, the
Releases page, this page) open in your browser only when you click them. The optional
[AI coding agents](#ai-coding-agents-optional) card keeps only each session's state and time and the
plan usage percentages, on this computer, and sends nothing anywhere. Details:
[CODE_SIGNING.md, Privacy](CODE_SIGNING.md#privacy).

## Is this download legit?

Every release is built only by GitHub Actions, from a version tag, in this repository. Each
release comes with:

- **`SHA256SUMS.txt`**: compare it with `Get-FileHash <file>` (Windows) or
  `shasum -a 256 <file>` (macOS).
- **A provenance attestation (SLSA)** signed through GitHub, which proves the file was built by
  this repository's release workflow: `gh attestation verify <file> --repo pulso-stack/pulse`.
- **An SBOM** (SPDX) listing every component compiled into the program.
- From `0.1.0` on, **a digital signature on the Windows file** (see the
  [Code signing policy](#code-signing-policy)).

Step-by-step verification: [SECURITY.md](SECURITY.md#verifying-a-download).

## What it shows

- Clock and date (in the phone's language)
- CPU (total and per core)
- Memory
- GPU (usage, memory and temperature)
- Network (download/upload)
- Disks (usage and free space)
- Computer name and uptime
- Optional: sessions in Claude Code, Codex and Kiro, credits for Kiro's latest reported turn,
  and the 5-hour and weekly limits of Claude Code and Codex (see
  [AI coding agents](#ai-coding-agents-optional))

Each card has a small chart of the last 60 seconds. On Windows, the GPU temperature, name and
total memory come from NVIDIA's `nvidia-smi` when an NVIDIA driver is installed. Without it, the
GPU card shows usage and memory in use only; the GPU name and total memory for other GPUs are
planned.

**Themes.** In the Pulso window, open **Themes** and choose Classic (the original look),
Aurora, Órbita, Serra, Terminal, Blocos, Blueprint, Swiss Transit, Hi-Fi or Riso. The window and
dashboard share your choice. In the last four the CPU card has its own kind of chart (a measured
line, bars, a needle meter or columns of dots), and Memory and GPU show a bar of the use right now.
The dashboard changes on its next update, and Pulso remembers the theme after you quit.
Use **Preview on this PC** to try a theme without a phone.

**You choose the cards.** Open the Pulso window and look under **Dashboard cards**. Each card
(Clock, AI agents, CPU, Memory, GPU, Network, Top processes, Disks, Weather) has a switch, and all of
them but Top processes and Weather are on at first. Turn a card off and it disappears from the phone within two
seconds; the cards that are left share the screen. Turn it on to get it back. While a card is off,
Pulso does not send its data to the page (for the clock card, that is the computer name).

**You put them where you want.** The small picture of the phone in the same place shows every card as a
box. Drag a card to move it, and its borders or corners to change its size, as with a window. The other
cards make room and fill what is left empty, so nothing is ever covered. Each direction of the phone,
**On its side** and **Upright**, keeps its own arrangement, and **Automatic layout** goes back to the
one of Pulso. With the keyboard, go to a box: the arrow keys move it, and Shift with the arrow keys
changes its size. The Pulso window can be made larger for this. In a small box a card shows less: the
chart goes first, and the value always stays.

**Or only their order, in the automatic layout.** In the same list, hold a card and drag it up or down. With the
keyboard, go to the handle on its right and press the up or down arrow. The phone follows within two
seconds, Pulso remembers the order, and **Original order** puts it back. With the phone upright the
cards follow the list from top to bottom. On its side there is less height, and you choose the
shape of the clock and of the AI agents card with the two buttons beside each. **Tall** is a column at
the left or right edge, whichever is nearer to its place in the list. **Wide** goes across the screen,
in its place: from edge to edge at the top as the first of the list and at the bottom as the last, or
between the cards, where a tall card stays beside it.
Only in the original order is the wide AI agents card below the others.

**Weather with the clock.** Off at first. Open **Weather** in the Pulso window, search for your city
and choose it. The clock card then shows the temperature, the sky, and the highest and lowest
temperature of the day, in degrees Celsius, over a photo of the sky by day or by night. Turn off **Photo
of the sky behind the clock** to keep the look of the theme. In a wide clock you choose whether they are beside the date
or on the right. A small clock card shows less: the icon and the temperature stay longest. The PC asks
[Open-Meteo](https://open-meteo.com) every 30 minutes; the phone asks nothing. Without a new answer for
two hours the weather disappears until there is one. Weather data by
[Open-Meteo.com](https://open-meteo.com) ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)).

**Or in a card of its own.** With the weather on, turn on **Weather** under **Dashboard cards**: the card
shows the same over the photo, without the time. You move it and change its size like the
others, and the clock no longer shows the weather. The photos are inside Pulso, so the phone downloads
nothing; they are free of rights, and [this list](crates/pulso-core/sky/SOURCES.md) says where each one
comes from.

**Top processes** lists up to five programs that use the most processor time and memory, with all
processes of a program added up. It is off at first, because the names of your programs can then be
read by anyone who sees the phone. Only the name is shown: no path, no window title, no document.
Pulso asks Windows for its list of processes and opens none of them. While the card is off, it does
not ask. The memory is the part that belongs to the program alone, as in Task Manager.

## AI coding agents (optional)

The phone sits next to the keyboard, so it can tell you when Claude Code needs your answer while
its terminal is behind other windows. The card shows each recent session as **working**,
**waiting for you** or **done**, with how long, and turns amber while a session waits. Codex's
sessions can be shown the same way, with a switch of their own.

It is off until you turn it on in the Pulso window (**AI coding tools > Allow and turn on**).
This works only in the installed Pulso (on macOS: Pulso in an Applications folder), because the
entries hold the full path of the Pulso program; any other copy says why it does not change the
settings.
Pulso then adds its own hook entries to Claude Code's user settings (`.claude/settings.json` in
your user folder, or in `CLAUDE_CONFIG_DIR`), next to yours: `pulso.exe --ai-hook` for
`SessionStart`, `UserPromptSubmit`, `Notification` (permission prompts, questions, idle at the
prompt), `PostToolUse`, `PostToolUseFailure`, `Stop`, `Interrupt` and `SessionEnd`. Claude Code
versions that do not know an event skip that entry and keep the rest: `Interrupt` needs Claude
Code 2.1.335 or later, and older versions show a warning such as `Unknown hook event
"Interrupt" was ignored`, which is harmless (an interrupted tool still ends the turn).

- **Windows needs Git for Windows.** Claude Code runs hooks with Git Bash when Git for Windows
  is installed, and with PowerShell otherwise. Pulso's entries are written for bash, so without
  Git Bash Pulso does not turn them on and the window says why. Pulso looks for Git Bash where
  Claude Code does: `CLAUDE_CODE_GIT_BASH_PATH`, then `Git\bin\bash.exe` under Program Files,
  then beside the first `git.exe` on `PATH`. Set `CLAUDE_CODE_GIT_BASH_PATH` in the Windows user
  environment variables, not only in a terminal profile, or Pulso does not see it.
- **Claude Code in WSL.** Claude Code started inside a WSL distribution reads the settings of
  that distribution (`~/.claude/settings.json` of its default user), not the Windows ones. Pulso
  writes the same entries there, in every running distribution where Claude Code's folder
  exists, and names `pulso.exe` by its Linux path (`/mnt/c/...`): Claude Code there starts the
  Windows program through WSL's interop, so this needs no Git for Windows. Pulso looks only at
  running distributions, because opening one starts it; one that starts later shows up in the
  window within about 10 seconds, and **Update** adds the entries there. **Turn off** and
  uninstalling open the distributions Pulso wrote into, running or not. A `CLAUDE_CONFIG_DIR`
  set inside the distribution is not followed, and a distribution with interop turned off
  (`[interop] enabled = false` in `/etc/wsl.conf`) is refused. Its copies of the settings go to
  `%LOCALAPPDATA%\Pulso\wsl\<distribution>`.
- **What is kept:** for each session, one small file in `%LOCALAPPDATA%\Pulso\ai` with the state
  and when it began. The hook reads only the event name, the session id, the notification type,
  whether the event comes from a subagent and, when a turn ends, whether the last paragraph of
  Claude's last answer asks a question. It looks at that answer in memory and uses only the yes
  or no to choose the state.
  Your prompts, Claude's answers, tool input and folder names are never stored or shown. The
  page shows the first 8 characters of the session id to tell sessions apart.
- **How your settings file is changed:** your own entries, every other setting and the order of
  the keys stay as they are; indentation, line ends and a byte order mark are kept, and only the
  line layout of short lists may change. The file is replaced in one step. If Pulso cannot write
  the file back exactly apart from its own entries (duplicate keys, or values written as `1e3`
  or `\u00e9`), or the file is not valid JSON, Pulso leaves it alone and the window says why.
  Pulso keeps two copies in its data folder: the file as it was before Pulso's first change
  (`claude-settings.orig.json`, never overwritten) and before its latest change
  (`claude-settings.backup.json`).
- **If Pulso is missing or older:** the entries end with `>/dev/null 2>&1 || true`, so they
  never block or disturb Claude Code, also when `pulso.exe` is gone or is a version that does not know
  them. `0.1.0-beta.3` and older neither know nor remove these entries: press every **Turn off**
  button under AI coding tools before you go back to one of them.
- **How it is undone:** **Turn off** first stops the hook from recording anything (Claude Code
  sessions that are already running may keep calling it), removes the recorded sessions, then
  removes only Pulso's entries; lists that you had before, even empty ones, stay. Uninstalling
  Pulso removes the entries too. If the entries come from an older Pulso or point to another
  copy of it, the window offers **Update**. If removing them fails (a read-only file, for
  example), the window says why and offers **Remove entries** until they are gone.
- **Limits:** Claude Code reports a permission prompt after it has waited about 6 seconds, and
  the session shows "working" again once the allowed tool has finished (a subagent's tool does
  not count). Claude Code does not say when a turn ends with a question to you, so Pulso goes
  by the question mark: a turn whose last answer asks a question in its last paragraph shows
  "waiting for you", any other shows "done". A question written without a question mark, or
  followed by another paragraph, shows "done". A last paragraph that asks and answers its own
  question, or has code with a question mark before a space, shows "waiting for you". If Claude
  Code goes on by itself after such a question (a background task finished), the session shows
  "waiting for you" until the main agent's next tool finishes. A session that ends without Claude
  Code saying so (a closed terminal) leaves the card after a few hours.

### Usage limits of Claude Code and Codex

The same card can show, for each tool, two bars: how much of the **5-hour** and of the **weekly**
limit of your plan is used, when each one resets, and whether you are ahead of pace (used share
above the elapsed share of the window). The white mark on a bar shows how much of the window has
passed: a bar that reaches far beyond it is ahead of pace. The card appears only when a tool reported
numbers in the last 24 hours, and says "as of ..." when they are more than an hour old. No account, no
sign-in, no network: Pulso only reads what the tools write on this PC. No cost estimate is shown.
Both are off until you turn them on in the Pulso window.

- **Claude Code** tells its limits (Pro and Max plans, after the first answer of a session) only
  to its status line command, and runs that command only in a terminal. Sessions in the desktop
  app, for example, do not pass the numbers on. When a session is on the card but there are no
  numbers, the card says so: run `claude` in a terminal and wait for one answer to get them.
  **AI coding tools > Show Claude Code's usage limits > Allow and turn on** makes `pulso.exe --statusline` the status line; it keeps only the two percentages, the
  reset times and the model name in `%LOCALAPPDATA%\Pulso\ai\usage-claude.json`, and prints a
  short line (`Opus · 5h 23% · week 41%`). If you already have a status line command, Pulso
  wraps it instead of replacing it:
  `{ pulso.exe --statusline --pass-through || cat; } | (your command)`. Your command gets the
  same input and its output is what Claude Code shows; if Pulso is missing, `cat` hands the
  input on, so your line does not go blank. Like the hook, this needs Git Bash on Windows (the
  status line runs with PowerShell without it, where the wrapper does not work). **Turn off**
  takes your command out of the wrapper and keeps the other status line settings as they are
  now; a copy of your previous status line (`claude-statusline.previous.json` in Pulso's data
  folder) is used only if the wrapper was edited by hand. A wrapper edited by hand is never
  rewritten: without the copy, Pulso refuses and says why.
  Pulso does not wrap a command that would break inside the wrapper: one that ends with `|`,
  `&&` or `||`, or holds a heredoc (`<<`). It checks this by reading the text, since it starts
  no process (no `bash -n`). When several Claude Code sessions report, a lower use of the same
  window replaces stored numbers only once those are 5 minutes old, so an idle session cannot
  undo another session's numbers while a plan upgrade or another account still shows within
  minutes; numbers that Claude Code keeps confirming stay fresh on the card.
- **Codex CLI:** **AI coding tools > Show Codex's usage limits > Turn on** lets Pulso read the
  newest `token_count` event of the last 24 hours from Codex's own logs (`~/.codex/sessions`, or
  `CODEX_HOME`), at most every 15 seconds and only the end of the newest files. Nothing is
  read for this while it is off, and turning it off drops Codex's limits from the card. This is not
  an official interface, so anything Pulso cannot read is shown as no data, never as zero, and a
  window whose reset time has passed disappears. A session resumed more than 30 days after it
  started is not found.

### What Codex is doing

**AI coding tools > Show on the phone when Codex is working, done or waiting for you > Turn on** lets
Pulso follow the newest of Codex's own logs, every 2 seconds. Nothing is written to Codex's files or
settings.

- **What is read:** Pulso checks the log header to exclude subagents, then looks for events that
  say when a task started, ended or was stopped. When a task ends,
  Pulso looks at whether the last paragraph of Codex's answer asks a question, as it does for Claude
  Code. The card shows the state, how long it has lasted and up to 8 characters from the final
  part of the session id.
- **Limits:** Codex does not note that it waits for a permission, so such a session shows "working".
  The sessions of Codex's subagents are not shown. A working session whose log does not grow for 30
  minutes leaves the card. This is not an official interface: if Codex changes it, its sessions are
  no longer shown.

### Kiro CLI and IDE

In **AI coding tools**, choose **Show Kiro CLI and IDE sessions and credits** and press
**Turn on**. Start a task in Kiro CLI v3 or IDE 1.x. The phone labels both clients **Kiro**
because they share a local session format. An approval request or a question recorded as a
pending interaction shows **waiting for you** until Kiro records the response. A finished or
stopped turn shows **done**. A working session silent for 30 minutes disappears.

The number beside Kiro (for example, **0.75 cr**) is the credit usage in the latest turn
summary Pulso could read. It is omitted when unavailable. Check `/usage` in the CLI for your
account balance.

The switch starts off. Every five seconds Pulso looks for recent sessions under
`~/.kiro/sessions` (or an absolute `KIRO_HOME` on the host). On Windows it also checks
the default user of running WSL distributions. Pulso reads metadata and the end of
`messages.jsonl` for up to 12 sessions. It saves no conversation text, installs no hooks
and makes no requests to Kiro. **Turn off** removes Kiro from the card. Older CLI 2.x
logs, cloud-only sessions and custom paths set only inside WSL are outside this reader.
Kiro may change this local format.

## How it works

Pulso is one small native program (written in Rust) with a tray icon and one window. It runs a
tiny web server that listens **only on `localhost`** (port 8080, or the next free one), and the
phone reaches it through the USB cable with `adb reverse`, so nothing is exposed to the network.
The dashboard is a single page with no external resources, built into the program.

## Troubleshooting

The Pulso window always says what is wrong in one sentence and offers a button for the next step.
The **My phone does not show up** panel lists the usual fixes, and **Help > Copy report for
support** copies a short report (the PC name, your user name and most of the phone's serial are hidden) that you
can paste into an issue.

**The phone never asks "Allow USB debugging?"**
Unplug and plug the cable again with the phone unlocked. Still nothing: in Developer options tap
**Revoke USB debugging authorisations**, then plug in again. If the phone asks what USB is for,
choose **File transfer**.

**The page does not open on the phone**
Open a browser on the phone and go to the address the Pulso window shows (`localhost:8080`, for
example). Some phones have Chrome disabled; enable it in the phone's app settings, open it once
to get past its welcome screens, then press **Show on phone**.

**Opening `127.0.0.1:8080` gives error 400**
That is by design: the server only answers to the name `localhost` (a protection against
malicious websites). Use `http://localhost:8080`, or **Preview on this PC**.

**The phone screen still turns off**
Check that **Keep the phone screen on while plugged in** is on. Some phones (MIUI, for example)
also need the browser's battery saver turned off in the phone's app settings.

**The page does not turn when I turn the phone**
The page turns only when Android itself turns the screen. For that, auto-rotate must be on in the
phone's quick settings and the phone's rotation sensor must work. Try another app: if nothing
turns there either, the cause is the phone, not Pulso. There are two ways to turn
the dashboard anyway, and neither needs the sensor:

- Tap the page, then the round button in the corner. It turns only the dashboard, only in full
  screen, and changes no setting of the phone. The page keeps that direction until it is loaded
  again. If the button is not there, the browser on the phone cannot do this.
- Turn on **Keep the phone in landscape** in the Pulso window. It turns the whole phone over the
  USB cable, without a tap. Pulso puts the phone's rotation settings back when it quits.

## Security

The server answers only `GET`/`HEAD` for the page and `/api/stats`, only to `localhost`, and
refuses requests from other websites. There is no endpoint that runs commands or writes files.
Details, the threat model and how to report a vulnerability privately: [SECURITY.md](SECURITY.md)
and [docs/threat-model.md](docs/threat-model.md).

## For developers

Want to help? Read [CONTRIBUTING.md](CONTRIBUTING.md) (how to contribute, what CI checks, the test policy).

Nothing in this project is built on a developer's PC: every build and test runs in GitHub
Actions (the maintainer's PC runs Smart App Control). The Rust workspace lives in `crates/`:

| Crate | What it is for |
|---|---|
| `pulso-core` | `/api/stats` model, sampler, HTTP server and its request policy, settings, logs |
| `pulso-metrics` | CPU, memory, disks, network, GPU per OS |
| `pulso-adb` | adb client, phone state and journal, finding or downloading platform-tools |
| `pulso-app` | the app: tray, window, modes (`--install`, `--uninstall`, `--quit`, ...) |
| `pulso-install` | per-user install and uninstall, start-up entry, migration from the script version |
| `pulso-cli` | `pulso-headless`, the server without a window (used by the tests) |

Tools and versions are pinned in `mise.toml` / `mise.lock` and `rust-toolchain.toml`; CI installs
them with `jdx/mise-action`. Compiler errors show up as public annotations on the workflow run.
The `/api/stats` contract and `index.html` are the same as in the script version, and
`tests/smoke.ps1` runs unchanged against both. One optional key is newer: `hidden` lists the
cards that are off. A program that reads `/api/stats` should look at it first, because
the section of a hidden card is empty: zeros for CPU, memory and network, an empty `host`
without the clock, no GPU, and no disks and no `uptime` without the Disks card. Another optional key,
`processes`, is there only while the Top processes card is on. The optional `theme` key is
one of `aurora`, `orbita`, `serra`, `terminal`, `blocos`, `blueprint`, `transit`, `hifi` or
`riso`. Its absence selects Classic.
The optional `order` key lists every card in the order the user chose; it is absent for the original
order. The optional `clockShape` key is `wide` when the user chose the wide clock, and
`aiShape` is `tall` when the user chose the tall AI agents card. The optional `boxes` key holds the
place and the size of each card, as left, top, width and height in ten-thousandths of the screen, for
`landscape` and `portrait` (cards side by side touch, and the page leaves the gap); without it the page
arranges the cards. The optional `weather` key is there only while the weather is on and
the clock or the Weather card shows it.

### The older PowerShell / Perl version

The first version of Pulso is a set of scripts in `windows/` and `macos/`. They stay here, unchanged,
until the signed Rust version has been validated (planned for `1.0.0`). They are the way to use
Pulso on a PC with Smart App Control today. Quit the Rust app before starting them (both use port
8080 by default).

**Windows** (PowerShell, in the project folder):

```powershell
powershell -ExecutionPolicy Bypass -File .\windows\start.ps1           # start; Ctrl+C stops
powershell -ExecutionPolicy Bypass -File .\windows\stop.ps1 -All       # stop, also when hidden
powershell -ExecutionPolicy Bypass -File .\windows\install-startup.ps1 # start with Windows; undo: remove-startup.ps1
```

The scripts are not signed and do not need to be: Smart App Control blocks `.exe`/`.dll` files,
not scripts, and the default execution policy (RemoteSigned) runs local scripts. If you downloaded
the project as a `.zip`, run `Get-ChildItem -Recurse | Unblock-File` once in the folder. adb is
looked for in the Pulso folder, `PATH`, the winget folder and `C:\platform-tools`.

**macOS** (needs only `adb`; uses `/usr/bin/perl` and built-in tools, no `sudo`):

```bash
chmod +x macos/*.sh
./macos/start.sh              # stop: Ctrl+C or ./macos/stop.sh
./macos/install-startup.sh    # start at login; undo: ./macos/remove-startup.sh
```

Options: `start.ps1 -Port 9090 -Serial SERIAL -Browser ''` and `stop.ps1 -KeepPhone`;
`start.sh --port 9090 --serial SERIAL --browser com.android.chrome` and `stop.sh --keep-phone`.

On the phone, the scripts run `adb reverse tcp:8080 tcp:8080` (undo:
`adb reverse --remove tcp:8080`), `adb shell svc power stayon usb` (undo:
`adb shell svc power stayon false`) and open the page with `am start`. `stop` undoes the first two.
The scripts keep no record of the phone's original setting, so the Rust app cannot tell their
changes from your own and does not undo them: turn off **Stay awake** by hand if needed.

## License

[MIT](LICENSE)

<!--
Maintainer note (invisible on GitHub). Before tagging a release, check that every claim below
still matches the code in crates/ and the release workflow:
- merge order: M7 (installer) and M9 (release pipeline) are on main before this text; grep main
  for the strings the docs quote and fix the docs to what ships, marking anything missing as
  "planned": "Install Pulso on this PC?", "View terms", "Try again", "Continue anyway"
  (crates/pulso-install/src/windows/dialog.rs), removal of %APPDATA%\Pulso on uninstall
  (pulso-install paths.rs), jobs `sign-windows` and `verify-windows` (release-rust.yml);
- the install dialog, Start Menu entry, "Installed apps" entry and uninstall flow (pulso-install, M7);
- the asset names and the checksum/SBOM/provenance files (release-rust.yml, M9; the notes top is
  tests/ci/release-notes.sh, the hand-written part is .github/release-notes/<version>.md);
- tools/platform-tools.json has a "sha256" for windows and macos (committed from the adb-pin job of
  adb.yml); without it Pulso cannot download adb, so add the Known-limits line from the template;
- SECURITY.md and CODE_SIGNING.md: private vulnerability reporting is on
  (GET /repos/pulso-stack/pulse/private-vulnerability-reporting shows "enabled": true);
- macOS stays marked "not available yet" until the dmg is built (M3 + M8);
- the "Download" link: GitHub's /releases/latest only shows releases that are NOT marked as
  pre-release, so a -beta tag must be published as a normal release for that link to work.
-->

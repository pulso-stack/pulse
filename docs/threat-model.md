# Pulso threat model

Scope: the Rust version of Pulso (one program per OS: tray icon, window, local web server, adb
handling, per-user installer, and the optional AI coding tools card). Written from plan section
3.6 and checked against the code in `crates/`. Items marked **planned** are designed but not
implemented yet. The claims and the tests that check them are listed in
[SECURITY.md](../SECURITY.md#claims-and-the-tests-that-check-them).

## What is worth protecting

| Asset | Why it matters |
|---|---|
| The PC's metrics (`/api/stats`: host name, uptime, CPU, RAM, disks, network rates, GPU; the names of the busiest programs only while the Top processes card is on, off by default) | Low value, but it is information about the machine and its use |
| The phone's state (USB forwarding, stay-awake setting and, only with "Keep the phone in landscape" on, the two rotation settings) | Pulso changes it; it must be put back and must not be abused |
| The adb connection to the phone | Whoever drives adb can install apps, read files and type on the phone |
| The Pulso program file and its install folder | A replaced or planted file runs with the user's rights at every sign-in |
| The user's trust in the signed release | The SignPath signature vouches for what this repository builds |
| Claude Code's user settings file (`settings.json`), only when the user turns the AI coding tools on | It holds the user's own hooks, permissions and sometimes tokens; a command written there runs in every Claude Code session; a damaged file breaks Claude Code |
| What the AI tools hand over or keep on disk (the hook input, the status line input, Codex's session logs) | They hold prompts, answers, tool input and folder names; none of that may be stored by Pulso or reach the page |
| AI session state and plan usage (working, waiting, done; percentages, reset times, model name) | Low value, but it shows when and how much the user works with these tools |

## Actors

- **A web page** open in a browser on the PC **or on the phone** (malicious site, ad, compromised
  page), including DNS rebinding and pages served from other `localhost` ports.
- **Other devices on the LAN.**
- **Apps on the phone** (they share the phone's `localhost`).
- **Other user accounts and sessions on the PC** (fast user switching, Remote Desktop).
- **Whatever listens on adb's port 5037**, which may be another user's adb server or an impostor.
- **A local attacker who can write to Downloads or `%TEMP%`** (DLL planting next to the exe).
- **The network path to `dl.google.com`** (proxy, captive portal, TLS interception) and, with the
  weather on, to the two Open-Meteo hosts, and Open-Meteo itself.
- **Text an AI session works on** (a repository, a web page, a tool result): it ends up inside
  what Claude Code passes to the hook and what Codex writes to its logs, and it decides how
  large those are. It cannot set the fields Pulso reads; the tools write those themselves. It
  can also steer the agent, which runs commands as the user (see the residual risks).
- Out of scope: another process of the same user (it can already do everything Pulso can), an
  administrator, and a compromised phone OS.

## Trust boundaries and entry points

1. **TCP port P on `127.0.0.1` and `[::1]`**: the dashboard server (HTTP/1.1, read-only).
2. **The adb wire protocol** to the server on port 5037, and the phone commands sent through it.
3. **The download** of Google's platform-tools archive, and the answers of Open-Meteo while the
   optional weather is on.
4. **External programs** Pulso runs: an adb found on the PC, `nvidia-smi` (Windows).
5. **The window's webview** and its command bridge to Rust (IPC); the tray menu.
6. **A second start of the program** (single-instance hand-over, `--quit`, installer modes).
7. **The file system**: install folder, settings, journal, logs, downloaded tools; DLL search
   order when the exe starts from Downloads or `%TEMP%`.
8. **Standard input of `pulso --ai-hook` and `pulso --statusline`**: JSON that Claude Code passes
   to the two commands. Only when the user turned the AI coding tools on.
9. **Files of the AI coding tools**: Claude Code's `settings.json` (read and changed), Codex's
   session logs (read), and Pulso's own AI folder (written by the two commands, read by the
   collector). The environment chooses where they are: `CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
   `CLAUDE_CODE_GIT_BASH_PATH` and the user folder variables. On Windows also the
   `settings.json` of Claude Code inside WSL distributions, reached through `\\wsl$`: which
   distributions exist and their default user come from the registry (`HKCU\...\Lxss`), which
   ones run from `wsl.exe --list --running`, and the home folder from the distribution's
   `/etc/passwd`. An explicit `[user] default` in `/etc/wsl.conf` takes precedence over the
   registry UID. Pulso validates the distribution name and each home directory component.
   With Kiro enabled, Pulso reads local Kiro session files on the host (respecting an absolute
   `KIRO_HOME`) and under the default user's home in running WSL distributions.

## Threats and mitigations

Kiro logs also contain conversations. The Kiro switch defaults to off. A background scan
checks at most 256 workspace entries per store, 4096 session entries overall and 12 recent
logs. It skips links, checks the metadata ID against the directory name and reads at most
64 KiB of metadata and the last 512 KiB of events per session, plus a boundary byte each.
Only event fields determine the state and credits. Text inside prompts and answers cannot
trigger a state change. The reader never opens a path supplied in JSON.

| # | Threat | Mitigation | Status |
|---|---|---|---|
| T1 | A LAN device reads the metrics | Bind only `127.0.0.1:P` and `[::1]:P` (`IPV6_V6ONLY`); never a non-loopback address | implemented |
| T2 | Another local program takes or shadows the port (for example to serve a fake page) | Connect probe on both loopbacks before every bind, both binds must succeed, no `SO_REUSEADDR` on Windows; a foreign listener makes Pulso move to the next port (8080, 8081-8089, then another free one). Windows binds without `SO_EXCLUSIVEADDRUSE` (no setter in `socket2` 0.6, `unsafe` forbidden in `pulso-core`); for specific-address binds Microsoft documents the same result, and a test proves a `SO_REUSEADDR` take-over is refused | implemented (deviation from the plan, documented in `listen.rs`) |
| T3 | DNS rebinding: a site resolves its own name to 127.0.0.1 and reads `/api/stats` | `Host` must be exactly one `localhost` or `localhost:<own port>`; anything else (including `127.0.0.1`, `[::1]`, `localhost.`) gets `400` | implemented |
| T4 | Cross-site or same-site (other localhost port) reads from a page | `Origin` other than `http://localhost:P` gets `403`; `Sec-Fetch-Site` must be absent, `same-origin` or `none`, with one exception: a top-level navigation may open the page (never `/api/stats`); no CORS headers ever; `Cross-Origin-Resource-Policy: same-origin` | implemented |
| T5 | Framing / clickjacking, MIME sniffing, caching, referrer leaks | `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer` on every response | implemented |
| T6 | Script injection into the dashboard page | The page is compiled in and byte-identical to `index.html`; data is fetched from `/api/stats` only. A hash-based `Content-Security-Policy` (`default-src 'none'`, the inline script and style by hash) is sent with the page; `page.yml` loads it in headless Chrome and fails on any violation | implemented (browsers without `style-src-attr`, such as Chrome before 75, drop three cosmetic inline styles) |
| T7 | Path traversal, unexpected methods, request smuggling | Exact, case-sensitive routes on raw bytes (`/`, `/index.html`, `/api/stats` and the nine photos at `/sky/*.webp`, compiled in); no file-system access in the server; `GET`/`HEAD` only; bodies never read; `Connection: close` | implemented |
| T8 | Resource exhaustion (slowloris, huge headers) | 8 KB headers, 64 header lines, 2 s per socket call, 3 s absolute deadline, 4 workers, queue of 16 | implemented |
| T9 | Tampered or substituted adb download | One host (`dl.google.com`), HTTPS, redirects never followed, size cap, size and SHA-256 must match the pin compiled into the program before extraction; extraction takes an allowlist of names and refuses zip-slip, duplicates and oversized entries; a pin without a SHA-256 downloads nothing; download only after consent | implemented; the Windows pin is complete; the macOS pin has no SHA-256 yet, so Pulso on macOS downloads nothing |
| T10 | A planted or old adb on the PC | Pulso's own verified copy first; other copies only if they pass the OS checks (Windows: Google's signature and a minimum version; macOS: safe permissions); the v0 copy is copied into Pulso's folder and checked before use | implemented |
| T11 | A hostile server on port 5037 | Every wire read bounded; exit status of each phone command parsed from a marker (missing marker = failure); serials, packages and model names validated by grammar; raw server strings never shown; a foreign or old server is never killed | implemented |
| T12 | Pulso leaves the phone changed, or undoes a change the user made | Each change journaled before it is applied; undone only if the current value still equals what Pulso wrote; only phones in the journal are touched; pending entries survive restarts and expire after 30 days | implemented |
| T13 | A fake `nvidia-smi` runs with the user's rights | Fixed System32 path; `WinVerifyTrust` must accept NVIDIA's embedded signature or the driver catalog signed by "Microsoft Windows Hardware Compatibility Publisher"; cache-only revocation; timeout kills a hung process | implemented |
| T14 | Web content in the window calls privileged commands | The window loads only bundled assets (CSP: no inline, no `eval`); exactly four commands, each needing an explicit permission granted only to the window labelled `main`, re-checked in Rust; actions validated into a closed enum; device- and log-derived text written with `textContent`; the window cannot navigate to the dashboard, and the dashboard gets no IPC. Self-test proves a second webview is denied | implemented (Windows self-test in CI; macOS self-test not yet run) |
| T15 | Shell injection through phone commands | Fixed command templates; port, serial and package validated by grammar before they reach a template; the stay-awake and rotation values are single digits checked against their range (0 to 7, 0 to 1, 0 to 3) | implemented |
| T16 | DLL planting next to the exe (Downloads, `%TEMP%` copy of the uninstaller) | `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` first in `main`; linked with `/DEPENDENTLOADFLAG:0x800`; `powrprof.dll` and `advapi32.dll` delay-loaded, because their own imports (`umpdc.dll`, the `cryptbase.dll` forwarder) searched the exe's folder; CI checks one PE file with System32-only imports and both delay-loads. Canary DLLs beside the Setup exe and the uninstall copy, all at once and one name at a time | implemented |
| T17 | Uninstall deletes the wrong files (reparse points, path arguments) | Stage 2 takes no path argument, recomputes the fixed install folder, deletes a fixed list of names there and refuses reparse points, then removes Pulso's settings, data, log and WebView2 folders the same way. `tests/install-windows.ps1` puts junctions and symbolic links in place of the install, settings, data and WebView2 folders. Outside Pulso's folders it edits only Claude Code's settings files on Windows and in WSL (T23), where a symbolic link is followed on purpose | implemented (Windows; the macOS in-app uninstall is not tested in CI) |

| T26 | The weather tells others about the user, or its answer attacks Pulso | Off by default; asked only with a city the user picked. Two fixed hosts, HTTPS, no redirects. A request holds the coordinates of the city (rounded to 0.01 degree) or the searched text; no identifier, no location of the PC. Answers are capped at 64 KB and every value is checked; the name of a city is at most 60 characters without control characters and is written with `textContent`. Wrong weather is the worst a hostile answer can do. Open-Meteo sees the IP address and the city (residual risk, stated in the window and in `CODE_SIGNING.md`) | implemented |
| T18 | Support report leaks personal data | PC name, user name and most of each serial replaced before copying | implemented |
| T19 | A tampered release | Built only in GitHub Actions from tags; SHA-256 sums, SLSA provenance attestation, SBOM; from `0.1.0` an Authenticode signature through SignPath with manual approval | release pipeline implemented (`release-rust.yml`; the `0.1.0-beta.N` pre-releases are unsigned); signing **planned** for `0.1.0` |
| T20 | Conversation content (prompts, answers, tool input, folder names) is stored by Pulso or reaches the page | The hook reads seven fields of its input (event name, session id, notification type, the `source` of a session start, `is_interrupt`, whether `agent_id` is there, and whether the last paragraph of the last answer of a turn asks a question) and stores four values: the tool, the session id, the state and when the state began (the PC's clock). The last answer is read into memory while the input is parsed and then freed; only whether its last paragraph asks a question is used, to choose between the states `waiting` and `done`. Every other field, the folder included, is skipped while parsing and never held in memory. The status line command reads its whole input (at most 1 MB) into memory and stores only the two percentages, their reset times and the model name (at most 40 characters, no control characters); when it wraps the user's status line it hands the input on unchanged to that command. The Codex usage reader extracts percentages, window lengths and reset times from `token_count` events. The session reader checks the header for subagents and uses task events to determine state and time. It keeps file positions between reads and discards incomplete text. The page gets up to 8 characters from the start of a Claude session id or the final segment of a Codex id. Neither command writes a log | implemented |

| T21 | Hostile or broken input to the hook, the status line command or the log reader: a session id that names another path, a huge input, text that is not what it claims | Session ids must be 1 to 128 ASCII letters, digits, `-` or `_`, so a file name built from one stays in the AI folder. A hook input above 256 MB records nothing; a status line input of 1 MB or more is not parsed (a wrapped status line still gets it whole). State and usage files are written atomically; when read, a file above 4 KB, with an unknown field or with an invalid value is ignored. The collector shows at most 6 sessions and ignores other file names and folders. For usage, Pulso reads the end of Codex's logs within these limits. It checks up to 4 MB from each of the 4 newest files changed in the last 24 hours, up to 8 MB every 15 seconds. For session state it checks up to 12 recent logs, including headers up to 1 MB and an initial 4 MB tail per log, then follows new lines. The session reader reads at most 8 MB every 2 seconds. Both readers verify event types so a word inside a message has no effect. A use that is not a number from 0 to 150 is "no data", never zero (above 100 shows as 100). The hook prints nothing, ignores every error (arguments it does not know included) and ends with status 0, so it cannot block or steer Claude Code; the entry itself ends with `>/dev/null 2>&1 \|\| true`, which covers a program that was deleted or replaced by an older Pulso; a panic is silent and stops inside the program, and only a crash that cannot be caught (a stack overflow, out of memory) ends it differently. A fuzz target (`ai_input`) runs these parsers to check that no input panics | implemented |

| T22 | A new way in for web pages: a hook that posts to the local server | The hook is a command (`pulso --ai-hook`), not Claude Code's `http` hook type. The server got no new route and still answers `GET`/`HEAD` only; the AI data is one more read-only section of `/api/stats` | implemented |
| T23 | Pulso damages Claude Code's settings or takes away what the user had there (lost hooks, broken JSON, a blank status line, entries left behind) | Changed only when the user presses a button in the Pulso window (**Allow and turn on**, **Update**, **Turn off**, **Remove entries**) or uninstalls; never at start or update. Only entries whose command runs a program named `pulso` or `pulso.exe` with `--ai-hook` or `--statusline` are added, replaced or removed; the user's entries, unknown keys, values and key order are kept (white space may change: the file is written back with its own indentation, line ends and byte order mark). A file that is not valid JSON, is not a JSON object, is larger than 4 MB, or that Pulso cannot write back exactly apart from its own entries, is refused and left alone. The file is re-read just before an atomic rename and the change starts over if it was edited meanwhile (up to 3 times); an edit in the instant between that read and the rename would still be lost. A symbolic link is followed, not replaced, and a dangling one is refused (tested on Unix only). The user's own status line is wrapped, not replaced, and falls back to `cat` if Pulso is missing. A wrapper edited by hand is never rewritten: **Turn off** puts back the saved copy of the user's status line, or refuses if there is none. **Turn off** and the uninstaller remove Pulso's entries; a failure is reported, and in the window **Remove entries** stays offered | implemented |

| T24 | The command Pulso writes into the settings runs something else (shell metacharacters in the program path, a shell that reads the entry differently) | Pulso writes only the path of its installed copy, and only when the running program is that copy: on Windows `pulso.exe` in the install folder; on macOS the running program, links resolved, when it is inside an Applications folder. On Windows the path is written with forward slashes; elsewhere a path with a backslash is refused. It is put in double quotes unless it holds only `A-Z a-z 0-9 _ . / : -`; a path with `"`, `$`, a backquote, `!` or a control character is refused. The entries are written for a POSIX shell. On Windows, if Pulso finds no Git Bash when the user turns the feature on (Claude Code would then use PowerShell), Pulso refuses and says why; on macOS no check is made. A user status line that ends with `\|`, `&&` or `\|\|`, or holds a heredoc (`<<`), would break inside the wrapper: Pulso then refuses to turn the usage limits on and says why. It reads the text only and does not parse the command. Pulso itself starts no process for any of this | implemented |

| T25 | Codex's logs, which hold whole conversations, are read without the user knowing | Two separate switches, off by default: one for the usage limits, one for the state of the sessions. Nothing under Codex's folder is read while both are off, and each reader selects its own events. Pulso checks the last answer for a question in memory and leaves Codex's files unchanged | implemented |

## Residual risks (accepted)

- Loopback is machine-wide: other user accounts and sessions on the PC can read `/api/stats`.
- Any app on the phone can read `/api/stats` through the forwarding while the cable is in.
- While Pulso keeps an adb server running, every local user can drive it, and through it the
  phone.
- With "Keep the phone screen on" enabled, the phone screen does not turn off or lock while it is
  on USB.
- With "Keep the phone in landscape" enabled (off by default), the whole phone is held in
  landscape with auto-rotate off until Pulso quits or the option is turned off; a phone unplugged
  before that stays so until Pulso sees it again on this PC and puts it back, or until the user
  turns auto-rotate on by hand.
- With the AI coding tools card on, its data is part of `/api/stats`: the other accounts on the PC
  and apps on the phone can also read, for up to 6 sessions, the tool, up to 8 characters of
  the session id, the state (working, waiting, done, ready) and for how long; and for each tool
  the model name, the 5-hour and weekly percentages, when each window resets and how old the
  numbers are. Kiro sessions can also show the credit amount in the latest turn summary.
- The copies of Claude Code's settings file that Pulso keeps in its data folder (the first
  original, never overwritten, and the one before the latest change) are full copies and may
  hold tokens the user put there, also tokens the user removed from the settings later. On
  macOS Pulso creates them readable and writable by their owner only. On Windows it sets no
  permissions on them: they are protected by the folder they are in (`%LOCALAPPDATA%\Pulso`),
  which by default no other standard user can read. They stay after **Turn off**; the
  uninstaller removes them with the folder.
- If Pulso is removed without its uninstaller, or the uninstaller could not change Claude Code's
  settings (it says so), Pulso's entries stay there and point to a program that is gone. The
  hook command then fails at every event; how Claude Code shows that is up to Claude Code and is
  not tested here. A wrapped status line keeps working through the `cat` fallback (tested with
  Git Bash); Pulso's own status line, when the user had none, goes away. The entries can be
  removed by hand: they are the ones whose command runs `pulso`.
- The `cat` fallback covers a Pulso that is missing or fails, not one that hangs: a hung
  `pulso --statusline` would hold back the user's wrapped status line.
- The hook and status line entries hold the full path of the Pulso program and start it at every
  Claude Code event, with the event (prompts, tool input and output) on standard input. Whoever
  can replace that file runs code as the user and gets that input. For the installed copy on
  Windows this is the file that already starts at every sign-in, in a folder only the user and
  administrators can write to: no new way in, but the file matters more. Pulso writes only
  the path of its installed copy, and only when it runs as that copy, so never the path of a
  copy in Downloads, on a disk image or in a build folder. If the installed program is later
  moved or deleted without the uninstaller, the entries keep the old path until the user
  removes them or presses **Update** for each of them in an installed Pulso (on macOS, for
  example, after the app is moved to the other Applications folder). Until then a file put at
  the old path would be started.
- An AI agent runs commands as the user. If text it reads steers it (prompt injection), it can
  call `pulso --ai-hook` or write Pulso's AI files itself. This is a process of the same user,
  out of scope above; for Pulso the effect ends at the card: false states or numbers, and up to
  40 characters of free text as the model name. The checks of T21 still apply and the page
  writes these values as text.

The AI coding tools card changes a file of another program, but only on the user's request and
not through the server, which stays read-only. These risks carry into the security review
required before any phase-2 feature that is not read-only (for example media control buttons).

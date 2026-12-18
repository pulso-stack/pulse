# Pulso threat model

Scope: the Rust version of Pulso (one program per OS: tray icon, window, local web server, adb
handling, per-user installer, and the optional AI coding tools card). Written from plan section 3.6 and checked against the code in
`crates/`. Items marked **planned** are designed but not implemented yet. The claims and the
tests that check them are listed in [SECURITY.md](../SECURITY.md#claims-and-the-tests-that-check-them).

## What is worth protecting

| Asset | Why it matters |
|---|---|
| The PC's metrics (`/api/stats`: host name, uptime, CPU, RAM, disks, network rates, GPU) | Low value, but it is information about the machine and its use |
| The phone's state (USB forwarding, stay-awake setting) | Pulso changes it; it must be put back and must not be abused |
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
- **The network path to `dl.google.com`** (proxy, captive portal, TLS interception).
- **Text an AI session works on** (a repository, a web page, a tool result): it can shape parts
  of what Claude Code passes to the hook and of what Codex writes to its logs.
- Out of scope: another process of the same user (it can already do everything Pulso can), an
  administrator, and a compromised phone OS.

## Trust boundaries and entry points

1. **TCP port P on `127.0.0.1` and `[::1]`**: the dashboard server (HTTP/1.1, read-only).
2. **The adb wire protocol** to the server on port 5037, and the phone commands sent through it.
3. **The download** of Google's platform-tools archive.
4. **External programs** Pulso runs: an adb found on the PC, `nvidia-smi` (Windows).
5. **The window's webview** and its command bridge to Rust (IPC); the tray menu.
6. **A second start of the program** (single-instance hand-over, `--quit`, installer modes).
7. **The file system**: install folder, settings, journal, logs, downloaded tools; DLL search
   order when the exe starts from Downloads or `%TEMP%`.
8. **Standard input of `pulso --ai-hook` and `pulso --statusline`**: JSON that Claude Code passes
   to the two commands. Only when the user turned the AI coding tools on.
9. **Files of the AI coding tools**: Claude Code's `settings.json` (read and changed), Codex's
   session logs (read), and Pulso's own AI folder (written by the two commands, read by the
   collector).

## Threats and mitigations

| # | Threat | Mitigation | Status |
|---|---|---|---|
| T1 | A LAN device reads the metrics | Bind only `127.0.0.1:P` and `[::1]:P` (`IPV6_V6ONLY`); never a non-loopback address | implemented |
| T2 | Another local program takes or shadows the port (for example to serve a fake page) | Connect probe on both loopbacks before every bind, both binds must succeed, no `SO_REUSEADDR` on Windows; a foreign listener makes Pulso move to the next port (8080, 8081-8089, then another free one). Windows binds without `SO_EXCLUSIVEADDRUSE` (no setter in `socket2` 0.6, `unsafe` forbidden in `pulso-core`); for specific-address binds Microsoft documents the same result, and a test proves a `SO_REUSEADDR` take-over is refused | implemented (deviation from the plan, documented in `listen.rs`) |
| T3 | DNS rebinding: a site resolves its own name to 127.0.0.1 and reads `/api/stats` | `Host` must be exactly one `localhost` or `localhost:<own port>`; anything else (including `127.0.0.1`, `[::1]`, `localhost.`) gets `400` | implemented |
| T4 | Cross-site or same-site (other localhost port) reads from a page | `Origin` other than `http://localhost:P` gets `403`; `Sec-Fetch-Site` must be absent, `same-origin` or `none`, with one exception: a top-level navigation may open the page (never `/api/stats`); no CORS headers ever; `Cross-Origin-Resource-Policy: same-origin` | implemented |
| T5 | Framing / clickjacking, MIME sniffing, caching, referrer leaks | `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer` on every response | implemented |
| T6 | Script injection into the dashboard page | The page is compiled in and byte-identical to `index.html`; data is fetched from `/api/stats` only. A hash-based `Content-Security-Policy` (`default-src 'none'`, the inline script and style by hash) is sent with the page; `page.yml` loads it in headless Chrome and fails on any violation | implemented (browsers without `style-src-attr`, such as Chrome before 75, drop three cosmetic inline styles) |
| T7 | Path traversal, unexpected methods, request smuggling | Exact, case-sensitive routes on raw bytes (`/`, `/index.html`, `/api/stats`); no file-system access in the server; `GET`/`HEAD` only; bodies never read; `Connection: close` | implemented |
| T8 | Resource exhaustion (slowloris, huge headers) | 8 KB headers, 64 header lines, 2 s per socket call, 3 s absolute deadline, 4 workers, queue of 16 | implemented |
| T9 | Tampered or substituted adb download | One host (`dl.google.com`), HTTPS, redirects never followed, size cap, size and SHA-256 must match the pin compiled into the program before extraction; extraction takes an allowlist of names and refuses zip-slip, duplicates and oversized entries; a pin without a SHA-256 downloads nothing; download only after consent | implemented; the SHA-256 values must be committed to `tools/platform-tools.json` before a release can download |
| T10 | A planted or old adb on the PC | Pulso's own verified copy first; other copies only if they pass the OS checks (Windows: Google's signature and a minimum version; macOS: safe permissions); the v0 copy is copied into Pulso's folder and checked before use | implemented |
| T11 | A hostile server on port 5037 | Every wire read bounded; exit status of each phone command parsed from a marker (missing marker = failure); serials, packages and model names validated by grammar; raw server strings never shown; a foreign or old server is never killed | implemented |
| T12 | Pulso leaves the phone changed, or undoes a change the user made | Each change journaled before it is applied; undone only if the current value still equals what Pulso wrote; only phones in the journal are touched; pending entries survive restarts and expire after 30 days | implemented |
| T13 | A fake `nvidia-smi` runs with the user's rights | Fixed System32 path; `WinVerifyTrust` must accept NVIDIA's embedded signature or the driver catalog signed by "Microsoft Windows Hardware Compatibility Publisher"; cache-only revocation; timeout kills a hung process | implemented |
| T14 | Web content in the window calls privileged commands | The window loads only bundled assets (CSP: no inline, no `eval`); exactly four commands, each needing an explicit permission granted only to the window labelled `main`, re-checked in Rust; actions validated into a closed enum; device- and log-derived text written with `textContent`; the window cannot navigate to the dashboard, and the dashboard gets no IPC. Self-test proves a second webview is denied | implemented (Windows self-test in CI; macOS self-test not yet run) |
| T15 | Shell injection through phone commands | Fixed command templates; port, serial and package validated by grammar before they reach a template | implemented |
| T16 | DLL planting next to the exe (Downloads, `%TEMP%` copy of the uninstaller) | `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` first in `main`; linked with `/DEPENDENTLOADFLAG:0x800`; `powrprof.dll` and `advapi32.dll` delay-loaded, because their own imports (`umpdc.dll`, the `cryptbase.dll` forwarder) searched the exe's folder; CI checks one PE file with System32-only imports and both delay-loads. Canary DLLs beside the Setup exe and the uninstall copy, all at once and one name at a time | implemented |
| T17 | Uninstall deletes the wrong files (reparse points, path arguments) | Stage 2 takes no path argument, recomputes the fixed install folder, deletes a fixed list of names and refuses reparse points. `tests/install-windows.ps1` puts junctions and symbolic links in place of the install, settings, data and WebView2 folders | implemented |
| T18 | Support report leaks personal data | PC name, user name and most of each serial replaced before copying | implemented |
| T19 | A tampered release | Built only in GitHub Actions from tags; SHA-256 sums, SLSA provenance attestation, SBOM; from `0.1.0` an Authenticode signature through SignPath with manual approval | release pipeline implemented (`release-rust.yml`; the `0.1.0-beta.N` pre-releases are unsigned); signing **planned** for `0.1.0` |
| T20 | Conversation content (prompts, answers, tool input, folder names) is stored by Pulso or reaches the page | The hook keeps only the event name, the session id, the notification type and whether a subagent sent the event; big fields are skipped while parsing, never held in memory. The status line command keeps only the two percentages, their reset times and the model name (at most 40 characters, no control characters). From Codex's logs only lines that mention `token_count` are parsed and only percentages and reset times are kept. The page shows the first 8 characters of the session id; folder and project names are never read. Hook mode writes no log | implemented |
| T21 | Hostile or broken input to the hook, the status line command or the log reader: a session id that names another path, a huge input, text that is not what it claims | Session ids must be 1 to 128 ASCII letters, digits, `-` or `_`, so a file name built from one stays in the AI folder; input above a fixed size is dropped; state and usage files are at most 4 KB, written atomically and read back with unknown fields refused; the collector shows at most 6 sessions and ignores files that are too large, invalid, unknown or not regular files; Codex's logs are read from the end only, a bounded number of bytes of the newest files; values that are not percentages are "no data", never zero. The hook prints nothing and always exits 0, so it cannot block or steer Claude Code. A fuzz target (`ai_input`) runs these parsers | implemented |
| T22 | A new way in for web pages: a hook that posts to the local server | The hook is a command (`pulso --ai-hook`), not Claude Code's `http` hook type. The server got no new route and still answers `GET`/`HEAD` only; the AI data is one more read-only section of `/api/stats` | implemented |
| T23 | Pulso damages Claude Code's settings or takes away what the user had there (lost hooks, broken JSON, a blank status line, entries left behind) | Changed only after **Allow and turn on**; only entries whose command runs `pulso --ai-hook` or `pulso --statusline` are added or removed; key order and everything else is kept; a file that is not a JSON object, or that Pulso cannot write back exactly apart from its own entries, is refused and left alone; the file is re-read just before an atomic rename and the change starts over if it was edited meanwhile; a symbolic link is followed, not replaced, and a dangling one is refused. The user's own status line is wrapped, not replaced, and falls back to `cat` if Pulso is missing; a wrapper edited by hand is never rewritten. **Turn off** and the uninstaller remove Pulso's entries; a failure is reported and **Remove entries** stays offered | implemented |
| T24 | The command Pulso writes into the settings runs something else (shell metacharacters in the program path, a shell that reads the entry differently) | The program path is written with forward slashes and in double quotes when needed; a path with `"`, `$`, a backquote, `!`, a backslash or a control character is refused. The entries are written for bash only: where Claude Code would run them with PowerShell (Windows without Git Bash) Pulso refuses and says why. A user status line that would break inside the wrapper (it ends with a pipe or holds a heredoc) is not wrapped. Pulso itself starts no process for any of this | implemented |
| T25 | Codex's logs, which hold whole conversations, are read without the user knowing | Separate switch, off by default; nothing under Codex's folder is read while it is off; no file of Codex is changed | implemented |

## Residual risks (accepted, read-only data)

- Loopback is machine-wide: other user accounts and sessions on the PC can read `/api/stats`.
- Any app on the phone can read `/api/stats` through the forwarding while the cable is in.
- While Pulso keeps an adb server running, every local user can drive it, and through it the
  phone.
- With "Keep the phone screen on" enabled, the phone screen does not turn off or lock while it is
  on USB.
- With the AI coding tools card on, its data is part of `/api/stats`: the other accounts on the PC
  and apps on the phone can also read whether a session is working or waiting, the first 8
  characters of each session id, the usage percentages and the model name.
- The copies of Claude Code's settings file that Pulso keeps in its data folder are full copies
  and may hold tokens the user put there. They are readable by the same user only, like the
  file itself, and the uninstaller removes them.
- If Pulso is removed without its uninstaller, its entries stay in Claude Code's settings and
  point to a program that is gone: Claude Code reports a failing hook, and the user's status
  line keeps working through the `cat` fallback. The entries can be removed by hand: they are
  the ones whose command runs `pulso`.
- The hook and status line entries start the installed `pulso` at every Claude Code event. This
  adds no new trust: a replaced program file already runs at every sign-in (see the assets).

The AI coding tools card changes a file of another program, but only on the user's request and
not through the server, which stays read-only. These risks carry into the security review
required before any phase-2 feature that is not read-only (for example media control buttons).

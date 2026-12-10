# Pulso threat model

Scope: the Rust version of Pulso (one program per OS: tray icon, window, local web server, adb
handling, per-user installer). Written from plan section 3.6 and checked against the code in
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

## Actors

- **A web page** open in a browser on the PC **or on the phone** (malicious site, ad, compromised
  page), including DNS rebinding and pages served from other `localhost` ports.
- **Other devices on the LAN.**
- **Apps on the phone** (they share the phone's `localhost`).
- **Other user accounts and sessions on the PC** (fast user switching, Remote Desktop).
- **Whatever listens on adb's port 5037**, which may be another user's adb server or an impostor.
- **A local attacker who can write to Downloads or `%TEMP%`** (DLL planting next to the exe).
- **The network path to `dl.google.com`** (proxy, captive portal, TLS interception).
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
| T17 | Uninstall deletes the wrong files (reparse points, path arguments) | Stage 2 takes no path argument, recomputes the fixed install folder, deletes a fixed list of names and refuses reparse points (proven in spike S2) | **planned** (installer milestone) |
| T18 | Support report leaks personal data | PC name, user name and most of each serial replaced before copying | implemented |
| T19 | A tampered release | Built only in GitHub Actions from tags; SHA-256 sums, SLSA provenance attestation, SBOM; from `0.1.0` an Authenticode signature through SignPath with manual approval | release pipeline **planned** (release milestone); signing **planned** for `0.1.0` |

## Residual risks (accepted, read-only data)

- Loopback is machine-wide: other user accounts and sessions on the PC can read `/api/stats`.
- Any app on the phone can read `/api/stats` through the forwarding while the cable is in.
- While Pulso keeps an adb server running, every local user can drive it, and through it the
  phone.
- With "Keep the phone screen on" enabled, the phone screen does not turn off or lock while it is
  on USB.

These carry into the security review required before any phase-2 feature that is not read-only
(for example media control buttons).

# Contributing to Pulso

Thanks for helping. Pulso is small, so the rules are short.

## How to contribute

- **Bugs and ideas:** open a [GitHub issue](https://github.com/pulso-stack/pulse/issues). Say what
  you expected, what happened, your OS and, for phone problems, the phone model and Android version.
- **Changes:** open a pull request against `main`. Keep one topic per pull request.
- **Security problems:** do **not** open a public issue. Use the private report described in
  [SECURITY.md](SECURITY.md) ("Report a vulnerability" in the Security tab).

## Requirements for acceptable contributions

A pull request is accepted only when:

- **CI passes** (`.github/workflows/`). That includes:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
    `cargo test --workspace` on Windows, macOS and Linux (`rust-core.yml` and the per-area workflows);
  - the app, the installer, the adb library and the Windows metrics, when the change touches their
    files (`App result`, `Install result`, `adb result`, `Windows metrics result`);
  - `cargo deny` (advisories, licenses, bans, sources) and the structure rules in `tests/ci/policy.sh`;
  - ShellCheck on the macOS scripts and PSScriptAnalyzer on the Windows scripts, using
    `PSScriptAnalyzerSettings.psd1` (`ci.yml`);
  - gitleaks (secret scanning) and zizmor (workflow security).
- **`.ps1` files are UTF-8 with BOM** (Windows PowerShell 5.1 needs it).
- **`index.html` loads nothing external**: no `http(s)://` resources other than `localhost`. The page
  must work offline.
- **No secrets or credentials** are committed: no tokens, keys, passwords or personal data.
- **New GitHub Actions are pinned by full commit SHA** (with the version in a comment) and get only
  the permissions they need (`permissions: {}` at the top, the minimum per job).
- **The security model in [SECURITY.md](SECURITY.md) is kept**: the server listens on localhost only,
  answers only `GET`/`HEAD`, and sends no CORS headers.

## Test policy

This is a rule, not a suggestion:

- **Every new feature or significant change must come with automated tests.** Use Rust tests in the
  crate you change (`crates/*/src` unit tests or `crates/*/tests`), or extend `tests/smoke.ps1` (API
  and security behaviour of the server) or `tests/ui-windows.ps1` (window and tray) when the change is
  in those areas.
- **Bug fixes should include a test that reproduces the bug**, when that is possible.
- **Pull requests without tests may be declined.**

## Running the checks locally

Use the versions pinned in `rust-toolchain.toml` and `mise.toml` (`mise install` sets them up).

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

The server smoke test needs a running server. In one terminal:

```sh
cargo run --locked -p pulso-cli --bin pulso-headless -- --fake-metrics --port 8080
```

Then in another (PowerShell 5.1 or 7):

```powershell
./tests/smoke.ps1 -Url http://localhost:8080
```

`tests/ui-windows.ps1` drives the real window and is meant for the GitHub-hosted Windows runner; the
`App` workflow runs its two parts (`-Part states` and `-Part lifecycle`) side by side. Do not run it on
a computer where you use Pulso: it stops Pulso and deletes its settings.

Fuzz targets live in `fuzz/` (cargo-fuzz, Linux or macOS, nightly). ClusterFuzzLite runs them on
pull requests that touch the parsers and every night. Locally:

```sh
cargo +nightly fuzz run http_request --fuzz-dir fuzz
```

A parser change that handles new untrusted input should get a fuzz target or extend one.

## License

By contributing you agree that your contribution is licensed under the project's
[MIT License](LICENSE).

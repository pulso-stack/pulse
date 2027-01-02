# Security

## Reporting a vulnerability

Please report privately: open the repository's **Security** tab and choose
**Report a vulnerability** (GitHub private vulnerability reporting). Do not open a public issue
for a security problem. You will get an answer from the maintainer; please allow a few days.
A fix is released as a new version and the advisory is published once users can update.
If the **Report a vulnerability** button is not there, open a public issue that only says you
have a security report and asks for a private contact, with no details.

Supported versions: only the latest release. The older PowerShell / Perl scripts in `windows/`
and `macos/` receive no fixes (they are kept for Smart App Control PCs until `1.0.0`).

## Verifying a download

Every release is built by [`.github/workflows/release-rust.yml`](.github/workflows/release-rust.yml)
from a version tag signed with the project's key ([`.github/allowed_signers`](.github/allowed_signers)),
on GitHub-hosted runners. Download the files from the
[Releases page](https://github.com/pulso-stack/pulse/releases) only.

1. **Checksum.** Compare the file with the line for it in `SHA256SUMS.txt`:
   - Windows (PowerShell): `Get-FileHash .\Pulso-X.Y.Z-Windows-Setup.exe -Algorithm SHA256`
   - macOS: `shasum -a 256 Pulso-X.Y.Z-macOS.dmg`
2. **Provenance.** With the [GitHub CLI](https://cli.github.com):
   `gh attestation verify Pulso-X.Y.Z-Windows-Setup.exe --repo pulso-stack/pulse`.
   It proves the file was built by this repository's release workflow from the tagged commit.
   Offline, use the bundle published with the release:
   `gh attestation verify <file> --repo pulso-stack/pulse --bundle Pulso-X.Y.Z.sigstore.json`.
   The same provenance is also published as `Pulso-X.Y.Z.intoto.jsonl` (one Sigstore bundle per
   line, the file name SLSA tools and OpenSSF Scorecard look for); `--bundle` accepts it as well.
3. **SBOM.** `Pulso-X.Y.Z-Windows.spdx.json` (and the macOS one, when the macOS app ships) lists
   every Rust crate compiled into the program, read from the binary itself.
4. **Signature** (from `0.1.0` on; `0.1.0-beta.N` are unsigned): in PowerShell,
   `Get-AuthenticodeSignature .\Pulso-X.Y.Z-Windows-Setup.exe` must say `Valid`, with a signer
   certificate issued to SignPath Foundation. See [CODE_SIGNING.md](CODE_SIGNING.md).

## Security model

The full threat model is in [docs/threat-model.md](docs/threat-model.md). In short:

- **Local server.** The dashboard listens on `127.0.0.1` and `[::1]` only, on one port (8080 or
  the next free one), and answers only `GET`/`HEAD` on `/`, `/index.html` and `/api/stats`. There
  is no endpoint that runs commands, writes files or serves files from disk: the page and the nine
  photos of the Weather card (`/sky/*.webp`, fixed paths) are compiled into the program.
- **Requests from web pages are refused.** Checks run in this order: `Host` must be exactly one
  `localhost` or `localhost:<port>` (else `400`, which also defeats DNS rebinding); method (else
  `405`); an `Origin` header other than `http://localhost:<port>` gives `403`; `Sec-Fetch-Site`
  must be absent, `same-origin` or `none` (another localhost port or another site gives `403`; a
  top-level navigation may open the page, never `/api/stats` or a photo); unknown paths give `404`.
- **Fixed response headers** on every answer: `Cache-Control: no-store`,
  `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
  `Cross-Origin-Resource-Policy: same-origin`, `X-Frame-Options: DENY`, `Connection: close`, and
  never any `Access-Control-*` (CORS) header. The page also carries a strict
  `Content-Security-Policy`: `default-src 'none'`, its one inline script and one style block
  allowed by SHA-256 hash, inline `style=` attributes, requests to and images from its own origin only,
  no base, form or frame. CI loads the page in headless Chrome (desktop and phone viewports) and fails on
  any violation.
- **Limits.** 8 KB of request headers, 2 s per socket read or write, 3 s from accept to the last
  byte, no request bodies, no keep-alive, 4 workers with a queue of 16.
- **Android tools (adb).** An existing copy is reused only if it passes its OS's checks (on
  Windows: Google's signature and a recent version). Otherwise, and only after the user agrees,
  Pulso downloads Google's platform-tools archive from `dl.google.com` over HTTPS, never follows a
  redirect, caps the size and checks size and SHA-256 against a pin compiled into the program
  (`tools/platform-tools.json`) before extracting an allowlist of files. A pin without a SHA-256
  downloads nothing. Besides this, only the optional weather uses the network.
- **Weather (off by default).** Only while the user has it on, Pulso asks two fixed Open-Meteo hosts
  over HTTPS, never follows a redirect, caps the answer at 64 KB and checks every value (range,
  length, no control characters) before it is stored or shown. The page writes the name of the
  city with `textContent`. A request holds rounded coordinates or the searched text, and no
  identifier.
- **adb server is untrusted.** Whatever listens on port 5037 may belong to another user. Every
  read is bounded, the exit status of each phone command is checked, and serials, package names
  and model names must match a strict grammar before use or display.
- **nvidia-smi is signer-pinned.** On Windows, `nvidia-smi.exe` is run only from System32 and
  only if `WinVerifyTrust` accepts its signature: NVIDIA's own embedded signature, or the
  driver catalog signed by "Microsoft Windows Hardware Compatibility Publisher". Revocation is
  checked from the local cache only. A hung `nvidia-smi` is killed after a timeout.
- **Window and tray boundary.** The window shows only pages built into the program, under a
  CSP without inline code or `eval`. It can call exactly four commands, granted only to the
  window labelled `main` and checked again in Rust; every action name and value is validated
  into a closed list. The localhost dashboard has no access to these commands, and the window
  cannot be navigated to it. Device- and log-derived text is written with `textContent` only.
  The tray menu runs inside the same process. A second start of Pulso reaches the running one
  in two ways only. One is the single-instance mechanism, which knows three outcomes: quit, show
  the window, or ignore (a second start at sign-in). The other is a quit channel that carries no
  data: on Windows a named event that only the same user (and administrators) can signal, used
  by `--quit`, the installer and the uninstaller; on macOS a request file in Pulso's own data
  folder, used by `--quit`. The caller waits up to 15 seconds for the running Pulso to end.
- **Phone changes are journaled.** The port forwarding, the stay-awake setting and, only with
  "Keep the phone in landscape" on, the two rotation settings (`accelerometer_rotation` and
  `user_rotation`) are written to a journal before they are applied and undone only if they are
  still Pulso's own (see the
  [README](README.md#what-pulso-changes-on-your-phone-and-how-it-is-undone)). These are the only
  phone settings Pulso writes.
- **DLL planting.** The exe calls `SetDefaultDllDirectories(System32)` first and is linked with
  `/DEPENDENTLOADFLAG:0x800`, because it starts from Downloads (install) and from `%TEMP%`
  (uninstall). That flag does not reach the imports of the System32 DLLs themselves, so
  `powrprof.dll` and `advapi32.dll` are delay-loaded: bound at startup they pulled `umpdc.dll`
  and `cryptbase.dll` from the exe's folder (found by the canary test; 0.1.0-beta.3 is affected).
- **AI coding agents (opt-in).** The Claude Code hook is a command (`pulso --ai-hook`), not
  Claude Code's `http` hook type, so the server stays read-only with no endpoint that accepts
  data. The hook keeps only the event name, the session id (1 to 128 letters, digits, `-`, `_`,
  so it can never name another path), the notification type, whether a subagent sent the event
  and, at the end of a turn, whether the last paragraph of the last answer asks a question (the
  answer is in memory only while the input is parsed, and only the yes or no is used, to choose
  between "waiting" and "done"); the other big fields are skipped while parsing, never buffered. It
  writes `{tool, session, state, since}` atomically to the AI folder, prints nothing, ends with
  exit code 0 (errors are ignored, and a panic is silent and stops inside the program; only a
  crash that cannot be caught, such as a stack overflow, ends it with an error) and records
  nothing while the feature is off in Pulso's own settings. The collector reads that folder
  only while the feature is on; files that are too large, invalid or unknown are ignored, and
  leftover temporary files are swept. Claude Code's `settings.json` is changed only after the
  user presses **Allow
  and turn on**, and only where Claude Code runs the hook with bash (Git Bash on Windows; without
  it Pulso refuses, since PowerShell would not run the entry as written). The entry holds the
  full path of the Pulso program, so Pulso writes it only when it runs from its installed copy
  (the install folder on Windows, an Applications folder on macOS), never from Downloads, a disk
  image or a build folder; the path must be one bash can take in double quotes (a `"`, `$`,
  backquote, `!` or control character is refused, and on macOS a backslash too). Pulso adds and
  removes only entries whose command runs `pulso`/`pulso.exe --ai-hook`, and ends each with
  `>/dev/null 2>&1 || true`: if the program is deleted, or replaced by an older Pulso that refuses the
  flag, the hook stays silent and cannot block a prompt. Pulso keeps everything else (key order
  included), refuses a file it cannot write back exactly apart from its own entries
  (duplicate keys, other spellings of numbers or escapes) and a file that is not a JSON object,
  follows a symbolic link instead of replacing it (a dangling link is refused), re-reads the file
  just before the atomic rename and starts over if it changed. The backups it keeps
  (`claude-settings.orig.json`, the first original, and `claude-settings.backup.json`, the latest)
  are full copies of the settings file and may hold secrets the user put there (environment
  tokens). They sit in Pulso's per-user data folder. On macOS Pulso creates them readable and
  writable by their owner only; on Windows they take the access list of that folder, which by
  default other standard users cannot read. They stay after **Turn off**, and the uninstaller
  removes them with the folder.
- **AI plan usage (opt-in, each tool separately).** `pulso --statusline` keeps only the 5-hour
  and weekly percentages, their reset times and the model name (no paths, session, cost or
  context), prints its line first and stores afterwards, and stores nothing while the switch is
  off. Wrapping the user's own status line, it hands the input on before it looks at it, and
  after a panic it hands on what is left of it. Like the hook it ends with exit code 0, also
  after an error or a panic that can be caught. Pulso starts no process for it: when it wraps
  the user's own status line, the shell Claude Code started runs
  `{ pulso --statusline --pass-through || cat; } | (<user command>)`.
  "Turn off" takes the user's command out of the wrapper; a wrapper edited by hand is never
  rewritten, only replaced by the saved copy of the user's line, or refused. Codex's session logs,
  which hold whole conversations, are not read unless one of two switches is on. For "Show Codex's
  usage limits" (off by default), only the end of the newest files changed in the last 24 hours is
  read (at most 4 MB each), only lines that mention `token_count` are parsed, and only percentages
  and reset times are kept. Unexpected data is shown as "no data". "Show on the phone when Codex
  is working, done or waiting for you" is a separate switch, also off by default. Pulso checks
  the header of each log for subagents, reads the last 4 MB and follows new task events in up to
  12 logs, reading up to 8 MB every 2 seconds. It keeps file positions to resume incomplete lines
  without retaining conversation text. Only the state, its time and a short part of the session id
  are used for the card. No file of Codex is changed.
- **Kiro sessions** are off by default. Once enabled, Pulso reads local session metadata and
  recent events, including those in running WSL distributions. Only the state, age, up to
  eight characters of the session ID and the latest reported turn credits reach the page.
  Pulso does not write to Kiro, read its credentials or send it network requests.
- **Support report.** "Copy report for support" hides the PC name, the user name and most of
  each phone serial.

### Known limits (residual risks)

- Loopback is machine-wide: **other user accounts on the same PC** (fast user switching, Remote
  Desktop) can read `/api/stats`, and **any app on the phone** can read it through the forwarding
  while the cable is in. The data is read-only metrics.
- While Pulso keeps an adb server running, **every local user** can drive it, and through it the
  phone.
- Another program running as the same user is out of scope: it can already do everything Pulso
  can.
- While the phone is on USB with "Keep the phone screen on" enabled, its screen does not turn
  off or lock by itself.
- With "Keep the phone in landscape" enabled, the whole phone is held in landscape with
  auto-rotate off, not only the dashboard, until Pulso quits or the option is turned off. If the
  phone is unplugged first, it stays that way until Pulso sees it again on this PC and puts it
  back, or until the user turns auto-rotate on by hand.

## Claims and the tests that check them

Tests run in GitHub Actions on every pull request, on the branch merged into `main`, and again on
`main` after the merge. `Rust core` always runs everything. `App`, `Install`, `adb` and `Rust metrics
(Windows)` start on every pull request too, and test when it changes a file of their area
(`tests/ci/changed.sh`). Test names are Rust test functions unless noted.

| Claim | Code | Tests | Status |
|---|---|---|---|
| Listens on both loopbacks only | `pulso-core/src/http/listen.rs` | `a_non_loopback_connection_is_refused`, `ipv6_loopback_answers_too`, `both_loopbacks_share_one_port` | implemented |
| Another program cannot take or shadow the port | `listen.rs` | `so_reuseaddr_cannot_take_the_port_over`, `a_listener_on_every_ipv4_address_makes_pulso_move_on`, `a_listener_on_the_ipv6_loopback_makes_pulso_move_on`, `a_later_listener_on_every_address_gets_no_loopback_connection`, `the_listeners_cannot_be_bound_twice` | implemented (Windows binds without `SO_EXCLUSIVEADDRUSE`; see the comment at the top of `listen.rs`) |
| `Host` must be `localhost[:port]` | `http/policy.rs` | `host_variants`, `host_must_be_localhost_with_the_own_port`, `host_is_checked_before_the_method_and_the_method_before_the_path` | implemented |
| Foreign `Origin` refused | `http/policy.rs` | `origin_rules`, `a_foreign_origin_is_forbidden` | implemented |
| `Sec-Fetch-Site` rules, navigation exception for the page only | `http/policy.rs` | `fetch_site_rules`, `a_top_level_navigation_from_another_site_reaches_the_page_only` | implemented |
| `GET`/`HEAD` only, `HEAD` never has a body | `http/policy.rs`, `http/response.rs` | `only_get_and_head_are_allowed`, `head_has_no_body_on_every_status`, `method_not_allowed_lists_the_methods` | implemented |
| Exact routes, no file system | `http/policy.rs` | `routes_are_exact_and_case_sensitive`, `raw_parent_paths_reach_nothing`, `the_page_is_served_byte_for_byte_on_both_routes` | implemented |
| Fixed headers, no CORS | `http/response.rs` | `every_response_has_exactly_the_fixed_header_set`, `no_cors_header_is_ever_sent`, `no_cors_header_is_ever_written` | implemented |
| Page CSP | `http/csp.rs`, `http/response.rs` | `the_page_csp_is_on_by_default_and_complete`; `tests/ci/page-csp.sh` (`Page` workflow: zero violations in headless Chrome, desktop and phone viewports) | implemented |
| Size and time limits | `http/mod.rs`, `http/request.rs` | `oversized_headers_get_431`, `a_silent_connection_is_closed_after_the_read_timeout`, `a_slow_header_drip_is_cut_at_the_deadline`, `a_request_body_is_never_read_as_a_request`, `concurrent_clients_are_all_answered` | implemented |
| Download only from `dl.google.com`, pinned size and SHA-256, safe extraction | `pulso-adb/src/fetch.rs`, `pin.rs`, `extract.rs` | `a_redirect_is_never_followed`, `google_sources_are_https_only`, `a_wrong_hash_is_refused_and_removed`, `an_oversized_download_is_cut_off`, `an_incomplete_pin_makes_no_request`, `zip_slip_is_refused_even_with_a_matching_pin`, `only_the_allowlist_is_extracted` | implemented |
| Weather: off by default, two hosts over HTTPS, no redirect, nothing asked without a city, answers bounded and checked | `pulso-weather/src/http.rs`, `open_meteo.rs`, `service.rs`, `pulso-core/src/weather.rs` | `the_weather_is_off_until_the_user_turns_it_on`, `nothing_is_asked_while_it_is_off_or_has_no_city`, `only_two_hosts_over_https`, `a_request_holds_the_rounded_place_and_nothing_else`, `a_query_value_cannot_add_parameters_or_leave_the_path`, `a_large_or_broken_answer_is_refused`, `a_strange_forecast_is_refused`, `the_weather_arrives_and_leaves_with_the_switch` | implemented |
| Network code only in `fetch.rs` and the weather's `http.rs` | whole workspace | `tests/ci/policy.sh` section "ureq: only crates/pulso-adb/src/fetch.rs and crates/pulso-weather/src/http.rs" | implemented |
| Foreign adb copies are checked | `pulso-adb/src/locate.rs` | `external_windows_copy_needs_signatures_and_version`, `macos_copy_needs_safe_permissions`, `unacceptable_copies_are_skipped` | implemented |
| adb server treated as untrusted | `pulso-adb/src/wire.rs`, `pulso-core/src/validate.rs` | `blocks_are_bounded`, `output_is_bounded`, `messages_are_sanitized`, `missing_or_bad_marker_is_a_failure`, `bad_serials_and_free_text_never_reach_the_server`, `serials_follow_the_grammar`, `model_names_are_kept_or_dropped`, `an_old_or_broken_foreign_server_is_a_conflict_and_is_never_killed` | implemented |
| Phone changes journaled and undone only if still ours | `pulso-adb/src/phone.rs`, `journal.rs` | `a_change_is_journaled_before_it_is_applied`, `a_value_the_user_changed_is_not_restored`, `a_killed_pulso_restores_after_the_restart`, `only_phones_in_the_journal_are_touched`, `an_existing_rule_is_not_ours_and_is_left_in_place`; for the rotation: `a_rotation_change_is_journaled_before_it_is_applied`, `a_rotation_the_user_changed_is_not_restored`, `a_killed_pulso_restores_the_rotation_after_the_restart`, `landscape_off_reads_and_writes_no_rotation` | implemented |
| Top processes: off by default, only program names, processor time and memory; no process is opened, and the list is not asked for while the card is off | `pulso-metrics/src/programs.rs`, `src/windows/programs.rs`, `pulso-core/src/cards.rs` | `the_programs_are_read_only_while_their_card_is_shown`, `every_card_but_the_programs_is_shown_by_default`, `only_a_clean_name_is_shown`, `the_kernel_list_is_read_within_its_bounds`, `usage_is_the_time_since_the_list_before`, `programs_are_optional_and_checked`, `a_hidden_card_sends_no_data` | implemented |
| nvidia-smi signer-pinned | `pulso-metrics/src/windows/trust.rs`, `parse.rs`, `gpu_nvidia_smi.rs` | `captured_nvidia_smi_signer_is_accepted_and_adb_signer_is_not`, `an_os_binary_is_not_accepted_as_nvidia_smi`, `signer_rule`, `the_path_is_in_system32`, `a_hung_program_is_killed_at_the_timeout` | implemented |
| Window: four commands, `main` only, validated actions | `pulso-app/src/commands.rs`, `ipc.rs`, `capabilities/main.json` | `build_script_and_capability_list_the_same_commands`, `values_are_validated`; `--ui-selftest` results `probe_window_denied` and `navigation_to_dashboard_blocked` (`App` workflow) | implemented (macOS self-test not yet run in CI) |
| One PE file, System32-only imports, `DependentLoadFlags 0x800` | `pulso-app/build.rs`, `src/main.rs` | `tests/ci/build-windows.ps1` PE inventory gate (`App` workflow) | implemented |
| DLL canaries beside the Setup exe and the uninstall copy are never loaded | `pulso-install`, `pulso-app/build.rs` (`DependentLoadFlags 0x800`), `src/main.rs` (search-order lock) | `tests/install-windows.ps1` phase "DLL canaries beside Setup and the uninstall copy" (`Install` workflow; canary source `tests/canary/canary.rs`) | implemented |
| Install and uninstall leave nothing behind, refuse reparse points | `pulso-install` (`fsutil.rs`, `windows/paths.rs`, `windows/uninstall.rs`) | `tests/install-windows.ps1` phases "uninstall", "uninstall while Pulso is running", "junction in place of the install directory", "symbolic link in place of the install directory", "links in place of the settings, data and WebView2 folders", "junction inside the data folder" (`Install` workflow) | implemented |
| AI hook keeps only state and time, nothing from the conversation; ids never name a path | `pulso-core/src/ai/hook.rs`, `state.rs`, `reader.rs` | `nothing_from_the_conversation_reaches_the_file`, `the_question_itself_is_not_stored`, `a_turn_that_ends_with_a_question_waits_for_the_user`, `bad_inputs_record_nothing`, `the_hook_command_never_fails`, `an_entry_without_the_guard_is_updated_and_removed`, `invalid_files_are_refused`, `session_ids_follow_the_grammar`, `names_are_built_only_from_valid_ids`, `oversized_and_foreign_files_are_ignored`; `a_subagent_tool_does_not_answer_the_user`, `an_interrupted_tool_ends_the_turn`, `nothing_is_recorded_while_turned_off`, `nothing_is_shown_while_turned_off`, `a_large_input_is_parsed_without_keeping_its_big_fields`, `leftovers_and_all_sessions_can_be_removed`; `a_panic_is_contained` (`pulso-app`); `a_hook_event_reaches_the_page_within_two_seconds` (`pulso-cli`); `tests/ui-windows.ps1` phase "Claude Code hook under Git Bash" (`App` workflow); `tests/install-windows.ps1` phase "Claude Code hook of the installed copy" (`Install` workflow) | implemented |
| Claude Code settings: changed only on request, only Pulso's entries, atomically, user content kept | `pulso-core/src/ai/claude.rs`, `json.rs`, `atomic.rs`, `pulso-app/src/ai_setup.rs`, `pulso-install` (`windows/paths.rs`, `macos/translocation.rs`) | `turning_on_keeps_the_users_hooks_and_unknown_keys`, `turning_on_twice_changes_nothing`, `turning_off_gives_back_the_original_file`, `turning_off_removes_only_pulso_handlers`, `unexpected_shapes_are_refused_without_a_change`, `a_broken_file_is_reported_and_left_alone`, `a_change_made_meanwhile_is_not_overwritten`, `the_file_is_edited_atomically_with_a_backup`, `a_linked_settings_file_stays_a_link` and `a_dangling_link_is_refused` (Unix), `files_that_cannot_be_written_back_exactly_are_refused`, `the_users_empty_containers_stay_after_on_and_off`, `the_setup_is_on_off_or_outdated`, `the_first_original_and_the_latest_backup_are_kept`, `the_copies_of_the_settings_are_readable_by_the_owner_only` (Unix), `program_paths_are_made_shell_safe`, `a_backslash_in_a_name_is_refused_where_it_is_no_separator`, `an_existing_temporary_file_does_not_keep_its_wider_mode` (Unix), `only_the_installed_copy_is_written_into_claude_codes_settings` and `a_test_program_would_not_be_written` (`pulso-app`), `only_an_applications_folder_counts_as_installed` (`pulso-install`; macOS code is not built in CI yet), `without_git_bash_nothing_is_written`, `program_files_come_before_the_path`, `only_the_first_git_on_the_path_counts`, `turn_off_leaves_files_without_pulso_entries_alone`, `a_missing_original_is_recorded_as_absent`, `the_record_belongs_to_one_settings_file` | implemented |
| Codex sessions: a switch of their own, off by default; only state, time and a short id, nothing from the conversation | `pulso-core/src/ai/codex_sessions.rs`, `reader.rs` | `codex_sessions_have_a_switch_of_their_own`, `task_events_give_the_state_and_the_time`, `other_lines_say_nothing`, `a_log_is_followed_as_it_grows`, `a_long_log_is_read_from_its_end`, `subagents_and_closed_sessions_are_left_out`, `a_partial_header_does_not_turn_a_subagent_into_a_main_session`, `a_task_on_the_tail_boundary_survives_a_short_read` | implemented |
| AI plan usage: opt-in per tool, only percentages, reset times and model name; missing is no data, never zero; the user's status line is wrapped, unwrapped in place, never rewritten when edited by hand | `pulso-core/src/ai/statusline.rs`, `usage.rs`, `codex.rs`, `reader.rs`, `claude.rs` | `only_the_counters_and_the_model_are_kept`, `missing_limits_are_no_data`, `odd_values_are_dropped`, `pass_through_hands_the_input_on_unchanged`, `nothing_is_stored_while_turned_off`, `an_idle_session_does_not_lower_fresh_numbers`, `resets_are_counted_down_and_passed_windows_dropped`, `other_lines_are_no_data`, `windows_are_sorted_by_their_length`, `codex_is_read_only_while_its_switch_is_on`, `the_users_status_line_is_wrapped_and_unwrapped_in_place`, `a_wrapper_edited_by_hand_is_never_rewritten`, `the_saved_copy_is_deleted_only_once_used_or_empty`, `turning_usage_on_and_off_restores_the_file`, `only_one_pulso_program_word_unwraps`, `commands_that_break_inside_the_wrapper_are_not_wrapped`, `this_exe_is_pulso_under_any_name`, `a_plan_upgrade_lowers_the_use_once_it_holds`, `another_account_with_an_earlier_reset_is_taken_once_it_holds`, `without_reset_times_the_new_value_wins`, `steady_numbers_get_a_fresh_time_once_a_minute`, `fractional_resets_are_rounded`; `claude_usage_from_the_status_line_reaches_the_page` (`pulso-cli`); `tests/ui-windows.ps1` phase "Claude Code hook under Git Bash" | implemented |
| Support report redaction | `pulso-app/src/actions.rs` | `reports_hide_serials` | implemented |
| No `unsafe` in the server and adb crates | `pulso-core`, `pulso-adb` | `#![forbid(unsafe_code)]` (compiler) | implemented |
| Untrusted input never panics the parsers (HTTP request head and policy, adb wire and shell output, phone journal, platform-tools zip, AI hook and status line input, Codex log lines, Claude Code settings) | `pulso-core`, `pulso-adb` | fuzz targets in `fuzz/` (`http_request`, `adb_output`, `journal`, `extract_zip`, `ai_input`), run by ClusterFuzzLite on pull requests and nightly (`cflite-pr.yml`, `cflite-batch.yml`); crashes go to code scanning | implemented |

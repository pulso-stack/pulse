//! Pulso: the shipped binary (`pulso` / `pulso.exe`), Windows and macOS only.
//!
//! The mode is decided from the command line before Tauri starts (plan 3.2, `mode.rs`):
//! the tray app (`--autostart`, `--show-window`), `--headless`, `--quit`,
//! `--ui-selftest <out.json>`, and `--install` / `--uninstall`, which call `pulso-install`.
//! `--ai-hook` (a Claude Code hook event) and `--statusline` (Claude Code's status line) run
//! before the log and Tauri and always exit with 0; the hook prints nothing.
//! On Windows a plain launch of an exe that is not the installed copy is the installer
//! (plan 3.2), unless a running Pulso was started from that very file (then it is a second
//! launch). On Windows the DLL search order is locked to System32 before anything else runs
//! (plan 3.6 item 15).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "macos"))]
mod actions;
#[cfg(any(windows, target_os = "macos"))]
mod ai_setup;
#[cfg(any(windows, target_os = "macos"))]
mod app;
#[cfg(any(windows, target_os = "macos"))]
mod commands;
#[cfg(any(windows, target_os = "macos"))]
mod ipc;
#[cfg(any(windows, target_os = "macos"))]
mod lifecycle;
#[cfg(any(windows, target_os = "macos"))]
mod mode;
#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(any(windows, target_os = "macos"))]
mod opener;
#[cfg(any(windows, target_os = "macos"))]
mod panic;
#[cfg(any(windows, target_os = "macos"))]
mod phone_loop;
#[cfg(any(windows, target_os = "macos"))]
mod selftest;
#[cfg(any(windows, target_os = "macos"))]
mod status;
#[cfg(any(windows, target_os = "macos"))]
mod tray;
#[cfg(any(windows, target_os = "macos"))]
mod window;

use std::process::ExitCode;

#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::{AtomicU8, Ordering};

/// Outcome of the DLL search-order lock: 0 not applicable, 1 applied, 2 failed.
#[cfg(any(windows, target_os = "macos"))]
static DLL_POLICY: AtomicU8 = AtomicU8::new(0);

/// The DLL search-order lock in words, for the self-test report.
#[cfg(any(windows, target_os = "macos"))]
fn dll_policy() -> &'static str {
    match DLL_POLICY.load(Ordering::SeqCst) {
        1 => "applied",
        2 => "failed",
        _ => "not-applicable",
    }
}

#[cfg(windows)]
mod dll {
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetDefaultDllDirectories(directory_flags: u32) -> i32;
    }

    /// Restricts every later `LoadLibrary` without an explicit search flag to System32.
    pub fn apply() -> bool {
        // SAFETY: plain Win32 call with a constant flag; no pointers involved.
        unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0 }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn main() -> ExitCode {
    // First thing on Windows, before anything can load a DLL by name.
    #[cfg(windows)]
    DLL_POLICY.store(if dll::apply() { 1 } else { 2 }, Ordering::SeqCst);
    // The two modes Claude Code starts must stay silent from the first line on.
    let quiet = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--ai-hook" || arg == "--statusline");
    match quiet {
        true => panic::silence(),
        false => panic::install(),
    }
    ExitCode::from(desktop::run())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> ExitCode {
    eprintln!("pulso: the desktop app is built for Windows and macOS only");
    ExitCode::FAILURE
}

#[cfg(any(windows, target_os = "macos"))]
mod desktop {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::Duration;

    use pulso_core::ai::{AiReader, AiSwitches, codex};
    use pulso_core::cards::{self, CardSwitches};
    use pulso_core::config::Config;
    use pulso_core::headless::{self, HeadlessParts, Running, StopFlag};
    use pulso_core::logging;
    use pulso_core::paths::{self, AppPaths};
    use pulso_core::status::status_channel;
    use pulso_install::quit_channel::QUIT_WAIT;
    use pulso_install::{InstallError, InstallOptions, InstallOutcome, UninstallStage};

    use crate::app;
    use crate::mode::{self, EXIT_FAILURE, EXIT_NOT_IMPLEMENTED, EXIT_OK, EXIT_USAGE, Mode};
    use crate::mode::{Overrides, Start};
    use crate::phone_loop::{AdbPhoneLoop, PhoneSettings, Places, PollSource};
    use crate::selftest;

    fn arguments() -> Option<Vec<String>> {
        std::env::args_os()
            .skip(1)
            .map(|arg| arg.into_string().ok())
            .collect()
    }

    /// A command line that is not understood. Claude Code's hook must not notice even that (a
    /// later Pulso may have written an entry with more arguments): it stays silent, takes its
    /// input and ends with exit code 0.
    fn bad_usage(message: &str) -> u8 {
        if std::env::args_os().skip(1).any(|arg| arg == "--ai-hook") {
            crate::panic::contained(|| {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            });
            return EXIT_OK;
        }
        eprintln!("pulso: {message}");
        EXIT_USAGE
    }

    /// Runs the mode of this command line and returns the exit code.
    pub fn run() -> u8 {
        let Some(args) = arguments() else {
            return bad_usage("arguments must be valid Unicode");
        };
        let mode = match mode::parse(&args) {
            Ok(mode) => mode,
            Err(message) => return bad_usage(&message),
        };
        match mode {
            Mode::AiHook => return ai_hook(),
            Mode::StatusLine { pass_through } => return status_line(pass_through),
            _ => {}
        }
        let paths = match paths::app_paths() {
            Ok(paths) => paths,
            Err(error) => {
                eprintln!("pulso: {error}");
                return EXIT_FAILURE;
            }
        };
        // Stage 2 of the uninstall deletes the log folder: it must not hold a file there.
        let stage2 = matches!(mode, Mode::Uninstall { stage2: true, .. });
        let log = match stage2 {
            true => None,
            false => match logging::init(&paths.log_dir, cfg!(debug_assertions)) {
                Ok(handle) => Some(handle),
                Err(error) => {
                    eprintln!("pulso: {error}");
                    None
                }
            },
        };
        log::info!("Pulso {} ({mode:?})", env!("CARGO_PKG_VERSION"));
        let code = match mode {
            Mode::App {
                start: Start::Normal,
                overrides,
            } if overrides == Overrides::default() && pulso_install::should_self_install() => {
                log::info!("Pulso: started outside the install folder; installing");
                install(false)
            }
            Mode::App { start, overrides } => app::run(paths, start, overrides, None, None, false),
            Mode::UiSelftest(options) => {
                let scenario = match options.state.as_deref() {
                    None => None,
                    Some(key) => match selftest::scenario(key) {
                        Some(scenario) => Some(scenario),
                        None => {
                            log::error!("unknown --ui-state {key}");
                            return EXIT_USAGE;
                        }
                    },
                };
                let overrides = Overrides::default();
                app::run(
                    paths,
                    Start::ShowWindow,
                    overrides,
                    Some(options),
                    scenario,
                    false,
                )
            }
            Mode::Headless { overrides } => run_headless(&paths, &overrides),
            Mode::Quit => quit_running(paths),
            Mode::Install { quiet } => install(quiet),
            Mode::Uninstall { stage2, quiet } => uninstall(stage2, quiet),
            Mode::AiHook => ai_hook(),
            Mode::StatusLine { pass_through } => status_line(pass_through),
        };
        log::info!("Pulso: exit code {code}");
        if let Some(log) = &log {
            log.flush();
        }
        code
    }

    /// `--ai-hook`: records one Claude Code hook event (`pulso_core::ai::hook`). No log, no
    /// window, no output and always exit code 0, so a hook can never disturb Claude Code: a
    /// panic is silent and stops here too (`panic::silence`, `panic::contained`).
    fn ai_hook() -> u8 {
        crate::panic::silence();
        let fine = crate::panic::contained(|| {
            let input = std::io::stdin().lock();
            let now = pulso_core::ai::unix_now();
            match paths::app_paths() {
                Ok(paths) => {
                    // Off in Pulso's settings (or unreadable settings): record nothing.
                    let config = Config::load(&paths.config_file());
                    let enabled = config.is_ok_and(|config| config.ai_waiting);
                    pulso_core::ai::hook::run(input, &paths.ai_dir(), now, enabled);
                }
                Err(_) => {
                    let mut input = input;
                    let _ = std::io::copy(&mut input, &mut std::io::sink());
                }
            }
        });
        if !fine {
            // Claude Code may still be writing the event: take the rest, as the normal path does.
            crate::panic::contained(|| {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            });
        }
        EXIT_OK
    }

    /// `--statusline [--pass-through]`: Claude Code's status line bridge
    /// (`pulso_core::ai::statusline`). Prints the status line (or, wrapping the user's own
    /// command, the unchanged input), then keeps the plan usage numbers while "Show Claude
    /// Code's usage limits" is on. No log, always exit code 0. A panic is silent and stops
    /// here. Wrapping the user's command, the input is handed on before Pulso looks at it, and
    /// after a panic whatever is left of it is handed on too: with exit code 0 the `|| cat` of
    /// the wrapper does not run.
    fn status_line(pass_through: bool) -> u8 {
        crate::panic::silence();
        let fine = crate::panic::contained(move || {
            let input = std::io::stdin().lock();
            let output = std::io::stdout().lock();
            let now = pulso_core::ai::unix_now();
            match paths::app_paths() {
                Ok(paths) => {
                    let config = Config::load(&paths.config_file());
                    let enabled = config.is_ok_and(|config| config.ai_usage);
                    let dir = paths.ai_dir();
                    pulso_core::ai::statusline::run(
                        input,
                        output,
                        &dir,
                        now,
                        pass_through,
                        enabled,
                    );
                }
                Err(_) if pass_through => {
                    let (mut input, mut output) = (input, output);
                    let _ = std::io::copy(&mut input, &mut output);
                }
                Err(_) => {}
            }
        });
        if !fine && pass_through {
            // Before the hand-over this is the whole input; after it, nothing is left.
            crate::panic::contained(|| {
                let mut output = std::io::stdout().lock();
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut output);
            });
        }
        EXIT_OK
    }

    /// `--quit`: the quit channel of `pulso-install`; where it is unavailable, the
    /// single-instance plugin carries `--quit` to the running app (and a run without one ends
    /// at once).
    fn quit_running(paths: AppPaths) -> u8 {
        match pulso_install::quit_channel::request_quit(QUIT_WAIT) {
            Ok(true) => EXIT_OK,
            Ok(false) => EXIT_FAILURE,
            Err(error) => {
                log::info!("quit channel unavailable ({error}); using the single-instance channel");
                app::run(
                    paths,
                    Start::Autostart,
                    Overrides::default(),
                    None,
                    None,
                    true,
                )
            }
        }
    }

    /// Exit code of a failed install or uninstall step.
    fn failure_code(error: &InstallError) -> u8 {
        match error {
            InstallError::NotImplemented(_) => EXIT_NOT_IMPLEMENTED,
            _ => EXIT_FAILURE,
        }
    }

    fn install(quiet: bool) -> u8 {
        let options = InstallOptions {
            autostart: true,
            quiet,
        };
        match pulso_install::install(options) {
            Ok(InstallOutcome::Installed | InstallOutcome::AlreadyInstalled) => EXIT_OK,
            Ok(InstallOutcome::Cancelled) => EXIT_FAILURE,
            Err(error) => {
                log::error!("install: {error}");
                failure_code(&error)
            }
        }
    }

    fn uninstall(stage2: bool, quiet: bool) -> u8 {
        let stage = match stage2 {
            true => UninstallStage::Stage2,
            false => UninstallStage::Start,
        };
        if quiet {
            log::info!("uninstall: quiet");
        }
        match pulso_install::uninstall_with(stage, quiet) {
            Ok(()) => EXIT_OK,
            Err(error) => {
                log::error!("uninstall: {error}");
                failure_code(&error)
            }
        }
    }

    /// `--headless`: server, collector and phone loop, no UI, until the quit channel (M7)
    /// or the process ends.
    fn run_headless(paths: &AppPaths, overrides: &Overrides) -> u8 {
        let mut config = Config::load(&paths.config_file()).unwrap_or_else(|error| {
            log::warn!("the settings file could not be read ({error}); using the defaults");
            Config::default()
        });
        overrides.apply(&mut config);
        let consent = match (pulso_adb::pin::compiled(), &config.adb_consent_version) {
            (Ok(pins), Some(accepted)) => pins.version == *accepted,
            _ => false,
        };
        let running: Arc<Mutex<Option<Running>>> = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&running);
        let polls: PollSource = Arc::new(move || {
            let running = shared.lock().ok()?;
            running.as_ref().map(Running::polls)
        });
        // Commands never arrive in this mode; the sender stays alive so the loop waits.
        let (_commands_tx, commands) = mpsc::channel();
        let phone = AdbPhoneLoop::new(
            PhoneSettings {
                serial: config.serial.clone(),
                browser: config.browser.clone(),
                keep_awake: config.keep_awake,
                keep_landscape: config.keep_landscape,
                keep_phone: config.keep_phone,
                consent,
                user_folder: None,
            },
            Places::in_data_dir(&paths.data_dir),
            commands,
            Arc::default(),
            polls,
            pulso_install::listener_owner(),
            Box::new(pulso_adb::fetch::PinOnly),
        );
        let (status, statuses) = status_channel();
        let logger = thread::Builder::new()
            .name("pulso-status".to_string())
            .spawn(move || {
                for status in statuses {
                    log::info!("status: {status:?}");
                }
            });
        if let Err(error) = logger {
            log::warn!("status log thread: {error}");
        }
        let stop: StopFlag = Arc::new(AtomicBool::new(false));
        let quit_flag = Arc::clone(&stop);
        let registration = pulso_install::quit_channel::listen(Box::new(move || {
            quit_flag.store(true, Ordering::SeqCst)
        }));
        let _registration = match registration {
            Ok(registration) => registration,
            Err(error) => {
                log::info!("quit channel unavailable ({error})");
                None
            }
        };
        let ai_switches = AiSwitches::new(config.ai_waiting, config.ai_usage, config.ai_codex);
        ai_switches.set_codex_sessions(config.ai_codex_sessions);
        ai_switches.set_kiro(config.ai_kiro);
        let card_switches = CardSwitches::new(&config.cards);
        card_switches.set_theme(config.theme);
        card_switches.set_order(config.card_order);
        card_switches.set_clock_shape(config.clock_shape);
        card_switches.set_ai_shape(config.ai_shape);
        card_switches.set_boxes(config.card_boxes.clone());
        // No weather here: without the tray icon nobody sees that Pulso uses the network.
        let parts = HeadlessParts {
            config,
            sampler: cards::with_cards(
                pulso_core::ai::with_reader(
                    pulso_metrics::system_sampler(&card_switches),
                    AiReader::new(paths.ai_dir())
                        .with_switches(ai_switches)
                        .with_codex(codex::home())
                        .with_kiro(pulso_install::kiro_homes),
                ),
                card_switches,
            ),
            phone: Some(Box::new(phone)),
            status,
            stop: Arc::clone(&stop),
        };
        match headless::start(parts) {
            Ok(started) => {
                log::info!("Pulso: server at http://localhost:{}/", started.port());
                if let Ok(mut slot) = running.lock() {
                    *slot = Some(started);
                }
            }
            Err(error) => {
                log::error!("the dashboard could not start: {error}");
                return EXIT_FAILURE;
            }
        }
        while !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
        }
        let taken = running.lock().ok().and_then(|mut slot| slot.take());
        if let Some(started) = taken {
            started.shutdown();
        }
        EXIT_OK
    }
}

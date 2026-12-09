//! Quit and second launch (plan 3.3, 4.4).
//!
//! Quit (tray, window, `pulso --quit`, the quit channel of M7) never blocks the event loop:
//! a worker stops accepting connections, lets the phone loop put the phone back (bounded by
//! `phone_loop::RESTORE_BUDGET`), stops Pulso's own adb server, then ends the event loop.
//! Whatever is still running after [`QUIT_BUDGET`] is abandoned: Quit always returns in
//! under 10 s, even with a hung adb server.

use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::headless::Running;
use tauri::{AppHandle, Manager};

use crate::app::AppCore;
use crate::mode::{self, SecondLaunch};
use crate::{tray, window};

/// Longest time Quit waits for the workers (plan 4.4: restore bounded by 10 s).
pub const QUIT_BUDGET: Duration = Duration::from_millis(9_500);

/// Called in the running instance when Pulso is started again.
pub fn on_second_launch(app: &AppHandle, args: Vec<String>, _cwd: String) {
    match mode::second_launch(&args) {
        SecondLaunch::Quit => {
            log::info!("lifecycle: second launch asks to quit");
            quit(app);
        }
        SecondLaunch::Ignore => log::info!("lifecycle: second launch at sign-in ignored"),
        SecondLaunch::ShowWindow => {
            log::info!("lifecycle: second launch shows the window");
            window::show(app);
        }
    }
}

/// Puts the phone back, stops everything and ends the app. Safe to call more than once.
pub fn quit(app: &AppHandle) {
    quit_with(app, 0);
}

/// [`quit`] with an exit code (the self-test exits with 1 when a check failed).
pub fn quit_with(app: &AppHandle, code: i32) {
    let core: Arc<AppCore> = app.state::<Arc<AppCore>>().inner().clone();
    if !core.begin_quit() {
        return;
    }
    log::info!("lifecycle: quit requested");
    tray::refresh(app);
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("pulso-quit".to_string())
        .spawn(move || {
            if let Some(running) = core.take_running() {
                shutdown_bounded(running);
            }
            app.exit(code);
        });
    if let Err(error) = spawned {
        log::error!("lifecycle: quit thread failed ({error}); exiting now");
        std::process::exit(0);
    }
}

/// Stops the workers, waiting at most [`QUIT_BUDGET`]; true when they stopped in time.
fn shutdown_bounded(running: Running) -> bool {
    let started = Instant::now();
    let (done, finished) = mpsc::channel();
    let stopper = thread::Builder::new()
        .name("pulso-shutdown".to_string())
        .spawn(move || {
            running.shutdown();
            let _ = done.send(());
        });
    if let Err(error) = stopper {
        log::warn!("lifecycle: shutdown thread failed: {error}");
        return false;
    }
    match finished.recv_timeout(QUIT_BUDGET) {
        Ok(()) => {
            let elapsed = started.elapsed().as_millis();
            log::info!("lifecycle: stopped in {elapsed} ms");
            true
        }
        Err(_) => {
            log::warn!("lifecycle: the workers did not stop in time");
            false
        }
    }
}

/// Registers with the quit channel of `pulso-install` (M7), used by `--quit`, the installer
/// and the uninstaller before Tauri is involved. Until M7 the single-instance plugin carries
/// `--quit` instead.
pub fn register_quit_channel(app: &AppHandle, core: &AppCore) {
    let handle = app.clone();
    let on_quit = Box::new(move || quit(&handle));
    match pulso_install::quit_channel::listen(on_quit) {
        Ok(Some(registration)) => core.keep_registration(registration),
        Ok(None) => log::warn!("lifecycle: another Pulso holds the quit channel"),
        Err(error) => log::info!("lifecycle: quit channel unavailable ({error})"),
    }
}

/// The event loop ended.
pub fn on_exit(app: &AppHandle) {
    let core = app.state::<Arc<AppCore>>();
    if let Some(running) = core.take_running() {
        // Only reached when the loop ended without Quit (for example a session end).
        log::warn!("lifecycle: the event loop ended while the workers ran");
        shutdown_bounded(running);
    }
    log::info!("lifecycle: event loop ended");
}

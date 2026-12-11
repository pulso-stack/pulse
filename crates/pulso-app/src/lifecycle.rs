//! Quit and second launch (plan 3.3, 4.4).
//!
//! Quit (tray, window, `pulso --quit`, the quit channel of M7) never blocks the event loop:
//! a worker stops accepting connections, lets the phone loop put the phone back (bounded by
//! `phone_loop::RESTORE_BUDGET`), stops Pulso's own adb server, then ends the event loop.
//! Whatever is still running after [`QUIT_BUDGET`] is abandoned: Quit always returns in
//! under 10 s, even with a hung adb server. When the event loop has not taken the exit
//! request [`EXIT_GRACE`] after that (a window still being built holds it), or has not ended
//! [`TEARDOWN_GRACE`] after taking it, the worker ends the process itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Longest time the event loop gets to take the exit request. It takes it only between two
/// events, and building the window keeps it inside one event until WebView2 is ready, which
/// can take tens of seconds on a cold start.
pub const EXIT_GRACE: Duration = Duration::from_millis(2_500);

/// Extra time for the teardown (windows, webviews, tray) once the event loop took the exit
/// request. [`QUIT_BUDGET`] + [`EXIT_GRACE`] + this stays below
/// [`pulso_install::quit_channel::QUIT_WAIT`], what `--quit`, the installer and the
/// uninstaller wait.
pub const TEARDOWN_GRACE: Duration = Duration::from_millis(2_000);

/// Set once the event loop took the exit request (see [`on_exit_taken`]).
static EXIT_TAKEN: AtomicBool = AtomicBool::new(false);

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
            end_process_late(code);
        });
    if let Err(error) = spawned {
        log::error!("lifecycle: quit thread failed ({error}); exiting now");
        end_process(code);
    }
}

/// The event loop took the exit request (`RunEvent::ExitRequested` with a code).
pub fn on_exit_taken() {
    EXIT_TAKEN.store(true, Ordering::SeqCst);
}

/// Called on the quit worker after `AppHandle::exit`; never returns.
/// A normal exit ends the process from `main` while this thread sleeps. When the event loop
/// has not taken the request after [`EXIT_GRACE`], it is stuck in one event (a window still
/// being built); when it took it but is still tearing down after [`TEARDOWN_GRACE`] more, the
/// teardown hangs. Either way the process ends here.
///
/// Ending it here skips the event loop's own cleanup: the tray icon is not removed and stays
/// in the notification area until the pointer passes over it. Removing it from this thread
/// is not possible (tray-icon's handle is `Rc`-based and lives on the main thread).
fn end_process_late(code: i32) -> ! {
    thread::sleep(EXIT_GRACE);
    if !EXIT_TAKEN.load(Ordering::SeqCst) {
        log::warn!(
            "lifecycle: the event loop did not take the exit within {} ms; ending the process",
            EXIT_GRACE.as_millis()
        );
        end_process(code);
    }
    thread::sleep(TEARDOWN_GRACE);
    log::warn!(
        "lifecycle: the teardown did not end within {} ms; ending the process",
        TEARDOWN_GRACE.as_millis()
    );
    end_process(code);
}

/// Flushes the log and ends the process with `code`.
fn end_process(code: i32) -> ! {
    log::logger().flush();
    std::process::exit(code);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `--quit`, the installer and the uninstaller wait `QUIT_WAIT` for the running Pulso to
    /// end; the slowest Quit (workers abandoned, then a hung teardown) must end before that.
    #[test]
    fn quit_ends_before_the_callers_give_up() {
        let slowest = QUIT_BUDGET + EXIT_GRACE + TEARDOWN_GRACE;
        assert!(
            slowest < pulso_install::quit_channel::QUIT_WAIT,
            "{slowest:?}"
        );
    }
}

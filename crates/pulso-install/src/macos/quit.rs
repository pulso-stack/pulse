//! Quit channel of macOS, minimal until M8: the running Pulso holds an exclusive lock on
//! `pulso-running.lock` in its data folder; another process asks it to quit by creating
//! `pulso-quit.request` next to it, which the running Pulso polls for. (The plan's SIGTERM
//! variant needs a signal-safe hand-off; a file needs no `unsafe` and no pid check.)

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::InstallError;
use crate::quit_channel::QuitHandler;

const LOCK_FILE: &str = "pulso-running.lock";
const REQUEST_FILE: &str = "pulso-quit.request";
const POLL: Duration = Duration::from_millis(250);

/// The locked file; the lock is released when the file is closed.
#[derive(Debug)]
pub struct Registration {
    _lock: File,
    stopped: Arc<AtomicBool>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

fn data_dir() -> Result<PathBuf, InstallError> {
    pulso_core::paths::app_paths()
        .map(|paths| paths.data_dir)
        .map_err(|error| InstallError::Message(error.to_string()))
}

fn open_lock(create: bool) -> Result<Option<File>, InstallError> {
    let dir = data_dir()?;
    if create {
        std::fs::create_dir_all(&dir)?;
    }
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(dir.join(LOCK_FILE))
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallError::Io(error)),
    }
}

/// Registers this process as the running Pulso.
pub fn listen(on_quit: QuitHandler) -> Result<Option<Registration>, InstallError> {
    let Some(mut lock) = open_lock(true)? else {
        return Err(InstallError::Message(
            "the lock file could not be created".to_string(),
        ));
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(InstallError::Io(error)),
    }
    lock.set_len(0)?;
    writeln!(lock, "{}", std::process::id())?;
    let request = data_dir()?.join(REQUEST_FILE);
    let _ = std::fs::remove_file(&request);
    let stopped = Arc::new(AtomicBool::new(false));
    let watcher_stopped = Arc::clone(&stopped);
    thread::Builder::new()
        .name("pulso-quit-channel".to_string())
        .spawn(move || {
            while !watcher_stopped.load(Ordering::SeqCst) {
                if request.exists() {
                    let _ = std::fs::remove_file(&request);
                    log::info!("quit channel: quit requested by another process");
                    on_quit();
                    return;
                }
                thread::sleep(POLL);
            }
        })
        .map_err(InstallError::Io)?;
    Ok(Some(Registration {
        _lock: lock,
        stopped,
    }))
}

/// True when another process holds the lock.
pub fn is_running() -> bool {
    let Ok(Some(file)) = open_lock(false) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Asks the running Pulso to quit; `Ok(true)` once none is left, `Ok(false)` on timeout.
pub fn request_quit(timeout: Duration) -> Result<bool, InstallError> {
    if !is_running() {
        return Ok(true);
    }
    std::fs::write(data_dir()?.join(REQUEST_FILE), b"quit\n")?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_running() {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(!is_running())
}

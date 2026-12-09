//! Quit channel of Windows (plan 2, "Single instance"): the named mutex `Local\Pulso-running`
//! marks the running Pulso and the named auto-reset event `Local\Pulso-quit` asks it to quit.
//! Both live in the session namespace, so only the same user's session can reach them.
//!
//! The running Pulso also holds `Local\Pulso-exe-<hash of its exe path>`, so a second
//! launch of the very same exe can be told apart from a newer Setup exe (`main` uses it to
//! decide between "show the window" and "install").

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::ffi::{self, Handle, wide};
use crate::error::InstallError;
use crate::quit_channel::QuitHandler;

const RUNNING_MUTEX: &str = r"Local\Pulso-running";
const QUIT_EVENT: &str = r"Local\Pulso-quit";
const EXE_MUTEX_PREFIX: &str = r"Local\Pulso-exe-";

/// True once this process holds the quit channel.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// A kernel handle closed on drop.
struct OwnedHandle(Handle);

// SAFETY: a kernel handle is a process-wide value; closing it from another thread is fine.
unsafe impl Send for OwnedHandle {}
// SAFETY: the handle is only read (passed by value to thread-safe kernel calls).
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by a successful Create/Open call and is closed
        // exactly once, here.
        unsafe {
            ffi::CloseHandle(self.0);
        }
    }
}

impl std::fmt::Debug for OwnedHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnedHandle")
    }
}

/// What keeps this process registered as the running Pulso.
#[derive(Debug)]
pub struct Registration {
    _running: OwnedHandle,
    _exe: Option<OwnedHandle>,
    stopped: Arc<AtomicBool>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        LISTENING.store(false, Ordering::SeqCst);
    }
}

/// FNV-1a (64 bit) of the lower-cased path: a stable, short mutex name for an exe path.
fn exe_mutex_name(exe: &Path) -> String {
    let text = exe.to_string_lossy().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{EXE_MUTEX_PREFIX}{hash:016x}")
}

fn canonical(exe: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf())
}

/// Creates a named mutex (not owned); the flag is true when it already existed.
fn create_mutex(name: &str) -> Result<(OwnedHandle, bool), InstallError> {
    let name_w = wide(name);
    // SAFETY: `name_w` is NUL-terminated; null security attributes are allowed.
    let (handle, error) = unsafe {
        let handle = ffi::CreateMutexW(std::ptr::null(), 0, name_w.as_ptr());
        (handle, ffi::GetLastError())
    };
    if handle.is_null() {
        return Err(InstallError::Message(format!(
            "cannot create {name}: error {error}"
        )));
    }
    Ok((OwnedHandle(handle), error == ffi::ERROR_ALREADY_EXISTS))
}

/// True when a named mutex exists right now (the handle is closed again at once).
pub fn mutex_exists(name: &str) -> bool {
    let name_w = wide(name);
    // SAFETY: `name_w` is NUL-terminated; a returned handle is closed by `OwnedHandle`.
    let handle = unsafe { ffi::OpenMutexW(ffi::SYNCHRONIZE, 0, name_w.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    drop(OwnedHandle(handle));
    true
}

/// Registers this process as the running Pulso.
pub fn listen(on_quit: QuitHandler) -> Result<Option<Registration>, InstallError> {
    let (running, existed) = create_mutex(RUNNING_MUTEX)?;
    if existed {
        return Ok(None);
    }
    let event_name = wide(QUIT_EVENT);
    // SAFETY: `event_name` is NUL-terminated; auto-reset, initially not signalled.
    let event = unsafe { ffi::CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
    if event.is_null() {
        return Err(InstallError::Message(format!("cannot create {QUIT_EVENT}")));
    }
    let event = OwnedHandle(event);
    let exe = match std::env::current_exe() {
        Ok(path) => create_mutex(&exe_mutex_name(&canonical(&path)))
            .ok()
            .map(|(handle, _)| handle),
        Err(_) => None,
    };
    let stopped = Arc::new(AtomicBool::new(false));
    let watcher_stopped = Arc::clone(&stopped);
    thread::Builder::new()
        .name("pulso-quit-channel".to_string())
        .spawn(move || {
            // SAFETY: the event handle is owned by this thread and stays open while it waits.
            let woke = unsafe { ffi::WaitForSingleObject(event.0, ffi::INFINITE) };
            if woke == ffi::WAIT_OBJECT_0 && !watcher_stopped.load(Ordering::SeqCst) {
                log::info!("quit channel: quit requested by another process");
                on_quit();
            }
            drop(event);
        })
        .map_err(InstallError::Io)?;
    LISTENING.store(true, Ordering::SeqCst);
    Ok(Some(Registration {
        _running: running,
        _exe: exe,
        stopped,
    }))
}

/// True when this very process holds the quit channel (the in-app uninstall).
pub fn listening_here() -> bool {
    LISTENING.load(Ordering::SeqCst)
}

/// True when a Pulso holds the quit channel.
pub fn is_running() -> bool {
    mutex_exists(RUNNING_MUTEX)
}

/// True when a running Pulso was started from exactly this exe file.
pub fn exe_is_running(exe: &Path) -> bool {
    mutex_exists(&exe_mutex_name(&canonical(exe)))
}

/// Asks the running Pulso to quit; `Ok(true)` once none is left, `Ok(false)` on timeout.
pub fn request_quit(timeout: Duration) -> Result<bool, InstallError> {
    let deadline = Instant::now() + timeout;
    if !is_running() {
        return Ok(true);
    }
    let event_name = wide(QUIT_EVENT);
    let mut signalled = false;
    while Instant::now() < deadline {
        if !is_running() {
            return Ok(true);
        }
        if !signalled {
            // SAFETY: `event_name` is NUL-terminated; a returned handle is closed by
            // `OwnedHandle` right after SetEvent.
            let event = unsafe { ffi::OpenEventW(ffi::EVENT_MODIFY_STATE, 0, event_name.as_ptr()) };
            if !event.is_null() {
                let event = OwnedHandle(event);
                // SAFETY: valid event handle opened with EVENT_MODIFY_STATE.
                signalled = unsafe { ffi::SetEvent(event.0) } != 0;
                if signalled {
                    log::info!("quit channel: asked the running Pulso to quit");
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(!is_running())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_mutex_names_are_stable_and_case_insensitive() {
        let a = exe_mutex_name(Path::new(r"C:\Users\X\pulso.exe"));
        let b = exe_mutex_name(Path::new(r"c:\users\x\PULSO.EXE"));
        assert_eq!(a, b);
        assert!(a.starts_with(EXE_MUTEX_PREFIX));
        assert_eq!(a.len(), EXE_MUTEX_PREFIX.len() + 16);
    }
}

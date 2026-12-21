//! The WSL distributions running now, from `wsl.exe` (`pulso_core::ai::wsl` reads its output).

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Seconds `wsl.exe` may take to list the running distributions.
const LIST_TIMEOUT_SECS: u64 = 5;

/// Most bytes of `wsl.exe`'s output read.
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;

/// `CREATE_NO_WINDOW`: a console program started by the window must not flash a console.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The distributions running now: `%SystemRoot%\System32\wsl.exe --list --running --quiet`,
/// with no window and at most 5 seconds. Listing does not start any distribution. Empty when
/// none runs, when WSL is missing or when `wsl.exe` fails.
pub fn running() -> Vec<String> {
    running_or_none().unwrap_or_default()
}

fn running_or_none() -> Option<Vec<String>> {
    let system = PathBuf::from(std::env::var_os("SystemRoot")?);
    let exe = system.join("System32").join("wsl.exe");
    if !system.is_absolute() || !exe.is_file() {
        return None;
    }
    let mut child = Command::new(&exe)
        .args(["--list", "--running", "--quiet"])
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(LIST_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut output = Vec::new();
    let stdout = child.stdout.take()?;
    stdout
        .take(MAX_OUTPUT_BYTES)
        .read_to_end(&mut output)
        .ok()?;
    // With no distribution running, wsl.exe prints a message and fails.
    status
        .success()
        .then(|| pulso_core::ai::wsl::parse_list(&output))
}

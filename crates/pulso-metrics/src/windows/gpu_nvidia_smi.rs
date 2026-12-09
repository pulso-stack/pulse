//! `nvidia-smi` subprocess from System32 only, signer-checked, 3 s kill timeout.
//!
//! The path comes from `GetSystemDirectoryW` (never PATH, never `%WINDIR%` from the
//! environment). The file must pass `trust::verify_file` with a signer accepted by
//! `parse::nvidia_smi_signer_allowed` before it is ever started. It runs without a shell and
//! without a console window, with the v0 query; stdout is parsed from the right.

use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use pulso_core::model::Gpu;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

use super::parse::{self, NVIDIA_SMI_ARGS};
use super::trust;

/// Longest time nvidia-smi may run (a hung driver must not hang the GPU thread).
pub const TIMEOUT: Duration = Duration::from_secs(3);
/// More output than this is not nvidia-smi answering the query.
const MAX_OUTPUT: u64 = 64 * 1024;
/// `CREATE_NO_WINDOW`: no console window flashes for a GUI-subsystem parent.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How often a running child is checked.
const POLL: Duration = Duration::from_millis(20);

/// Why a run produced no output to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The program could not be started.
    Spawn(String),
    /// It ran longer than the timeout and was killed.
    Timeout,
    /// It ended with a failure exit code (`None`: no code).
    Exit(Option<i32>),
    /// Its output could not be collected.
    Output,
}

/// `<System32>\nvidia-smi.exe`, or `None` when the system directory is unknown.
pub fn system_path() -> Option<PathBuf> {
    let mut buffer = [0u16; 512];
    // SAFETY: `buffer` is a live, writable slice whose length the binding passes to Windows.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer[..])) };
    let length = usize::try_from(length).ok()?;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    let directory = String::from_utf16(&buffer[..length]).ok()?;
    Some(PathBuf::from(directory).join("nvidia-smi.exe"))
}

/// Why nvidia-smi is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// No nvidia-smi.exe in System32 (no NVIDIA driver): the normal case on most PCs.
    Missing,
    /// The file exists but its signature failed.
    Untrusted(trust::TrustError),
    /// The signature is valid but from a signer nvidia-smi may not have.
    WrongSigner(parse::Signer),
}

/// A signer-checked nvidia-smi.
#[derive(Debug, Clone)]
pub struct NvidiaSmi {
    path: PathBuf,
    /// Size and last-write time of the file when it was checked.
    stamp: Stamp,
}

/// (size, last-write time) of a file: a change means the file must be checked again.
type Stamp = (u64, Option<SystemTime>);

fn stamp_of(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    metadata
        .is_file()
        .then(|| (metadata.len(), metadata.modified().ok()))
}

impl NvidiaSmi {
    /// Finds System32's nvidia-smi.exe and checks its signer.
    pub fn locate() -> Result<Self, Unavailable> {
        let path = system_path().ok_or(Unavailable::Missing)?;
        if !path.is_file() {
            return Err(Unavailable::Missing);
        }
        Self::checked(path)
    }

    /// Checks the signer of the nvidia-smi at `path`.
    pub fn checked(path: PathBuf) -> Result<Self, Unavailable> {
        // The stamp is taken before the check: a file replaced during the check then has a
        // different stamp, so `unchanged` reports it and it is checked again.
        let stamp = stamp_of(&path).ok_or(Unavailable::Missing)?;
        let signer = trust::verify_file(&path).map_err(Unavailable::Untrusted)?;
        match parse::nvidia_smi_signer_allowed(&signer) {
            true => Ok(Self { path, stamp }),
            false => Err(Unavailable::WrongSigner(signer)),
        }
    }

    /// Whether the file still has the size and last-write time it had when it was checked.
    /// `false` (also when it is gone) means it must be checked again before it is run.
    pub fn unchanged(&self) -> bool {
        stamp_of(&self.path) == Some(self.stamp)
    }

    /// The checked path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// One GPU sample, or `None` when nvidia-smi failed, timed out or printed something else.
    pub fn read(&self) -> Option<Gpu> {
        match run_capture(&self.path, &NVIDIA_SMI_ARGS, TIMEOUT) {
            Ok(stdout) => parse::parse_nvidia_smi(&String::from_utf8_lossy(&stdout)),
            Err(error) => {
                log::debug!("nvidia-smi: {error:?}");
                None
            }
        }
    }
}

/// Runs `program` (absolute path, no shell, no window, stdin and stderr closed) and returns
/// its stdout, or kills it after `timeout`.
pub fn run_capture(program: &Path, args: &[&str], timeout: Duration) -> Result<Vec<u8>, RunError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(directory) = program.parent() {
        command.current_dir(directory);
    }
    let mut child = command
        .spawn()
        .map_err(|error| RunError::Spawn(error.to_string()))?;
    let stdout = child.stdout.take().ok_or(RunError::Output)?;
    // The pipe is drained on its own thread so a chatty child can never block on a full pipe.
    let reader = thread::Builder::new()
        .name("pulso-gpu-stdout".to_string())
        .spawn(move || {
            let mut output = Vec::new();
            stdout
                .take(MAX_OUTPUT)
                .read_to_end(&mut output)
                .map(|_| output)
        });
    let reader = match reader {
        Ok(handle) => handle,
        Err(_) => {
            let _killed = child.kill();
            let _reaped = child.wait();
            return Err(RunError::Output);
        }
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) | Err(_) => {
                let _killed = child.kill();
                let _reaped = child.wait();
                // The reader ends when the pipe closes; it is not joined, in case a grandchild
                // still holds the pipe open.
                return Err(RunError::Timeout);
            }
        }
    };
    let output = reader
        .join()
        .map_err(|_| RunError::Output)?
        .map_err(|_| RunError::Output)?;
    match status.success() {
        true => Ok(output),
        false => Err(RunError::Exit(status.code())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system32(name: &str) -> PathBuf {
        system_path().unwrap().with_file_name(name)
    }

    #[test]
    fn the_path_is_in_system32() {
        let path = system_path().unwrap();
        assert!(path.ends_with("nvidia-smi.exe"), "{path:?}");
        assert!(path.parent().unwrap().is_dir());
        let parent = path
            .parent()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        assert!(parent.ends_with("system32"), "{parent}");
    }

    #[test]
    fn a_hung_program_is_killed_at_the_timeout() {
        // ping waits about one second between echoes, so 30 echoes take far longer than 1 s.
        let started = Instant::now();
        let result = run_capture(
            &system32("ping.exe"),
            &["-n", "30", "127.0.0.1"],
            Duration::from_secs(1),
        );
        assert_eq!(result, Err(RunError::Timeout));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn output_that_is_not_the_query_answer_gives_no_gpu() {
        let output = run_capture(&system32("whoami.exe"), &[], TIMEOUT).unwrap();
        assert!(!output.is_empty());
        assert_eq!(
            parse::parse_nvidia_smi(&String::from_utf8_lossy(&output)),
            None
        );
    }

    #[test]
    fn a_failing_program_reports_its_exit_code() {
        let result = run_capture(&system32("whoami.exe"), &["/no-such-option"], TIMEOUT);
        assert!(
            matches!(result, Err(RunError::Exit(Some(code))) if code != 0),
            "{result:?}"
        );
    }

    #[test]
    fn a_missing_program_cannot_start() {
        let result = run_capture(&system32("pulso-does-not-exist.exe"), &[], TIMEOUT);
        assert!(matches!(result, Err(RunError::Spawn(_))), "{result:?}");
    }

    #[test]
    fn a_checked_file_stays_unchanged_until_it_is_rewritten() {
        let path = std::env::temp_dir().join(format!("pulso-stamp-{}.bin", std::process::id()));
        fs::write(&path, b"one").unwrap();
        let smi = NvidiaSmi {
            path: path.clone(),
            stamp: stamp_of(&path).unwrap(),
        };
        assert!(smi.unchanged());
        fs::write(&path, b"two, longer").unwrap();
        let changed = !smi.unchanged();
        let _removed = fs::remove_file(&path);
        assert!(changed);
        assert!(!smi.unchanged(), "a missing file counts as changed");
    }

    #[test]
    fn an_os_binary_is_not_accepted_as_nvidia_smi() {
        let result = NvidiaSmi::checked(system32("ping.exe"));
        assert!(
            matches!(result, Err(Unavailable::WrongSigner(_))),
            "{result:?}"
        );
    }

    /// On the runner there is no NVIDIA driver: nvidia-smi is missing, never "trusted".
    /// On a PC with the driver, the real file must pass the check and answer the query.
    #[test]
    fn system_nvidia_smi_is_missing_or_trusted() {
        match NvidiaSmi::locate() {
            Err(Unavailable::Missing) => {}
            Ok(smi) => {
                let gpu = smi.read();
                assert!(
                    gpu.is_some(),
                    "trusted nvidia-smi at {:?} gave no sample",
                    smi.path()
                );
            }
            Err(other) => panic!("nvidia-smi present but refused: {other:?}"),
        }
    }
}

//! Who listens on a loopback TCP port: `/usr/sbin/lsof` for the pid, `proc_pidpath` for its
//! executable.

use std::path::PathBuf;
use std::process::Command;

use pulso_adb::owner::{ListenerOwner, PortOwner};

/// `PROC_PIDPATHINFO_MAXSIZE` (4 * MAXPATHLEN).
const PATH_MAX_SIZE: usize = 4096;

/// The lookup of this OS.
pub struct LsofOwner;

/// The pids of `lsof -F p` output (`p<pid>` lines).
fn parse_pids(output: &str) -> Vec<u32> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix('p'))
        .filter_map(|pid| pid.trim().parse().ok())
        .collect()
}

fn process_path(pid: u32) -> Option<PathBuf> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buffer = vec![0u8; PATH_MAX_SIZE];
    let size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` holds `size` bytes and outlives the call; proc_pidpath writes at most
    // that many bytes and returns the length written, or 0 / -1 on failure.
    let written = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
    let length = usize::try_from(written).ok().filter(|length| *length > 0)?;
    buffer.truncate(length.min(PATH_MAX_SIZE));
    Some(PathBuf::from(String::from_utf8_lossy(&buffer).into_owned()))
}

impl ListenerOwner for LsofOwner {
    fn owner_of(&self, port: u16) -> PortOwner {
        let output = Command::new("/usr/sbin/lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fp"])
            .output();
        let Ok(output) = output else {
            return PortOwner::Unknown;
        };
        let pids = parse_pids(&String::from_utf8_lossy(&output.stdout));
        match pids.first() {
            // lsof exits with 1 and prints nothing when no process matches.
            None if output.status.code() == Some(1) => PortOwner::Nobody,
            None => PortOwner::Unknown,
            Some(&pid) => PortOwner::Process {
                pid,
                path: process_path(pid),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pids_from_lsof_output() {
        assert_eq!(parse_pids("p123\nf4\np456\n"), vec![123, 456]);
        assert!(parse_pids("").is_empty());
    }
}

//! The hook command Pulso writes into Claude Code's settings, run by a real shell. On Windows
//! `tests/ui-windows.ps1` does the same with Git Bash and the real `pulso.exe`.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

use pulso_core::ai::claude::hook_command;

/// A missing program, and one that refuses the flag with exit code 2 ("block this prompt" for
/// Claude Code), as 0.1.0-beta.3 does.
#[test]
fn the_hook_command_never_fails() {
    let dir = std::env::temp_dir().join(format!("pulso hook guard {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let old = dir.join("pulso");
    fs::write(
        &old,
        "#!/bin/sh\necho usage\necho unknown argument >&2\nexit 2\n",
    )
    .unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
    for exe in [old, dir.join("gone").join("pulso")] {
        let command = hook_command(&exe).unwrap();
        let output = Command::new("/bin/sh")
            .args(["-c", &command])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        assert!(output.stderr.is_empty(), "{command}");
    }
    let _ = fs::remove_dir_all(&dir);
}

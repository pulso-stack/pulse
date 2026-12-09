//! Migration from the PowerShell/Perl version (plan section 7): detect it, ask, clean the
//! Startup shortcut only. A v0 install or checkout is never removed automatically: no script
//! is run, no process is killed, no directory is deleted.
//!
//! Windows: v0 is running when its mutex `Local\pulso-start` / `Local\pulso-tray` exists or
//! when a port answers `/api/stats` with `Server: Microsoft-HTTPAPI` and Pulso JSON. Its
//! Startup `Pulso.lnk` (target in the Windows folder, arguments naming `tray.ps1`) gives the
//! port (`-Port N`), which is carried into `config.json`; then only that `.lnk` is deleted.

use crate::error::InstallError;
use crate::os;

/// What the migration found and did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationReport {
    /// A v0 Pulso is answering on this port right now.
    pub v0_running_on: Option<u16>,
    /// The v0 Startup shortcut (or LaunchAgent) existed and was removed.
    pub startup_entry_removed: bool,
    /// The port v0 was configured with, carried over to the new config.
    pub carried_port: Option<u16>,
}

/// Detects a v0 Pulso and carries its settings over. When v0 is still running nothing is
/// changed and `v0_running_on` says where it answers (the caller asks the user to quit it).
pub fn migrate() -> Result<MigrationReport, InstallError> {
    os::migrate()
}

/// The `-Port N` value of a v0 command line (case-insensitive, `-Port N` or `-Port:N`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn port_argument(arguments: &str) -> Option<u16> {
    let words: Vec<&str> = arguments
        .split_whitespace()
        .map(|word| word.trim_matches('"'))
        .collect();
    for (index, word) in words.iter().enumerate() {
        let lower = word.to_ascii_lowercase();
        let value = if lower == "-port" {
            words.get(index + 1).copied()
        } else {
            lower
                .strip_prefix("-port:")
                .map(|_| &word["-port:".len()..])
        };
        if let Some(port) = value.and_then(|text| text.parse::<u16>().ok()) {
            return (port >= 1024).then_some(port);
        }
    }
    None
}

/// True for the arguments of v0's Startup shortcut: they start `tray.ps1` with `-File`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_v0_tray_arguments(arguments: &str) -> bool {
    let lower = arguments.to_ascii_lowercase();
    lower.contains("-file") && lower.contains("tray.ps1")
}

/// True for an HTTP response of v0's server: `Server: Microsoft-HTTPAPI` and the `ready` key
/// of the `/api/stats` JSON.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_v0_response(response: &str) -> bool {
    let Some((head, body)) = response.split_once("\r\n\r\n") else {
        return false;
    };
    let mut lines = head.lines();
    let status_ok = lines
        .next()
        .is_some_and(|status| status.starts_with("HTTP/1."));
    let httpapi = lines.any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("server:") && lower.contains("microsoft-httpapi")
    });
    status_ok && httpapi && body.contains("\"ready\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_from_v0_arguments() {
        let args = r#"-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "C:\src\pulso\windows\tray.ps1" -Port 8091"#;
        assert_eq!(port_argument(args), Some(8091));
        assert!(is_v0_tray_arguments(args));
        assert_eq!(port_argument("-file x\\tray.ps1 -port:8085"), Some(8085));
        assert_eq!(port_argument("-File tray.ps1"), None);
        assert_eq!(port_argument("-Port 80"), None);
        assert_eq!(port_argument("-Port nope"), None);
        assert!(!is_v0_tray_arguments("-File start.ps1"));
    }

    #[test]
    fn v0_responses() {
        let v0 = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nServer: Microsoft-HTTPAPI/2.0\r\n\r\n{\"ready\":true}";
        assert!(is_v0_response(v0));
        let rust = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ready\":true}";
        assert!(!is_v0_response(rust));
        let other = "HTTP/1.1 200 OK\r\nServer: Microsoft-HTTPAPI/2.0\r\n\r\n<html></html>";
        assert!(!is_v0_response(other));
        assert!(!is_v0_response("garbage"));
    }
}

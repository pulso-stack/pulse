//! v0 detection and clean-up on Windows (plan section 7). Reads, never runs: the v0 shortcut
//! is parsed through the shell's link object, the v0 server is asked one GET over loopback,
//! and the only thing ever deleted is v0's Startup `Pulso.lnk`.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use pulso_core::config::{Config, PortSetting};

use super::paths;
use super::quit;
use super::shortcuts::{self, LinkInfo};
use crate::error::InstallError;
use crate::fsutil::{self, Entry};
use crate::migrate_v0::{MigrationReport, is_v0_response, is_v0_tray_arguments, port_argument};
use crate::trace;

/// Mutexes of v0's `start.ps1` and `tray.ps1`.
const V0_MUTEXES: [&str; 2] = [r"Local\pulso-start", r"Local\pulso-tray"];
/// v0's default port.
const V0_DEFAULT_PORT: u16 = 8080;
/// Largest response read from a probed port.
const MAX_PROBE_BYTES: u64 = 64 * 1024;

fn v0_mutex_exists() -> bool {
    V0_MUTEXES.iter().any(|name| quit::mutex_exists(name))
}

/// One `GET /api/stats` on `127.0.0.1:<port>`; true when v0's server answered.
fn probe(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /api/stats HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut bytes = Vec::new();
    let _ = stream.take(MAX_PROBE_BYTES).read_to_end(&mut bytes);
    is_v0_response(&String::from_utf8_lossy(&bytes))
}

/// v0's Startup shortcut, if it exists and really is v0's: a plain `.lnk` whose target is
/// in the Windows folder and whose arguments start `tray.ps1`.
fn v0_shortcut() -> Option<(PathBuf, LinkInfo)> {
    let path = paths::v0_startup_shortcut().ok()?;
    if fsutil::entry(&path).ok()? != Entry::Plain {
        return None;
    }
    let info = shortcuts::read(&path).ok()?;
    let windows = paths::windows_dir().ok()?;
    let target = info.target.to_string_lossy().to_lowercase();
    let in_windows = target.starts_with(&windows.to_string_lossy().to_lowercase());
    (in_windows && is_v0_tray_arguments(&info.arguments)).then_some((path, info))
}

/// Where a running v0 answers, if one runs.
fn running_v0(ports: &[u16]) -> Option<u16> {
    if let Some(port) = ports.iter().copied().find(|port| probe(*port)) {
        trace::line(&format!("v0: an older Pulso answers on port {port}"));
        return Some(port);
    }
    if v0_mutex_exists() {
        let port = ports.first().copied().unwrap_or(V0_DEFAULT_PORT);
        trace::line(&format!(
            "v0: an older Pulso holds its mutex (port {port} assumed)"
        ));
        return Some(port);
    }
    None
}

/// Detects v0 and, when it is not running, carries its port over and removes its Startup
/// shortcut.
pub fn migrate() -> Result<MigrationReport, InstallError> {
    let mut report = MigrationReport::default();
    let shortcut = v0_shortcut();
    let shortcut_port = shortcut
        .as_ref()
        .and_then(|(_, info)| port_argument(&info.arguments));
    let config_file = paths::app_paths()?.config_file();
    let config = Config::load(&config_file).ok();
    let mut ports: Vec<u16> = Vec::new();
    let candidates = [
        shortcut_port,
        config.as_ref().and_then(|config| config.port.fixed()),
        Some(V0_DEFAULT_PORT),
    ];
    for port in candidates.into_iter().flatten() {
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    report.v0_running_on = running_v0(&ports);
    if report.v0_running_on.is_some() {
        return Ok(report);
    }
    let Some((path, info)) = shortcut else {
        return Ok(report);
    };
    trace::line(&format!(
        "v0: Startup shortcut found (port {})",
        shortcut_port.map_or_else(|| "default".to_string(), |port| port.to_string())
    ));
    if let (Some(port), Some(mut config)) = (port_argument(&info.arguments), config)
        && config.port == PortSetting::Auto
    {
        config.port = PortSetting::Fixed(port);
        match config.save(&config_file) {
            Ok(()) => {
                report.carried_port = Some(port);
                trace::line(&format!("v0: port {port} carried into config.json"));
            }
            Err(error) => log::warn!("v0: the port could not be carried over: {error}"),
        }
    }
    fsutil::delete_plain_file(&path).map_err(InstallError::Message)?;
    report.startup_entry_removed = true;
    trace::line("v0: Startup shortcut removed");
    Ok(report)
}

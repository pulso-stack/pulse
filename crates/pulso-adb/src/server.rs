//! adb server lifecycle (plan 5.3).
//!
//! A server that already listens is used as it is and nothing is spawned. Only when nothing
//! listens does Pulso start its own adb, with `start-server` and nothing else. Whether a
//! server is Pulso's is decided by where the listening process runs from (Pulso's
//! platform-tools directory), never by "we started it in this run", so an adb left behind
//! by a killed Pulso is still recognised. A foreign server is never stopped.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::backend::AdbBackend;
use crate::error::AdbError;
use crate::fetch::{SignerCheck, SignerVerdict};
use crate::owner::{ListenerOwner, PortOwner};
use crate::wire::{CLEANUP_TIMEOUT, WireClient};

/// The adb server port when `ANDROID_ADB_SERVER_PORT` is not set.
pub const DEFAULT_PORT: u16 = 5037;

/// Oldest smart-socket protocol version Pulso talks to (41 = adb 1.0.41). The number does
/// not prove that the server knows `host:track-devices-l`; see `WireClient::track_devices`
/// for what happens when it does not.
pub const MIN_SERVER_VERSION: u32 = 41;

/// Longest wait for `adb start-server` to return.
pub const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Longest wait for the connection probe.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// Pause between two looks at a process or a port.
const POLL: Duration = Duration::from_millis(50);

/// The environment variable adb itself reads for its server port.
const PORT_VARIABLE: &str = "ANDROID_ADB_SERVER_PORT";

/// The adb server port for a value of `ANDROID_ADB_SERVER_PORT`.
pub fn port_from(value: Option<&str>) -> u16 {
    let parsed = value.and_then(|text| text.trim().parse::<u16>().ok());
    match parsed {
        Some(port) if port != 0 => port,
        _ => DEFAULT_PORT,
    }
}

/// The adb server port of this process' environment.
pub fn port_from_env() -> u16 {
    let value = std::env::var(PORT_VARIABLE).ok();
    port_from(value.as_deref())
}

/// Returns true when something accepts connections on `127.0.0.1:<port>`.
pub fn is_listening(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, PROBE_TIMEOUT).is_ok()
}

/// Why no usable adb server is available.
#[derive(Debug)]
pub enum ServerError {
    /// Another program's server owns the port and is too old or does not speak the
    /// protocol. It is never stopped by Pulso.
    Conflict {
        /// The process that owns the port, for "another phone program is in the way".
        owner: PortOwner,
    },
    /// Nothing listens and there is no adb binary to start.
    NoBinary,
    /// The adb binary has an invalid signature and was not started.
    Untrusted,
    /// The adb binary could not be started.
    Spawn(std::io::Error),
    /// `adb start-server` did not return in time and was stopped.
    StartTimeout,
    /// `adb start-server` reported a failure.
    StartFailed,
    /// The server Pulso started (or its own stale one) does not answer properly.
    Adb(AdbError),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { .. } => write!(f, "another adb server is in the way"),
            Self::NoBinary => write!(f, "there is no adb binary to start"),
            Self::Untrusted => write!(f, "the adb binary has an invalid signature"),
            Self::Spawn(error) => write!(f, "adb could not be started: {error}"),
            Self::StartTimeout => write!(f, "adb did not start in time"),
            Self::StartFailed => write!(f, "adb reported a failure while starting"),
            Self::Adb(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ServerError {}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

/// Waits for `adb start-server` (which only launches the daemon) to exit.
fn wait_for_exit(mut child: Child) -> Result<(), ServerError> {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(ServerError::StartFailed),
            Ok(None) => {}
            Err(error) => return Err(ServerError::Spawn(error)),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ServerError::StartTimeout);
        }
        thread::sleep(POLL);
    }
}

fn is_inside(root: &Path, exe: &Path) -> Option<bool> {
    let root = std::fs::canonicalize(root).ok()?;
    let exe = std::fs::canonicalize(exe).ok()?;
    Some(exe.starts_with(root))
}

/// Starts, checks and stops the adb server on one port.
pub struct ServerManager<'a> {
    port: u16,
    tools_root: PathBuf,
    owner: &'a dyn ListenerOwner,
    signer: &'a dyn SignerCheck,
}

impl<'a> ServerManager<'a> {
    /// `tools_root` is Pulso's platform-tools directory: a server running from inside it
    /// is Pulso's own.
    pub fn new(
        port: u16,
        tools_root: &Path,
        owner: &'a dyn ListenerOwner,
        signer: &'a dyn SignerCheck,
    ) -> Self {
        Self {
            port,
            tools_root: tools_root.to_path_buf(),
            owner,
            signer,
        }
    }

    /// The server port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// A client for the server with the normal timeout.
    pub fn client(&self) -> WireClient {
        WireClient::new(self.port)
    }

    /// Returns true when the process listening on the port runs from Pulso's
    /// platform-tools directory.
    pub fn is_ours(&self) -> bool {
        match self.owner.owner_of(self.port) {
            PortOwner::Process { path, .. } => {
                let exe = path.unwrap_or_default();
                is_inside(&self.tools_root, &exe).unwrap_or(false)
            }
            PortOwner::Nobody | PortOwner::Unknown => false,
        }
    }

    fn checked_version(&self) -> Result<u32, AdbError> {
        let mut client = WireClient::with_timeout(self.port, CLEANUP_TIMEOUT);
        let version = client.server_version()?;
        if version < MIN_SERVER_VERSION {
            return Err(AdbError::Protocol("the adb server is too old".to_owned()));
        }
        Ok(version)
    }

    /// Makes sure a usable server listens and returns its protocol version.
    ///
    /// A listening server that answers properly is used, whoever owns it. A listening
    /// server that does not is a conflict unless it is Pulso's own stale one, which is
    /// replaced. `adb` (an absolute path) is started only when nothing listens.
    pub fn ensure(&self, adb: Option<&Path>) -> Result<u32, ServerError> {
        if is_listening(self.port) {
            let answer = self.checked_version();
            if let Ok(version) = answer {
                return Ok(version);
            }
            if !self.is_ours() {
                let owner = self.owner.owner_of(self.port);
                return Err(ServerError::Conflict { owner });
            }
            self.stop_if_ours().map_err(ServerError::Adb)?;
        }
        let adb = adb.ok_or(ServerError::NoBinary)?;
        self.start(adb)?;
        self.checked_version().map_err(ServerError::Adb)
    }

    /// Spawns `adb start-server`: absolute path, no shell, no window, null stdio (never
    /// pipes: the daemon would inherit them and a read would never end), with a timeout.
    fn start(&self, adb: &Path) -> Result<(), ServerError> {
        if !adb.is_absolute() || !adb.is_file() {
            return Err(ServerError::NoBinary);
        }
        if self.signer.verdict(adb) == SignerVerdict::Invalid {
            return Err(ServerError::Untrusted);
        }
        let mut command = Command::new(adb);
        command.arg("start-server");
        command.env(PORT_VARIABLE, self.port.to_string());
        command.stdin(Stdio::null());
        command.stdout(Stdio::null());
        command.stderr(Stdio::null());
        if let Some(dir) = adb.parent() {
            command.current_dir(dir);
        }
        hide_window(&mut command);
        let child = command.spawn().map_err(ServerError::Spawn)?;
        wait_for_exit(child)
    }

    /// Sends `host:kill` when, and only when, the listening server is Pulso's own, then
    /// waits until the port is free. Returns whether a server was stopped.
    pub fn stop_if_ours(&self) -> Result<bool, AdbError> {
        if !is_listening(self.port) || !self.is_ours() {
            return Ok(false);
        }
        let mut client = WireClient::with_timeout(self.port, CLEANUP_TIMEOUT);
        client.kill_server()?;
        let deadline = Instant::now() + CLEANUP_TIMEOUT;
        while is_listening(self.port) {
            if Instant::now() >= deadline {
                return Err(AdbError::Timeout);
            }
            thread::sleep(POLL);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(port_from(None), DEFAULT_PORT);
        assert_eq!(port_from(Some("5038")), 5038);
        assert_eq!(port_from(Some(" 5038 ")), 5038);
        assert_eq!(port_from(Some("0")), DEFAULT_PORT);
        assert_eq!(port_from(Some("65536")), DEFAULT_PORT);
        assert_eq!(port_from(Some("-1")), DEFAULT_PORT);
        assert_eq!(port_from(Some("tcp:5038")), DEFAULT_PORT);
        assert_eq!(port_from(Some("")), DEFAULT_PORT);
    }

    #[test]
    fn ownership_is_decided_by_path() {
        let root = std::env::temp_dir().join(format!("pulso-server-{}", std::process::id()));
        let inside = root.join("37.0.3");
        std::fs::create_dir_all(&inside).expect("create");
        std::fs::write(inside.join("adb"), b"x").expect("write");
        std::fs::write(root.join("outside"), b"x").expect("write");

        assert_eq!(is_inside(&root, &inside.join("adb")), Some(true));
        assert_eq!(is_inside(&inside, &root.join("outside")), Some(false));
        let dotted = inside.join("..").join("outside");
        assert_eq!(is_inside(&inside, &dotted), Some(false));
        assert_eq!(is_inside(&root, &root.join("missing")), None);
        assert_eq!(is_inside(&root, Path::new("")), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}

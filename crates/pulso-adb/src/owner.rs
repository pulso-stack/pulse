//! `ListenerOwner`: who owns the adb port. Ownership decides whether Pulso may stop an adb
//! server; the OS implementations live in `pulso-install`, tests use a fake.

use std::path::PathBuf;

/// The process listening on a local TCP port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortOwner {
    /// Nothing listens on the port.
    Nobody,
    /// A process listens; `path` is its executable when it could be read.
    Process {
        /// Process id of the listener.
        pid: u32,
        /// Full path of its executable.
        path: Option<PathBuf>,
    },
    /// The owner could not be determined.
    Unknown,
}

/// Looks up the process listening on a loopback TCP port.
pub trait ListenerOwner: Send + Sync {
    /// Returns the owner of `127.0.0.1:<port>`.
    fn owner_of(&self, port: u16) -> PortOwner;
}

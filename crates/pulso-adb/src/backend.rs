//! `AdbBackend`: everything Pulso asks of an adb server. The smart-socket client (M4a) is the
//! real implementation; tests use a mock, and a spawn-per-command backend stays possible.

use crate::error::AdbError;

/// Connection state of a device as reported by `host:track-devices-l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    /// Ready for commands.
    Device,
    /// The phone has not allowed this PC yet.
    Unauthorized,
    /// Connected but not answering.
    Offline,
    /// Any other state (bootloader, recovery, ...).
    Other,
}

/// One connected device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Serial number, already validated by grammar.
    pub serial: String,
    /// Connection state.
    pub state: DeviceState,
    /// Model name, already validated; `None` when absent or rejected.
    pub model: Option<String>,
}

/// One `adb reverse` rule on a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseRule {
    /// Remote (phone) side, for example `tcp:8080`.
    pub remote: String,
    /// Local (PC) side, for example `tcp:8080`.
    pub local: String,
}

/// Result of a legacy `shell:` command built from a fixed template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    /// Bounded standard output without the exit-status marker line.
    pub stdout: String,
    /// Exit status parsed from the marker line; `None` when the marker is missing.
    pub exit_code: Option<i32>,
}

/// Callback of `AdbBackend::track_devices`: receives each new device list and returns
/// false to stop tracking.
pub type DeviceListCallback<'a> = &'a mut dyn FnMut(Vec<DeviceInfo>) -> bool;

/// Operations against an adb server; every call is bounded by a timeout.
pub trait AdbBackend: Send {
    /// Returns the server's protocol version (`host:version`).
    fn server_version(&mut self) -> Result<u32, AdbError>;

    /// Returns the devices currently known to the server.
    fn devices(&mut self) -> Result<Vec<DeviceInfo>, AdbError>;

    /// Blocks on `host:track-devices-l`, calling `on_change` with every new device list
    /// until it returns false.
    fn track_devices(&mut self, on_change: DeviceListCallback<'_>) -> Result<(), AdbError>;

    /// Lists the reverse rules on the device.
    fn reverse_list(&mut self, serial: &str) -> Result<Vec<ReverseRule>, AdbError>;

    /// Adds `reverse tcp:<port> tcp:<port>` on the device.
    fn reverse_add(&mut self, serial: &str, port: u16) -> Result<(), AdbError>;

    /// Removes Pulso's own reverse rule for `port` from the device.
    fn reverse_remove(&mut self, serial: &str, port: u16) -> Result<(), AdbError>;

    /// Runs one command built by `commands.rs` through the legacy `shell:` service.
    fn shell(&mut self, serial: &str, command: &str) -> Result<ShellOutput, AdbError>;

    /// Sends `host:kill`; callers must first prove the server is Pulso's own.
    fn kill_server(&mut self) -> Result<(), AdbError>;
}

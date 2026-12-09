//! Start Pulso when the user signs in: the HKCU `Run` value on Windows, a LaunchAgent on macOS.

use crate::error::InstallError;
use crate::os;

/// Returns whether Pulso is registered to start at sign-in.
pub fn is_enabled() -> Result<bool, InstallError> {
    os::autostart::is_enabled()
}

/// Registers or unregisters Pulso to start at sign-in.
pub fn set_enabled(enabled: bool) -> Result<(), InstallError> {
    os::autostart::set_enabled(enabled)
}

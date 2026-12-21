//! Any OS other than Windows and macOS (the Linux CI jobs): nothing is installed there, every
//! call reports `NotImplemented` and the port owner is always unknown.

use pulso_adb::owner::{ListenerOwner, PortOwner};

use crate::error::InstallError;
use crate::migrate_v0::MigrationReport;
use crate::{InstallOptions, InstallOutcome, UninstallStage};

pub mod quit {
    use std::time::Duration;

    use crate::error::InstallError;
    use crate::quit_channel::QuitHandler;

    /// Never created on this OS.
    #[derive(Debug)]
    pub struct Registration;

    pub fn listen(_on_quit: QuitHandler) -> Result<Option<Registration>, InstallError> {
        Err(InstallError::NotImplemented("quit_channel::listen"))
    }

    pub fn request_quit(_timeout: Duration) -> Result<bool, InstallError> {
        Err(InstallError::NotImplemented("quit_channel::request_quit"))
    }

    pub fn is_running() -> bool {
        false
    }
}

pub mod autostart {
    use crate::error::InstallError;

    pub fn is_enabled() -> Result<bool, InstallError> {
        Err(InstallError::NotImplemented("autostart::is_enabled"))
    }

    pub fn set_enabled(_enabled: bool) -> Result<(), InstallError> {
        Err(InstallError::NotImplemented("autostart::set_enabled"))
    }
}

pub fn install(_options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    Err(InstallError::NotImplemented("install"))
}

pub fn uninstall(_stage: UninstallStage, _quiet: bool) -> Result<(), InstallError> {
    Err(InstallError::NotImplemented("uninstall"))
}

pub fn installed_copy() -> Result<Option<std::path::PathBuf>, InstallError> {
    Err(InstallError::NotImplemented("installed_copy"))
}

pub fn migrate() -> Result<MigrationReport, InstallError> {
    Err(InstallError::NotImplemented("migrate"))
}

pub fn should_self_install() -> bool {
    false
}

pub fn listener_owner() -> Box<dyn ListenerOwner> {
    Box::new(UnknownOwner)
}

pub fn wsl_distros() -> Vec<pulso_core::ai::wsl::Distro> {
    Vec::new()
}

pub fn wsl_running() -> Vec<String> {
    Vec::new()
}

/// Never claims to know the owner, so nothing is ever stopped.
struct UnknownOwner;

impl ListenerOwner for UnknownOwner {
    fn owner_of(&self, _port: u16) -> PortOwner {
        PortOwner::Unknown
    }
}

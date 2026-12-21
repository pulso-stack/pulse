//! Windows implementations: self-install to `%LOCALAPPDATA%\Programs\Pulso`, two-stage
//! uninstall, HKCU `Run` value, quit channel, v0 migration, adb port owner.

mod dialog;
mod ffi;
mod install;
mod listener_owner;
mod migrate;
mod paths;
pub mod quit;
mod registry;
mod shortcuts;
mod uninstall;
mod wsl;

use pulso_adb::owner::ListenerOwner;

use crate::error::InstallError;
use crate::migrate_v0::MigrationReport;
use crate::{InstallOptions, InstallOutcome, UninstallStage};

pub mod autostart {
    //! The HKCU `Run` value `Pulso` = `"<install>\pulso.exe" --autostart`.

    use super::{paths, registry};
    use crate::error::InstallError;

    /// True when the `Run` value exists.
    pub fn is_enabled() -> Result<bool, InstallError> {
        Ok(registry::run_value().is_some())
    }

    /// Writes or removes the `Run` value. It always points at the installed copy; a Pulso
    /// that is not installed (a developer build) cannot register itself.
    pub fn set_enabled(enabled: bool) -> Result<(), InstallError> {
        if !enabled {
            return registry::remove_run_value();
        }
        let target = paths::installed_exe()?;
        if !target.is_file() {
            return Err(InstallError::Refused(
                "Pulso is not installed, so it cannot start with Windows".to_string(),
            ));
        }
        registry::write_run_value(&target)
    }
}

pub fn install(options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    install::install(options)
}

pub fn uninstall(stage: UninstallStage, quiet: bool) -> Result<(), InstallError> {
    uninstall::run(stage, quiet)
}

pub fn migrate() -> Result<MigrationReport, InstallError> {
    migrate::migrate()
}

/// A plain launch should install: this exe is not the installed copy and no running Pulso
/// was started from this very file (that would be a second launch, which shows its window).
pub fn should_self_install() -> bool {
    let Ok(me) = paths::current_exe() else {
        return false;
    };
    match paths::running_from_install_dir() {
        Ok(false) => !quit::exe_is_running(&me),
        _ => false,
    }
}

/// `%LOCALAPPDATA%\Programs\Pulso\pulso.exe` when the running exe is that same file (also
/// when it was started through a link), else `None`.
pub fn installed_copy() -> Result<Option<std::path::PathBuf>, InstallError> {
    Ok(match paths::running_from_install_dir()? {
        true => Some(paths::installed_exe()?),
        false => None,
    })
}

pub fn listener_owner() -> Box<dyn ListenerOwner> {
    Box::new(listener_owner::TcpTableOwner)
}

pub fn wsl_distros() -> Vec<pulso_core::ai::wsl::Distro> {
    registry::wsl_distros()
}

pub fn wsl_running() -> Vec<String> {
    wsl::running()
}

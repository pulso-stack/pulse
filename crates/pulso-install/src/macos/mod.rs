//! macOS implementations, minimal until M8: LaunchAgent `io.github.pulso-stack.pulso`,
//! translocation guard, in-app uninstall, quit channel, v0 LaunchAgent clean-up, adb port
//! owner. Pulso.app itself is installed by dragging it to Applications (plan 4.2).

mod launch_agent;
mod listener_owner;
pub mod quit;
mod translocation;
mod uninstall;

use pulso_adb::owner::ListenerOwner;

use crate::error::InstallError;
use crate::migrate_v0::MigrationReport;
use crate::{InstallOptions, InstallOutcome, UninstallStage};

pub mod autostart {
    //! The LaunchAgent `~/Library/LaunchAgents/io.github.pulso-stack.pulso.plist`.

    use super::launch_agent;
    use crate::error::InstallError;

    /// True when the LaunchAgent file exists.
    pub fn is_enabled() -> Result<bool, InstallError> {
        Ok(launch_agent::plist_path()?.is_file())
    }

    /// Writes or removes the LaunchAgent file (it takes effect at the next sign-in).
    pub fn set_enabled(enabled: bool) -> Result<(), InstallError> {
        match enabled {
            true => launch_agent::write(),
            false => launch_agent::remove(),
        }
    }
}

/// `--install` on macOS: refuses a run from the dmg or a translocated path, then applies the
/// autostart choice. The app bundle is copied by the user (drag to Applications).
pub fn install(options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    translocation::check()?;
    autostart::set_enabled(options.autostart)?;
    Ok(InstallOutcome::Installed)
}

pub fn uninstall(stage: UninstallStage, _quiet: bool) -> Result<(), InstallError> {
    match stage {
        UninstallStage::Start => uninstall::run(),
        UninstallStage::Stage2 => Err(InstallError::NotImplemented(
            "uninstall stage 2 (Windows only)",
        )),
    }
}

/// Removes v0's LaunchAgent file `io.github.pulso.plist` (never runs or kills anything).
pub fn migrate() -> Result<MigrationReport, InstallError> {
    Ok(MigrationReport {
        startup_entry_removed: launch_agent::remove_v0()?,
        ..MigrationReport::default()
    })
}

pub fn should_self_install() -> bool {
    false
}

/// The running program, with links resolved, when it is inside an Applications folder (the
/// computer's or the user's), so not on a disk image, not translocated and not in Downloads;
/// else `None`.
pub fn installed_copy() -> Result<Option<std::path::PathBuf>, InstallError> {
    // Where the file really is: a link in Applications to an app elsewhere does not count,
    // and a link elsewhere to the app in Applications gives the app's own path.
    let exe = std::fs::canonicalize(std::env::current_exe()?)?;
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let home = home.filter(|home| home.is_absolute());
    Ok(translocation::is_in_applications(&exe, home.as_deref()).then_some(exe))
}

pub fn listener_owner() -> Box<dyn ListenerOwner> {
    Box::new(listener_owner::LsofOwner)
}

/// No WSL on macOS.
pub fn wsl_distros() -> Vec<pulso_core::ai::wsl::Distro> {
    Vec::new()
}

pub fn wsl_running() -> Vec<String> {
    Vec::new()
}

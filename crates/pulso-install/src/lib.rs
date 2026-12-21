//! Pulso install: everything that puts Pulso on the PC and takes it off again. The API is
//! frozen in M0 (`install`, `uninstall`, `autostart`, `quit_channel`, `migrate`,
//! `listener_owner`) so another packaging (Inno, MSI, MSIX) only replaces this crate. M7 adds
//! two functions next to it: [`uninstall_with`] (the `--quiet` flag of `ci-hooks` builds)
//! and [`should_self_install`] (a plain launch of a Setup exe installs). The AI coding tools
//! add [`installed_copy`].
//!
//! `unsafe` is allowed only under `src/windows` and `src/macos`, each block with a
//! `// SAFETY:` comment. Because this crate has a module called `windows`, code at the crate
//! root must name the `windows` crate as `::windows`. The root modules call the OS layer
//! through the `os` alias; any other OS gets `unsupported.rs`.

pub mod autostart;
pub mod error;
#[cfg(any(windows, target_os = "macos"))]
mod fsutil;
#[cfg(target_os = "macos")]
mod macos;
pub mod migrate_v0;
pub mod quit_channel;
#[cfg(any(windows, target_os = "macos"))]
mod trace;
#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use crate::macos as os;
#[cfg(not(any(windows, target_os = "macos")))]
use crate::unsupported as os;
#[cfg(windows)]
use crate::windows as os;

use pulso_adb::owner::ListenerOwner;

pub use error::InstallError;
pub use migrate_v0::{MigrationReport, migrate};

/// What the installer should do besides copying Pulso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallOptions {
    /// Register Pulso to start when the user signs in (the dialog's checkbox wins).
    pub autostart: bool,
    /// Skip the native dialog (only honoured in `ci-hooks` builds).
    pub quiet: bool,
}

/// How an install attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Pulso was installed or upgraded.
    Installed,
    /// The same version was already installed; nothing was changed.
    AlreadyInstalled,
    /// The user cancelled the dialog.
    Cancelled,
}

/// Which half of the uninstall runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallStage {
    /// From the installed exe: confirm, restore the phone, hand over to stage 2.
    Start,
    /// From a temporary copy: delete the fixed file list of the fixed install directory.
    Stage2,
}

/// `quiet` only counts in builds with the cargo feature `ci-hooks` (plan 3.2: shipped builds
/// have no silent install or uninstall).
fn honoured_quiet(quiet: bool) -> bool {
    quiet && cfg!(feature = "ci-hooks")
}

/// Installs Pulso for the current user (per-user, no admin).
pub fn install(options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    os::install(InstallOptions {
        quiet: honoured_quiet(options.quiet),
        ..options
    })
}

/// Removes Pulso for the current user, with its dialogs.
pub fn uninstall(stage: UninstallStage) -> Result<(), InstallError> {
    uninstall_with(stage, false)
}

/// [`uninstall`]; `quiet` skips the dialogs in `ci-hooks` builds only.
pub fn uninstall_with(stage: UninstallStage, quiet: bool) -> Result<(), InstallError> {
    os::uninstall(stage, honoured_quiet(quiet))
}

/// True when a plain launch of this exe should run the installer: on Windows, when this exe
/// is not the installed copy and no running Pulso was started from this very file. Always
/// false on macOS (the app is dragged to Applications).
pub fn should_self_install() -> bool {
    os::should_self_install()
}

/// The installed copy of Pulso, when the running program is it; `None` for any other copy
/// (Downloads, a disk image, a build folder). On Windows it is `pulso.exe` in the install
/// folder, given when the running program is that same file; on macOS the running program,
/// links resolved, when it is inside an Applications folder (not translocated). Pulso writes
/// only this path into another program's settings (the entries in Claude Code's settings):
/// another path may hold another file later.
pub fn installed_copy() -> Result<Option<std::path::PathBuf>, InstallError> {
    os::installed_copy()
}

/// The WSL distributions registered for this Windows user (name and default user), from the
/// registry. Empty without WSL and on any other OS.
pub fn wsl_distros() -> Vec<pulso_core::ai::wsl::Distro> {
    os::wsl_distros()
}

/// The WSL distributions running now (`wsl.exe --list --running`, no window, at most 5
/// seconds). Empty without WSL and on any other OS.
pub fn wsl_running() -> Vec<String> {
    os::wsl_running()
}

/// Read-only Kiro stores, discovered on the Kiro worker only after opt-in.
pub fn kiro_homes() -> Vec<std::path::PathBuf> {
    use pulso_core::ai::{kiro, wsl};
    let mut homes: Vec<_> = kiro::home().into_iter().collect();
    let registered = wsl_distros();
    if !registered.is_empty() {
        let running = wsl_running();
        for distro in registered.iter().filter(|d| running.contains(&d.name)) {
            if let Ok((home, _)) = wsl::user_home(std::path::Path::new(wsl::UNC_ROOT), distro) {
                homes.push(home.join(".kiro"));
            }
        }
    }
    homes
}

/// Which WSL distributions [`claude_places`] opens. Opening a distribution's files starts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WslPick {
    /// The running ones: for looking and for "Turn on", never starting anything.
    Running,
    /// The ones Pulso wrote into before, running or not: for removing Pulso's entries
    /// ("Turn off", the uninstaller). Pulso writes nowhere else.
    Written,
}

/// The places where Claude Code keeps settings on this computer: its own folder (see
/// `pulso_core::ai::claude::config_dir`) and, on Windows, the WSL distributions picked by
/// `pick`. `data` is Pulso's data folder. The sentences say why a distribution was left out.
pub fn claude_places(
    data: &std::path::Path,
    pick: WslPick,
) -> (Vec<pulso_core::ai::claude::Place>, Vec<String>) {
    use pulso_core::ai::{claude, shell, wsl};
    let registered = wsl_distros();
    // wsl.exe is asked only when it matters and the registry lists a distribution.
    let running = match pick == WslPick::Running && !registered.is_empty() {
        true => wsl_running(),
        false => Vec::new(),
    };
    let picked: Vec<wsl::Distro> = registered
        .into_iter()
        .filter(|distro| match pick {
            WslPick::Running => running.contains(&distro.name),
            WslPick::Written => wsl::was_written(data, &distro.name),
        })
        .collect();
    let native = claude::config_dir();
    claude::places(
        native.as_deref(),
        shell::detect(),
        data,
        &picked,
        std::path::Path::new(wsl::UNC_ROOT),
    )
}

/// Returns the lookup for "which process owns this TCP port" on this OS.
pub fn listener_owner() -> Box<dyn ListenerOwner> {
    os::listener_owner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_needs_the_ci_hooks_feature() {
        assert!(!honoured_quiet(false));
        assert_eq!(honoured_quiet(true), cfg!(feature = "ci-hooks"));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn other_systems_report_not_implemented() {
        use pulso_adb::owner::PortOwner;
        assert_eq!(listener_owner().owner_of(5037), PortOwner::Unknown);
        assert!(uninstall(UninstallStage::Start).is_err());
        assert!(autostart::is_enabled().is_err());
        assert!(migrate().is_err());
        assert!(!should_self_install());
        assert!(installed_copy().is_err());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_test_program_is_not_the_installed_copy() {
        // The test binary runs from the build folder.
        assert_eq!(installed_copy().unwrap(), None);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn quit_request_without_a_running_pulso_returns_at_once() {
        // CI runs no Pulso while the unit tests run.
        if !quit_channel::is_running() {
            let started = std::time::Instant::now();
            assert!(quit_channel::request_quit(std::time::Duration::from_secs(5)).unwrap());
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
        }
    }
}

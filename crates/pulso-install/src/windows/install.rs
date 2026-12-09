//! Installer mode (plan 4.1): the exe copies itself to the fixed per-user folder
//! `%LOCALAPPDATA%\Programs\Pulso`, registers itself and starts the installed copy. No folder
//! choice, no admin rights, one dialog. The same version opened again repairs the shortcut and
//! registry entries and starts (or shows) the installed copy without any dialog; another build
//! replaces it after the running Pulso quits, keeping the start-with-Windows choice.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::config::Config;

use super::uninstall::{start_detached, sweep_stale_temp_copies};
use super::{dialog, migrate, paths, quit, registry, shortcuts};
use crate::error::InstallError;
use crate::fsutil::{self, Entry};
use crate::trace;
use crate::{InstallOptions, InstallOutcome};

/// How long the installer waits for a running Pulso to quit before replacing it.
const QUIT_WAIT: Duration = Duration::from_secs(15);

/// Installs (or upgrades, or starts the installed copy).
pub fn install(options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    let result = install_inner(options);
    match &result {
        Ok(outcome) => trace::line(&format!("install: outcome {outcome:?}")),
        Err(error) => {
            trace::line(&format!("install: failed: {error}"));
            if !options.quiet {
                dialog::error(&format!("Pulso could not be installed.\n\n{error}"));
            }
        }
    }
    result
}

fn install_inner(options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    let me = paths::current_exe()?;
    let target = paths::installed_exe()?;

    // Before anything else, including the "same version" shortcut below: a link in the way
    // means the installed "copy" could be somebody else's file.
    if let Some(link) = paths::install_location_link()? {
        trace::line(&format!("install: refused: link at {link}"));
        return Err(InstallError::Refused(format!(
            "Pulso's folder is a link to another place: {link}"
        )));
    }

    let image = std::fs::read(&me)?;
    let my_hash = pulso_adb::pin::sha256_hex(&image);

    if fsutil::same_file(&me, &target) {
        // `--install` given to the installed copy: only repair the registration.
        let autostart = registry::run_value().is_some();
        register(&target, autostart)?;
        trace::line("install: running from the install directory; registration repaired");
        return Ok(InstallOutcome::Installed);
    }

    let upgrade = fsutil::entry(&target)? == Entry::Plain;
    if upgrade {
        if fsutil::sha256_file(&target)? == my_hash {
            trace::line("install: same version already installed; starting the installed copy");
            // An earlier install may have stopped after the copy, or the shortcut may have
            // been deleted: rewrite the shortcut and the HKCU values (never pulso.exe),
            // keeping the user's start-with-Windows choice.
            let autostart = registry::run_value().is_some();
            if let Err(error) = register(&target, autostart) {
                log::warn!("install: registration not repaired: {error}");
                trace::line(&format!("install: registration not repaired: {error}"));
            }
            start_installed(&target, options.quiet)?;
            return Ok(InstallOutcome::AlreadyInstalled);
        }
        trace::line("install: a different build is installed; it will be replaced");
    }

    // An update keeps the start-with-Windows choice the user made (the Run value is what the
    // app's own switch writes); a first install starts from the caller's default.
    let default_autostart = if upgrade {
        registry::run_value().is_some()
    } else {
        options.autostart
    };
    let autostart = if options.quiet {
        default_autostart
    } else {
        match dialog::install_prompt(upgrade, default_autostart) {
            dialog::InstallChoice::Install { autostart } => autostart,
            dialog::InstallChoice::Cancel => {
                trace::line("install: cancelled by the user");
                return Ok(InstallOutcome::Cancelled);
            }
        }
    };

    // An older (PowerShell) Pulso must be quit by the user; nothing is killed (plan 7).
    loop {
        let report = migrate::migrate()?;
        let Some(port) = report.v0_running_on else {
            break;
        };
        if options.quiet {
            trace::line(&format!(
                "install: an older Pulso is running on port {port}; nothing was changed"
            ));
            return Err(InstallError::Refused(
                "an older Pulso is running".to_string(),
            ));
        }
        if !dialog::older_pulso_running() {
            trace::line("install: cancelled while an older Pulso runs");
            return Ok(InstallOutcome::Cancelled);
        }
    }

    // A running Pulso of this generation lets go of the installed exe ("Updating Pulso").
    if !quit::request_quit(QUIT_WAIT)? {
        return Err(InstallError::Refused(
            "the running Pulso did not quit".to_string(),
        ));
    }

    copy_self(&image, &target, &my_hash)?;
    register(&target, autostart)?;
    record_settings(autostart, !options.quiet);
    sweep_stale_temp_copies(None);
    trace::line(&format!(
        "install: installed {} (autostart {autostart})",
        target.display()
    ));
    start_installed(&target, options.quiet)?;
    Ok(InstallOutcome::Installed)
}

/// Writes the exe's bytes to the install directory: first under a staging name, then, once
/// read back and verified, renamed over the final name. Writing the bytes (instead of a file
/// copy) leaves the download's alternate data streams, such as the Mark of the Web, behind.
fn copy_self(image: &[u8], target: &Path, my_hash: &str) -> Result<(), InstallError> {
    let dir = target
        .parent()
        .ok_or_else(|| InstallError::Message("the install path has no parent".to_string()))?;
    std::fs::create_dir_all(dir)?;

    // The directory may have been created (or swapped) since the first check.
    if let Some(link) = paths::install_location_link()? {
        return Err(InstallError::Refused(format!("link at {link}")));
    }

    let staging = dir.join(paths::EXE_STAGING_NAME);
    std::fs::write(&staging, image)?;
    if fsutil::sha256_file(&staging)? != my_hash {
        let _ = std::fs::remove_file(&staging);
        return Err(InstallError::Message(
            "the copy is not identical to the installer".to_string(),
        ));
    }
    // The Pulso that just quit may still be unmapping its image for a moment.
    let deadline = Instant::now() + fsutil::DELETE_PATIENCE;
    loop {
        match std::fs::rename(&staging, target) {
            Ok(()) => return Ok(()),
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(200)),
            Err(error) => {
                let _ = std::fs::remove_file(&staging);
                return Err(InstallError::Message(format!(
                    "cannot replace {}: {error}",
                    target.display()
                )));
            }
        }
    }
}

/// Shortcut, uninstall entry and (when on) the `Run` value, all pointing at the installed copy.
fn register(target: &Path, autostart: bool) -> Result<(), InstallError> {
    let dir = target
        .parent()
        .ok_or_else(|| InstallError::Message("the install path has no parent".to_string()))?;
    shortcuts::create(&paths::shortcut_path()?, target, dir)?;
    let bytes = std::fs::metadata(target)?.len();
    let size_kb = u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX);
    registry::write_uninstall_entry(target, size_kb)?;
    if autostart {
        registry::write_run_value(target)
    } else {
        registry::remove_run_value()
    }
}

/// Stores the autostart choice and, after the real dialog (which names the Android SDK
/// terms), the accepted adb pin version. A quiet install never records consent.
fn record_settings(autostart: bool, consent: bool) {
    let file = match paths::app_paths() {
        Ok(app) => app.config_file(),
        Err(error) => {
            log::warn!("install: settings not written: {error}");
            return;
        }
    };
    let mut config = match Config::load(&file) {
        Ok(config) => config,
        Err(error) => {
            log::warn!("install: the settings file is kept as it is: {error}");
            return;
        }
    };
    config.autostart = autostart;
    if consent && let Ok(pins) = pulso_adb::pin::compiled() {
        config.adb_consent_version = Some(pins.version);
    }
    if let Err(error) = config.save(&file) {
        log::warn!("install: settings not written: {error}");
    }
}

/// Starts the installed copy: tray only after a quiet install, else with its window.
fn start_installed(target: &Path, quiet: bool) -> Result<(), InstallError> {
    let mode = if quiet {
        "--autostart"
    } else {
        "--show-window"
    };
    start_detached(target, &[mode])
}

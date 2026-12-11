//! Per-user directories, computed by hand (no `directories` crate).
//!
//! Windows: `%APPDATA%\Pulso` (settings), `%LOCALAPPDATA%\Pulso` (data) and
//! `%LOCALAPPDATA%\Pulso\logs`. macOS: `~/Library/Application Support/Pulso` (settings and
//! data) and `~/Library/Logs/Pulso`. Any other OS (the CI jobs on Linux) follows the XDG
//! layout. Nothing is created here, and nothing is ever written to the install folder.

use std::path::{Path, PathBuf};

use crate::config::CONFIG_FILE_NAME;
use crate::error::CoreError;

/// Folder name on Windows and macOS.
const APP_FOLDER: &str = "Pulso";

/// Folder name in the XDG layout.
const XDG_FOLDER: &str = "pulso";

/// The directories Pulso writes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// Holds `config.json`.
    pub config_dir: PathBuf,
    /// Holds the journal and Pulso's own platform-tools copies.
    pub data_dir: PathBuf,
    /// Holds the rotated log files.
    pub log_dir: PathBuf,
}

impl AppPaths {
    /// The Windows layout, from the values of `%APPDATA%` and `%LOCALAPPDATA%`.
    pub fn windows(roaming: &Path, local: &Path) -> Self {
        let data_dir = local.join(APP_FOLDER);
        Self {
            config_dir: roaming.join(APP_FOLDER),
            log_dir: data_dir.join("logs"),
            data_dir,
        }
    }

    /// The macOS layout, from the user's home folder.
    pub fn macos(home: &Path) -> Self {
        let library = home.join("Library");
        let support = library.join("Application Support").join(APP_FOLDER);
        Self {
            config_dir: support.clone(),
            data_dir: support,
            log_dir: library.join("Logs").join(APP_FOLDER),
        }
    }

    /// The XDG layout, from the config, data and state base folders.
    pub fn xdg(config_home: &Path, data_home: &Path, state_home: &Path) -> Self {
        Self {
            config_dir: config_home.join(XDG_FOLDER),
            data_dir: data_home.join(XDG_FOLDER),
            log_dir: state_home.join(XDG_FOLDER).join("logs"),
        }
    }

    /// The AI folder: one state file per AI coding agent session (`crate::ai`).
    pub fn ai_dir(&self) -> PathBuf {
        self.data_dir.join(crate::ai::AI_FOLDER)
    }

    /// Full path of the settings file.
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE_NAME)
    }
}

/// Returns the per-user directories for this OS.
pub fn app_paths() -> Result<AppPaths, CoreError> {
    current()
}

#[cfg(windows)]
fn current() -> Result<AppPaths, CoreError> {
    let roaming = env_dir("APPDATA")?;
    let local = env_dir("LOCALAPPDATA")?;
    Ok(AppPaths::windows(&roaming, &local))
}

#[cfg(target_os = "macos")]
fn current() -> Result<AppPaths, CoreError> {
    let home = env_dir("HOME")?;
    Ok(AppPaths::macos(&home))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn current() -> Result<AppPaths, CoreError> {
    let home = env_dir("HOME")?;
    let config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|_| home.join(".config"));
    let local = home.join(".local");
    let data = env_dir("XDG_DATA_HOME").unwrap_or_else(|_| local.join("share"));
    let state = env_dir("XDG_STATE_HOME").unwrap_or_else(|_| local.join("state"));
    Ok(AppPaths::xdg(&config, &data, &state))
}

/// The value of an environment variable that must hold an absolute folder path.
fn env_dir(name: &'static str) -> Result<PathBuf, CoreError> {
    match std::env::var_os(name) {
        Some(value) if Path::new(&value).is_absolute() => Ok(PathBuf::from(value)),
        _ => Err(CoreError::NoUserDirectory(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_layout() {
        let roaming = Path::new("roaming");
        let local = Path::new("local");
        let paths = AppPaths::windows(roaming, local);
        assert_eq!(paths.config_dir, roaming.join("Pulso"));
        assert_eq!(paths.data_dir, local.join("Pulso"));
        assert_eq!(paths.ai_dir(), local.join("Pulso").join("ai"));
        assert_eq!(paths.log_dir, local.join("Pulso").join("logs"));
        let file = roaming.join("Pulso").join("config.json");
        assert_eq!(paths.config_file(), file);
    }

    #[test]
    fn macos_layout() {
        let home = Path::new("home");
        let paths = AppPaths::macos(home);
        let library = home.join("Library");
        let support = library.join("Application Support").join("Pulso");
        assert_eq!(paths.config_dir, support);
        assert_eq!(paths.data_dir, support);
        assert_eq!(paths.log_dir, library.join("Logs").join("Pulso"));
    }

    #[test]
    fn xdg_layout() {
        let config = Path::new("config");
        let data = Path::new("data");
        let state = Path::new("state");
        let paths = AppPaths::xdg(config, data, state);
        assert_eq!(paths.config_dir, config.join("pulso"));
        assert_eq!(paths.data_dir, data.join("pulso"));
        assert_eq!(paths.log_dir, state.join("pulso").join("logs"));
    }

    #[test]
    fn this_machine_has_user_directories() {
        let paths = app_paths().unwrap();
        assert!(paths.config_dir.is_absolute());
        assert!(paths.data_dir.is_absolute());
        assert!(paths.log_dir.is_absolute());
        assert!(paths.config_file().ends_with("config.json"));
    }

    #[test]
    fn a_missing_or_relative_variable_is_an_error() {
        let result = env_dir("PULSO_TEST_VARIABLE_THAT_IS_NOT_SET");
        assert!(matches!(result, Err(CoreError::NoUserDirectory(_))));
    }
}

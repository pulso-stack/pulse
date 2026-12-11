//! In-app uninstall on macOS (Help > Uninstall Pulso), minimal until M8: removes the
//! LaunchAgent, Pulso's entries in Claude Code's settings, Application Support (settings,
//! journal, downloaded Android tools) and Logs, then reveals Pulso.app in Finder so the user moves it to the Trash.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::launch_agent;
use crate::error::InstallError;
use crate::{fsutil, trace};

/// The `.app` bundle around the running exe (`Pulso.app/Contents/MacOS/pulso`).
fn app_bundle(exe: &Path) -> Option<PathBuf> {
    let bundle = exe.parent()?.parent()?.parent()?;
    bundle
        .extension()
        .is_some_and(|extension| extension == "app")
        .then(|| bundle.to_path_buf())
}

/// Removes everything Pulso wrote for this user.
pub fn run() -> Result<(), InstallError> {
    let mut problems: Vec<String> = Vec::new();
    if let Err(error) = launch_agent::remove() {
        problems.push(error.to_string());
    }
    let app =
        pulso_core::paths::app_paths().map_err(|error| InstallError::Message(error.to_string()))?;
    // Pulso's own entries in Claude Code's settings, if the user turned them on (only those).
    if let Some(claude_dir) = pulso_core::ai::claude::config_dir()
        && let Err(error) = pulso_core::ai::claude::turn_off_all(&claude_dir, &app.data_dir)
    {
        problems.push(format!(
            "Pulso's entries in Claude Code's settings: {error}"
        ));
    }
    for folder in [&app.log_dir, &app.data_dir, &app.config_dir] {
        if let Err(error) = fsutil::remove_tree(folder) {
            problems.push(error);
        }
    }
    if let Some(bundle) = std::env::current_exe().ok().as_deref().and_then(app_bundle) {
        let revealed = Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&bundle)
            .status();
        if let Err(error) = revealed {
            log::warn!("uninstall: Pulso.app could not be revealed: {error}");
        }
    }
    if problems.is_empty() {
        trace::line("uninstall: removed everything (move Pulso.app to the Trash to finish)");
        return Ok(());
    }
    Err(InstallError::Message(format!(
        "left behind: {}",
        problems.join("; ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_of_the_exe() {
        assert_eq!(
            app_bundle(Path::new("/Applications/Pulso.app/Contents/MacOS/pulso")),
            Some(PathBuf::from("/Applications/Pulso.app"))
        );
        assert_eq!(app_bundle(Path::new("/usr/local/bin/pulso")), None);
    }
}

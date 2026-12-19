//! Detects a run from the dmg or a translocated path (plan 4.2): "Move Pulso to the
//! Applications folder and open it from there."

use std::path::{Component, Path};

use crate::error::InstallError;

/// True when `exe` runs from a mounted disk image or from App Translocation.
pub fn is_translocated(exe: &Path) -> bool {
    let text = exe.to_string_lossy();
    text.starts_with("/Volumes/") || text.contains("/AppTranslocation/")
}

/// True when `exe` is inside `/Applications` or the `Applications` folder of `home`, and not
/// translocated: the places an app is installed to by dragging it there. The path is compared
/// as text, so the caller resolves links first; a path that still holds `..` is refused.
pub fn is_in_applications(exe: &Path, home: Option<&Path>) -> bool {
    let climbs = exe
        .components()
        .any(|part| matches!(part, Component::ParentDir));
    let user_folder = home.map(|home| home.join("Applications"));
    let inside = exe.starts_with("/Applications")
        || user_folder.is_some_and(|folder| exe.starts_with(folder));
    inside && !climbs && !is_translocated(exe)
}

/// Refuses to install from the dmg or a translocated copy.
pub fn check() -> Result<(), InstallError> {
    let exe = std::env::current_exe()?;
    if is_translocated(&exe) {
        return Err(InstallError::Refused(
            "Move Pulso to the Applications folder and open it from there.".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmg_and_translocated_paths() {
        assert!(is_translocated(Path::new(
            "/Volumes/Pulso/Pulso.app/Contents/MacOS/pulso"
        )));
        assert!(is_translocated(Path::new(
            "/private/var/folders/x/T/AppTranslocation/ABC/d/Pulso.app/Contents/MacOS/pulso"
        )));
        assert!(!is_translocated(Path::new(
            "/Applications/Pulso.app/Contents/MacOS/pulso"
        )));
    }

    #[test]
    fn only_an_applications_folder_counts_as_installed() {
        let home = Path::new("/Users/me");
        let inside = |path: &str| is_in_applications(Path::new(path), Some(home));
        assert!(inside("/Applications/Pulso.app/Contents/MacOS/pulso"));
        assert!(inside(
            "/Users/me/Applications/Pulso.app/Contents/MacOS/pulso"
        ));
        assert!(!inside(
            "/Users/me/Downloads/Pulso.app/Contents/MacOS/pulso"
        ));
        assert!(!inside("/Volumes/Pulso/Pulso.app/Contents/MacOS/pulso"));
        assert!(!inside(
            "/Volumes/Applications/Pulso.app/Contents/MacOS/pulso"
        ));
        assert!(!inside(
            "/private/var/folders/x/T/AppTranslocation/ABC/d/Pulso.app/Contents/MacOS/pulso"
        ));
        // A path that leaves the folder again.
        assert!(!inside(
            "/Applications/../Users/me/Downloads/Pulso.app/Contents/MacOS/pulso"
        ));
        // A folder whose name only starts like it, and another user's folder.
        assert!(!inside("/Applications2/Pulso.app/Contents/MacOS/pulso"));
        assert!(!inside(
            "/Users/other/Applications/Pulso.app/Contents/MacOS/pulso"
        ));
        assert!(!is_in_applications(
            Path::new("/Users/me/Applications/Pulso.app/Contents/MacOS/pulso"),
            None
        ));
    }
}

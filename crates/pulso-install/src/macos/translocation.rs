//! Detects a run from the dmg or a translocated path (plan 4.2): "Move Pulso to the
//! Applications folder and open it from there."

use std::path::Path;

use crate::error::InstallError;

/// True when `exe` runs from a mounted disk image or from App Translocation.
pub fn is_translocated(exe: &Path) -> bool {
    let text = exe.to_string_lossy();
    text.starts_with("/Volumes/") || text.contains("/AppTranslocation/")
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
}

//! LaunchAgent `io.github.pulso-stack.pulso.plist` (RunAtLoad, no KeepAlive) pointing at
//! `/Applications/Pulso.app/Contents/MacOS/pulso --autostart`. Written as a file only: it is
//! read by launchd at the next sign-in, so nothing is loaded or started here.

use std::path::PathBuf;

use crate::error::InstallError;
use crate::fsutil;

/// Label and file name of the LaunchAgent, fixed forever from the first release.
pub const LABEL: &str = "io.github.pulso-stack.pulso";
/// v0's LaunchAgent file (plan 7).
const V0_PLIST: &str = "io.github.pulso.plist";
/// The executable inside the installed bundle.
const APP_EXE: &str = "/Applications/Pulso.app/Contents/MacOS/pulso";

fn agents_dir() -> Result<PathBuf, InstallError> {
    match std::env::var_os("HOME") {
        Some(home) if std::path::Path::new(&home).is_absolute() => {
            Ok(PathBuf::from(home).join("Library").join("LaunchAgents"))
        }
        _ => Err(InstallError::Message("HOME is not set".to_string())),
    }
}

/// `~/Library/LaunchAgents/io.github.pulso-stack.pulso.plist`.
pub fn plist_path() -> Result<PathBuf, InstallError> {
    Ok(agents_dir()?.join(format!("{LABEL}.plist")))
}

/// The plist text.
pub fn plist_text() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>{LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{APP_EXE}</string>\n\
         \t\t<string>--autostart</string>\n\
         \t</array>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         \t<key>ProcessType</key>\n\
         \t<string>Interactive</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// Writes the LaunchAgent file (refuses when the path is a link).
pub fn write() -> Result<(), InstallError> {
    let path = plist_path()?;
    if fsutil::entry(&path)? == fsutil::Entry::Link {
        return Err(InstallError::Refused(format!(
            "{} is a link",
            path.display()
        )));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, plist_text())?;
    Ok(())
}

/// Removes the LaunchAgent file; a missing file is fine.
pub fn remove() -> Result<(), InstallError> {
    fsutil::delete_plain_file(&plist_path()?).map_err(InstallError::Message)
}

/// Removes v0's LaunchAgent file; true when there was one.
pub fn remove_v0() -> Result<bool, InstallError> {
    let path = agents_dir()?.join(V0_PLIST);
    if fsutil::entry(&path)? != fsutil::Entry::Plain {
        return Ok(false);
    }
    fsutil::delete_plain_file(&path).map_err(InstallError::Message)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_names_label_and_autostart() {
        let text = plist_text();
        assert!(text.contains("<string>io.github.pulso-stack.pulso</string>"));
        assert!(text.contains("<string>--autostart</string>"));
        assert!(text.contains("<key>RunAtLoad</key>"));
        assert!(!text.contains("KeepAlive"));
    }
}

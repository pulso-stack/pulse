//! Fixed locations. Nothing here comes from the command line or the environment block: the
//! folders are asked from the shell (`SHGetKnownFolderPath`), so `--uninstall-stage2` needs no
//! path argument and cannot be pointed somewhere else.

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use pulso_core::paths::AppPaths;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_RoamingAppData, FOLDERID_Startup,
    FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

use crate::error::InstallError;
use crate::fsutil;

/// Folder under `%LOCALAPPDATA%\Programs`.
pub const APP_DIR_NAME: &str = "Pulso";
/// The one PE file of the product.
pub const EXE_NAME: &str = "pulso.exe";
/// Name used while copying, renamed over [`EXE_NAME`] once verified.
pub const EXE_STAGING_NAME: &str = "pulso.exe.new";
/// Every file the installer can put in the install directory. The uninstaller deletes
/// exactly these names and nothing else there.
pub const INSTALLED_FILES: [&str; 2] = [EXE_NAME, EXE_STAGING_NAME];
/// Start Menu shortcut (directly in the per-user Programs folder).
pub const SHORTCUT_NAME: &str = "Pulso.lnk";
/// Stage-2 copies in `%TEMP%` are named `<prefix><pid>-<nanos>.exe`.
pub const TEMP_COPY_PREFIX: &str = "pulso-uninstall-";
/// Tauri's per-app folder under `%LOCALAPPDATA%` (the bundle identifier).
pub const WEBVIEW_DIR_NAME: &str = "io.github.pulso-stack.pulso";
/// v0's shortcut in the Startup folder (section 7 of the plan).
pub const V0_STARTUP_SHORTCUT: &str = "Pulso.lnk";

fn known_folder(id: &GUID, what: &str) -> Result<PathBuf, InstallError> {
    // SAFETY: `id` points to a constant GUID. On success the function returns a
    // NUL-terminated string allocated with CoTaskMemAlloc, which is copied and then freed
    // exactly once.
    let path = unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
            .map_err(|error| InstallError::Message(format!("no {what} folder: {error}")))?;
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0 as *const c_void));
        path
    };
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(InstallError::Message(format!(
            "the {what} folder is not an absolute path"
        )))
    }
}

/// `%LOCALAPPDATA%\Programs`.
pub fn programs_dir() -> Result<PathBuf, InstallError> {
    Ok(known_folder(&FOLDERID_LocalAppData, "local application data")?.join("Programs"))
}

/// `%LOCALAPPDATA%\Programs\Pulso`.
pub fn install_dir() -> Result<PathBuf, InstallError> {
    Ok(programs_dir()?.join(APP_DIR_NAME))
}

/// `%LOCALAPPDATA%\Programs\Pulso\pulso.exe`.
pub fn installed_exe() -> Result<PathBuf, InstallError> {
    Ok(install_dir()?.join(EXE_NAME))
}

/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Pulso.lnk`.
pub fn shortcut_path() -> Result<PathBuf, InstallError> {
    Ok(known_folder(&FOLDERID_Programs, "Start Menu programs")?.join(SHORTCUT_NAME))
}

/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\Pulso.lnk` (v0 only).
pub fn v0_startup_shortcut() -> Result<PathBuf, InstallError> {
    Ok(known_folder(&FOLDERID_Startup, "Startup")?.join(V0_STARTUP_SHORTCUT))
}

/// `C:\Windows`.
pub fn windows_dir() -> Result<PathBuf, InstallError> {
    known_folder(&FOLDERID_Windows, "Windows")
}

/// `%LOCALAPPDATA%\io.github.pulso-stack.pulso`: the WebView2 profile (`EBWebView`) of the
/// app window. Tauri puts it there by default, named after `identifier` in `tauri.conf.json`,
/// because `pulso-app` sets no data directory of its own.
pub fn webview_dir() -> Result<PathBuf, InstallError> {
    Ok(known_folder(&FOLDERID_LocalAppData, "local application data")?.join(WEBVIEW_DIR_NAME))
}

/// Pulso's settings, data and log folders, from the known folders (same layout as
/// `pulso_core::paths`).
pub fn app_paths() -> Result<AppPaths, InstallError> {
    let roaming = known_folder(&FOLDERID_RoamingAppData, "roaming application data")?;
    let local = known_folder(&FOLDERID_LocalAppData, "local application data")?;
    Ok(AppPaths::windows(&roaming, &local))
}

/// Path of the running exe.
pub fn current_exe() -> Result<PathBuf, InstallError> {
    std::env::current_exe().map_err(InstallError::Io)
}

/// True when the running exe is the installed copy.
pub fn running_from_install_dir() -> Result<bool, InstallError> {
    Ok(fsutil::same_file(&current_exe()?, &installed_exe()?))
}

/// Every path the installer writes: Programs folder, install directory, the fixed file names
/// in it, the shortcut. The first one that is a link, if any.
pub fn install_location_link() -> Result<Option<String>, InstallError> {
    let dir = install_dir()?;
    let mut candidates: Vec<PathBuf> = vec![programs_dir()?, dir.clone()];
    candidates.extend(INSTALLED_FILES.iter().map(|name| dir.join(name)));
    candidates.push(shortcut_path()?);
    fsutil::first_link(candidates.iter().map(PathBuf::as_path)).map_err(InstallError::Message)
}

/// Install location plus the settings, data, log and WebView2 folders (what the uninstaller
/// removes).
pub fn uninstall_location_link() -> Result<Option<String>, InstallError> {
    if let Some(link) = install_location_link()? {
        return Ok(Some(link));
    }
    let app = app_paths()?;
    let webview = webview_dir()?;
    let candidates: [&Path; 4] = [&app.config_dir, &app.data_dir, &app.log_dir, &webview];
    fsutil::first_link(candidates).map_err(InstallError::Message)
}

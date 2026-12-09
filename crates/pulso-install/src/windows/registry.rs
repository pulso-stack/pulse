//! HKCU entries: the "Installed apps" (uninstall) entry and the start-with-Windows `Run`
//! value. Key and value names are constants; no function here takes a key name from outside.

use std::ffi::{OsStr, OsString, c_void};
use std::path::Path;

use super::ffi::{self, HKEY_CURRENT_USER, wide, wide_os};
use crate::error::InstallError;

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Pulso";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Pulso";

fn status_error(what: &str, status: i32) -> InstallError {
    InstallError::Message(format!("cannot write HKCU\\{what}: error {status}"))
}

fn set_sz(key: &str, name: &str, value: &OsStr) -> Result<(), InstallError> {
    let key_w = wide(key);
    let name_w = wide(name);
    let value_w = wide_os(value);
    let bytes = u32::try_from(value_w.len() * 2)
        .map_err(|_| InstallError::Message("registry value too long".to_string()))?;
    // SAFETY: all strings are NUL-terminated UTF-16 buffers that outlive the call; `bytes`
    // is the size of `value_w` including its terminator.
    let status = unsafe {
        ffi::RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            ffi::REG_SZ,
            value_w.as_ptr().cast::<c_void>(),
            bytes,
        )
    };
    match status {
        ffi::ERROR_SUCCESS => Ok(()),
        _ => Err(status_error(&format!("{key}\\{name}"), status)),
    }
}

fn set_dword(key: &str, name: &str, value: u32) -> Result<(), InstallError> {
    let key_w = wide(key);
    let name_w = wide(name);
    let data = value.to_le_bytes();
    // SAFETY: as in `set_sz`; `data` is 4 bytes and outlives the call.
    let status = unsafe {
        ffi::RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            ffi::REG_DWORD,
            data.as_ptr().cast::<c_void>(),
            4,
        )
    };
    match status {
        ffi::ERROR_SUCCESS => Ok(()),
        _ => Err(status_error(&format!("{key}\\{name}"), status)),
    }
}

/// Reads a `REG_SZ` value; `None` when it does not exist or is not a string.
fn get_sz(key: &str, name: &str) -> Option<String> {
    let key_w = wide(key);
    let name_w = wide(name);
    let mut buffer = vec![0u16; 2048];
    let mut size = u32::try_from(buffer.len() * 2).ok()?;
    // SAFETY: the strings are NUL-terminated; `buffer` holds `size` bytes and outlives the
    // call; RegGetValueW writes at most `size` bytes and always NUL-terminates REG_SZ data.
    let status = unsafe {
        ffi::RegGetValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            ffi::RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &mut size,
        )
    };
    if status != ffi::ERROR_SUCCESS {
        return None;
    }
    let units = usize::try_from(size).ok()? / 2;
    let text = &buffer[..units.min(buffer.len())];
    let end = text
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..end]))
}

/// `"<exe>" <option>`.
pub fn quoted_command(exe: &Path, option: &str) -> OsString {
    let mut command = OsString::from("\"");
    command.push(exe);
    command.push("\" ");
    command.push(option);
    command
}

/// The entry Windows shows under Settings > Apps > Installed apps.
pub fn write_uninstall_entry(exe: &Path, size_kb: u32) -> Result<(), InstallError> {
    let install_dir = exe.parent().unwrap_or(exe);
    set_sz(UNINSTALL_KEY, "DisplayName", OsStr::new("Pulso"))?;
    set_sz(
        UNINSTALL_KEY,
        "DisplayVersion",
        OsStr::new(env!("CARGO_PKG_VERSION")),
    )?;
    set_sz(UNINSTALL_KEY, "Publisher", OsStr::new("pulso-stack"))?;
    set_sz(UNINSTALL_KEY, "DisplayIcon", exe.as_os_str())?;
    set_sz(UNINSTALL_KEY, "InstallLocation", install_dir.as_os_str())?;
    set_sz(
        UNINSTALL_KEY,
        "UninstallString",
        &quoted_command(exe, "--uninstall"),
    )?;
    set_sz(
        UNINSTALL_KEY,
        "URLInfoAbout",
        OsStr::new("https://github.com/pulso-stack/pulse"),
    )?;
    set_dword(UNINSTALL_KEY, "NoModify", 1)?;
    set_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    set_dword(UNINSTALL_KEY, "EstimatedSize", size_kb)?;
    Ok(())
}

/// Start with Windows: `"<exe>" --autostart`.
pub fn write_run_value(exe: &Path) -> Result<(), InstallError> {
    set_sz(RUN_KEY, RUN_VALUE, &quoted_command(exe, "--autostart"))
}

/// The current `Run` value, if any.
pub fn run_value() -> Option<String> {
    get_sz(RUN_KEY, RUN_VALUE)
}

/// Removes the `Run` value. A value that is already gone is not an error.
pub fn remove_run_value() -> Result<(), InstallError> {
    let run_key = wide(RUN_KEY);
    let run_value = wide(RUN_VALUE);
    // SAFETY: NUL-terminated constant strings.
    let status =
        unsafe { ffi::RegDeleteKeyValueW(HKEY_CURRENT_USER, run_key.as_ptr(), run_value.as_ptr()) };
    match status {
        ffi::ERROR_SUCCESS | ffi::ERROR_FILE_NOT_FOUND => Ok(()),
        _ => Err(InstallError::Message(format!(
            "cannot remove the Run value: error {status}"
        ))),
    }
}

/// Removes the `Run` value and the whole uninstall key. Returns what could not be removed.
pub fn remove_all() -> Vec<String> {
    let mut problems = Vec::new();
    if let Err(error) = remove_run_value() {
        problems.push(error.to_string());
    }
    // The sub-key name is a non-empty constant. (An empty name would make RegDeleteTreeW
    // empty the whole hive, which is why no caller can supply it.)
    let uninstall_key = wide(UNINSTALL_KEY);
    // SAFETY: NUL-terminated constant string.
    let status = unsafe { ffi::RegDeleteTreeW(HKEY_CURRENT_USER, uninstall_key.as_ptr()) };
    if status != ffi::ERROR_SUCCESS && status != ffi::ERROR_FILE_NOT_FOUND {
        problems.push(format!("uninstall key (tree): error {status}"));
    }
    // Covers the case where RegDeleteTreeW left the (now empty) key itself behind.
    // SAFETY: NUL-terminated constant string.
    let status = unsafe { ffi::RegDeleteKeyW(HKEY_CURRENT_USER, uninstall_key.as_ptr()) };
    if status != ffi::ERROR_SUCCESS && status != ffi::ERROR_FILE_NOT_FOUND {
        problems.push(format!("uninstall key: error {status}"));
    }
    problems
}

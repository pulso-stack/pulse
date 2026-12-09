//! Shortcuts through the shell's own COM object (`IShellLinkW` + `IPersistFile`): no script
//! host, no extra file. Writes the Start Menu shortcut; reads v0's Startup shortcut.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

use super::ffi::{wide, wide_os};
use crate::error::InstallError;

/// Target and arguments of a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    /// The program the shortcut starts.
    pub target: PathBuf,
    /// Its command-line arguments.
    pub arguments: String,
}

/// Runs `body` with COM initialised on this thread (apartment-threaded). When COM was
/// already initialised in another mode the body still runs; COM is only uninitialised when
/// this call initialised it.
fn with_com<T>(body: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: CoInitializeEx with no reserved pointer; a successful call (S_OK or S_FALSE)
    // is balanced by exactly one CoUninitialize below, after `body` has released every
    // interface pointer it created (they are owned by the closure and dropped on return).
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let result = body();
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Writes `link` (a `.lnk` file) pointing at `target`, started in `working_dir`.
pub fn create(link: &Path, target: &Path, working_dir: &Path) -> Result<(), InstallError> {
    let link_w = wide_os(link.as_os_str());
    let target_w = wide_os(target.as_os_str());
    let dir_w = wide_os(working_dir.as_os_str());
    let description = wide("Shows this PC's activity on an Android phone connected by USB");
    let result = with_com(|| {
        // SAFETY: COM is initialised by `with_com`; every string is a NUL-terminated UTF-16
        // buffer that outlives the calls.
        unsafe {
            let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell_link.SetPath(PCWSTR(target_w.as_ptr()))?;
            shell_link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))?;
            shell_link.SetDescription(PCWSTR(description.as_ptr()))?;
            shell_link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)?;
            let file: IPersistFile = shell_link.cast()?;
            file.Save(PCWSTR(link_w.as_ptr()), true)
        }
    });
    result.map_err(|error| {
        InstallError::Message(format!("cannot create the Start Menu shortcut: {error}"))
    })
}

fn until_nul(buffer: &[u16]) -> &[u16] {
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    &buffer[..end]
}

/// Reads target and arguments of an existing shortcut (never starts anything).
pub fn read(link: &Path) -> Result<LinkInfo, InstallError> {
    let link_w = wide_os(link.as_os_str());
    let result = with_com(|| {
        // SAFETY: COM is initialised by `with_com`; `link_w` is NUL-terminated; the output
        // buffers are passed as slices, whose length bounds what the shell writes.
        unsafe {
            let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let file: IPersistFile = shell_link.cast()?;
            file.Load(PCWSTR(link_w.as_ptr()), STGM_READ)?;
            let mut target = vec![0u16; 1024];
            shell_link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
            let mut arguments = vec![0u16; 2048];
            shell_link.GetArguments(&mut arguments)?;
            Ok((target, arguments))
        }
    });
    let (target, arguments) = result
        .map_err(|error| InstallError::Message(format!("cannot read the shortcut: {error}")))?;
    Ok(LinkInfo {
        target: PathBuf::from(String::from_utf16_lossy(until_nul(&target))),
        arguments: String::from_utf16_lossy(until_nul(&arguments)),
    })
}

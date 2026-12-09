//! Native message boxes for the two cases where the window cannot help (plan 4.5): the
//! WebView2 runtime is missing, and Pulso crashed. Windows only; on macOS the text goes to
//! the log (the window and the menu bar work there without an extra runtime).

#[cfg(not(windows))]
use crate::status;

/// Shows `text` with Yes / No; true when the user chose Yes.
#[cfg(windows)]
pub fn ask(text: &str) -> bool {
    const MB_YESNO: u32 = 0x0000_0004;
    const MB_ICONWARNING: u32 = 0x0000_0030;
    const IDYES: i32 = 6;
    windows_box::show(text, MB_YESNO | MB_ICONWARNING) == IDYES
}

/// Shows `text` with an OK button.
#[cfg(windows)]
pub fn tell(text: &str) {
    const MB_OK: u32 = 0;
    const MB_ICONERROR: u32 = 0x0000_0010;
    let _ = windows_box::show(text, MB_OK | MB_ICONERROR);
}

#[cfg(not(windows))]
/// Logs the question; there is no native box here, so the answer is no.
pub fn ask(text: &str) -> bool {
    log::warn!("{}: {text}", status::MESSAGE_TITLE);
    false
}

#[cfg(not(windows))]
/// Logs the message.
pub fn tell(text: &str) {
    log::error!("{}: {text}", status::MESSAGE_TITLE);
}

#[cfg(windows)]
mod windows_box {
    use std::ffi::c_void;
    use std::ptr;

    use crate::status;

    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    const MB_TOPMOST: u32 = 0x0004_0000;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn show(text: &str, kind: u32) -> i32 {
        let text = wide(text);
        let caption = wide(status::MESSAGE_TITLE);
        let kind = kind | MB_SETFOREGROUND | MB_TOPMOST;
        // SAFETY: both strings are NUL-terminated UTF-16 buffers that outlive the call; a
        // null owner window is allowed.
        unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), caption.as_ptr(), kind) }
    }
}

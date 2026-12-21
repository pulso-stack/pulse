//! Raw Win32 declarations of the install layer.
//!
//! Declared by hand (from the Windows SDK headers) instead of through the `windows` crate so
//! the exact C signatures are visible here; only COM (`IShellLinkW`, `IPersistFile`) and
//! `SHGetKnownFolderPath` go through the `windows` crate. Every import is an OS DLL from
//! System32. `TaskDialogIndirect` is NOT imported statically: it exists only in comctl32
//! version 6, which needs the application manifest, and a missing export would stop the exe
//! (and the unit-test binaries, which have no manifest) from loading at all. `dialog.rs`
//! looks it up at run time instead.

// The declarations mirror the SDK headers; not every constant is used on every path.
#![allow(dead_code)]

use std::ffi::c_void;

/// A kernel object handle; null means failure for the functions below.
pub type Handle = *mut c_void;
/// A registry key handle.
pub type Hkey = isize;

/// `HKEY_CURRENT_USER`: `(HKEY)(ULONG_PTR)((LONG)0x80000001)`, sign-extended on 64-bit.
pub const HKEY_CURRENT_USER: Hkey = 0x8000_0001_u32 as i32 as isize;

pub const ERROR_SUCCESS: i32 = 0;
pub const ERROR_FILE_NOT_FOUND: i32 = 2;
pub const ERROR_ALREADY_EXISTS: u32 = 183;
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const NO_ERROR: u32 = 0;

pub const SYNCHRONIZE: u32 = 0x0010_0000;
pub const EVENT_MODIFY_STATE: u32 = 0x0002;
pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
pub const WAIT_OBJECT_0: u32 = 0;
pub const INFINITE: u32 = 0xFFFF_FFFF;

pub const REG_SZ: u32 = 1;
pub const REG_DWORD: u32 = 4;
pub const RRF_RT_REG_SZ: u32 = 0x0000_0002;
pub const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
pub const KEY_READ: u32 = 0x0002_0019;

pub const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

pub const AF_INET: u32 = 2;
/// `TCP_TABLE_OWNER_PID_LISTENER`.
pub const TCP_TABLE_OWNER_PID_LISTENER: i32 = 3;

pub const MB_OK: u32 = 0x0000_0000;
pub const MB_OKCANCEL: u32 = 0x0000_0001;
pub const MB_YESNOCANCEL: u32 = 0x0000_0003;
pub const MB_ICONERROR: u32 = 0x0000_0010;
pub const MB_ICONWARNING: u32 = 0x0000_0030;
pub const MB_ICONINFORMATION: u32 = 0x0000_0040;
pub const MB_SETFOREGROUND: u32 = 0x0001_0000;
pub const IDOK: i32 = 1;
pub const IDCANCEL: i32 = 2;
pub const IDYES: i32 = 6;
pub const IDNO: i32 = 7;
pub const SW_SHOWNORMAL: i32 = 1;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
    pub fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> Handle;
    pub fn CreateEventW(
        attributes: *const c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> Handle;
    pub fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    pub fn SetEvent(event: Handle) -> i32;
    pub fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    pub fn CloseHandle(handle: Handle) -> i32;
    pub fn GetLastError() -> u32;
    pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    pub fn QueryFullProcessImageNameW(
        process: Handle,
        flags: u32,
        name: *mut u16,
        size: *mut u32,
    ) -> i32;
    pub fn GetModuleHandleW(name: *const u16) -> Handle;
    pub fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    pub fn GetProcAddress(module: Handle, name: *const u8) -> *const c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn RegSetKeyValueW(
        key: Hkey,
        sub_key: *const u16,
        value_name: *const u16,
        kind: u32,
        data: *const c_void,
        size: u32,
    ) -> i32;
    pub fn RegGetValueW(
        key: Hkey,
        sub_key: *const u16,
        value_name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
    pub fn RegDeleteKeyValueW(key: Hkey, sub_key: *const u16, value_name: *const u16) -> i32;
    pub fn RegDeleteTreeW(key: Hkey, sub_key: *const u16) -> i32;
    pub fn RegDeleteKeyW(key: Hkey, sub_key: *const u16) -> i32;
    pub fn RegOpenKeyExW(
        key: Hkey,
        sub_key: *const u16,
        options: u32,
        access: u32,
        result: *mut Hkey,
    ) -> i32;
    pub fn RegEnumKeyExW(
        key: Hkey,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write_time: *mut c_void,
    ) -> i32;
    pub fn RegCloseKey(key: Hkey) -> i32;
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    pub fn GetExtendedTcpTable(
        table: *mut c_void,
        size: *mut u32,
        order: i32,
        family: u32,
        class: i32,
        reserved: u32,
    ) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    pub fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32)
    -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn ShellExecuteW(
        owner: *mut c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
}

/// `TASKDIALOG_BUTTON` (commctrl.h, 1-byte packing).
#[repr(C, packed(1))]
pub struct TaskDialogButton {
    pub id: i32,
    pub text: *const u16,
}

/// `PFTASKDIALOGCALLBACK`.
pub type TaskDialogCallback = unsafe extern "system" fn(
    hwnd: *mut c_void,
    notification: u32,
    wparam: usize,
    lparam: isize,
    data: isize,
) -> i32;

/// `TASKDIALOGCONFIG` (commctrl.h, 1-byte packing; both unions are pointer-sized).
#[repr(C, packed(1))]
pub struct TaskDialogConfig {
    pub size: u32,
    pub parent: *mut c_void,
    pub instance: *mut c_void,
    pub flags: i32,
    pub common_buttons: i32,
    pub window_title: *const u16,
    pub main_icon: *const u16,
    pub main_instruction: *const u16,
    pub content: *const u16,
    pub button_count: u32,
    pub buttons: *const TaskDialogButton,
    pub default_button: i32,
    pub radio_count: u32,
    pub radios: *const TaskDialogButton,
    pub default_radio: i32,
    pub verification_text: *const u16,
    pub expanded_information: *const u16,
    pub expanded_control_text: *const u16,
    pub collapsed_control_text: *const u16,
    pub footer_icon: *const u16,
    pub footer: *const u16,
    pub callback: Option<TaskDialogCallback>,
    pub callback_data: isize,
    pub width: u32,
}

/// `TaskDialogIndirect`.
pub type TaskDialogIndirectFn = unsafe extern "system" fn(
    config: *const TaskDialogConfig,
    button: *mut i32,
    radio: *mut i32,
    verification_checked: *mut i32,
) -> i32;

pub const TDF_ENABLE_HYPERLINKS: i32 = 0x0001;
pub const TDF_ALLOW_DIALOG_CANCELLATION: i32 = 0x0008;
pub const TDF_VERIFICATION_FLAG_CHECKED: i32 = 0x0100;
pub const TDCBF_OK_BUTTON: i32 = 0x0001;
pub const TDCBF_CANCEL_BUTTON: i32 = 0x0008;
pub const TDCBF_RETRY_BUTTON: i32 = 0x0010;
pub const TDN_HYPERLINK_CLICKED: u32 = 3;
/// `TD_WARNING_ICON` = `MAKEINTRESOURCEW(-1)`.
pub const TD_WARNING_ICON: usize = 0xFFFF;
/// `TD_INFORMATION_ICON` = `MAKEINTRESOURCEW(-3)`.
pub const TD_INFORMATION_ICON: usize = 0xFFFD;

/// NUL-terminated UTF-16 copy of `text` for the calls above.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// NUL-terminated UTF-16 copy of an OS string (a path).
pub fn wide_os(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain(std::iter::once(0)).collect()
}

//! Canary DLL for the installer test T16 (tests/install-windows.ps1). Never shipped.
//!
//! Built with plain `rustc --crate-type cdylib` and copied under the names of DLLs that
//! pulso.exe imports or that Windows loads on its behalf. If Windows ever loads one of the
//! copies (DLL search-order hijacking from the folder of the exe), `DllMain` creates the file
//! `<path of this DLL>.loaded` and the test fails.

use std::ffi::c_void;

const DLL_PROCESS_ATTACH: u32 = 1;
const MAX_PATH: usize = 260;
const GENERIC_WRITE: u32 = 0x4000_0000;
const CREATE_ALWAYS: u32 = 2;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID_HANDLE_VALUE: isize = -1;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: *mut c_void,
    ) -> isize;
    fn CloseHandle(handle: isize) -> i32;
}

/// # Safety
/// Called by the Windows loader only.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let suffix: Vec<u16> = ".loaded".encode_utf16().collect();
        let mut path = [0u16; MAX_PATH + 16];
        // SAFETY: the buffer holds MAX_PATH UTF-16 units, the size passed.
        let length =
            unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), MAX_PATH as u32) } as usize;
        if length > 0 && length < MAX_PATH {
            path[length..length + suffix.len()].copy_from_slice(&suffix);
            // The array is zeroed, so the name stays NUL-terminated after the suffix.
            // SAFETY: `path` is a NUL-terminated UTF-16 string; no other pointer is used.
            let file = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    std::ptr::null_mut(),
                    CREATE_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if file != INVALID_HANDLE_VALUE {
                // SAFETY: a handle CreateFileW just returned.
                unsafe { CloseHandle(file) };
            }
        }
    }
    1
}

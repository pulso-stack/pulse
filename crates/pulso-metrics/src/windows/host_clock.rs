//! Host name (`GetComputerNameW`, the NetBIOS name = `%COMPUTERNAME%`, as v0) and local time
//! (`GetLocalTime`).

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::WindowsProgramming::GetComputerNameW;
use windows::core::PWSTR;

use super::parse;

/// The computer name, or `None` when Windows cannot give it.
pub fn computer_name() -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` is writable for `size` UTF-16 units and outlives the call; `size` is a
    // valid in/out pointer. On success Windows writes the name and its length without the NUL.
    let result = unsafe { GetComputerNameW(Some(PWSTR(buffer.as_mut_ptr())), &raw mut size) };
    result.ok()?;
    let length = usize::try_from(size).ok()?.min(buffer.len());
    let name = String::from_utf16_lossy(&buffer[..length]);
    (!name.is_empty()).then_some(name)
}

/// The PC's local time as `YYYY-MM-DDTHH:MM:SS`.
pub fn local_time() -> String {
    // SAFETY: GetLocalTime has no preconditions and returns the structure by value.
    let now = unsafe { GetLocalTime() };
    parse::format_local_time(
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_computer_has_a_name() {
        let name = computer_name().unwrap();
        assert!(!name.is_empty());
        if let Ok(expected) = std::env::var("COMPUTERNAME") {
            assert!(name.eq_ignore_ascii_case(&expected), "{name} vs {expected}");
        }
    }

    #[test]
    fn the_clock_has_the_contract_format() {
        let time = local_time();
        assert_eq!(time.len(), 19, "{time}");
        assert_eq!(&time[4..5], "-");
        assert_eq!(&time[10..11], "T");
    }
}

//! Fixed drives: `GetLogicalDrives`, `GetDriveTypeW`, `GetVolumeInformationW`,
//! `GetDiskFreeSpaceExW`. Same rows as v0 (`Win32_LogicalDisk` with `DriveType=3`, size > 0).

use pulso_core::model::Disk;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::core::PCWSTR;

use super::parse;

/// `DRIVE_FIXED` from WinBase.h.
const DRIVE_FIXED: u32 = 3;

/// Every fixed drive with a size, in drive-letter order. A drive that cannot be read (for
/// example locked by BitLocker) is left out; only a failing drive list is an error.
pub fn read() -> Result<Vec<Disk>, String> {
    // SAFETY: GetLogicalDrives has no parameters and no preconditions.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err("could not list the drives".to_string());
    }
    let mut disks = Vec::new();
    for (index, letter) in (b'A'..=b'Z').enumerate() {
        if mask & (1u32 << index) == 0 {
            continue;
        }
        let letter = char::from(letter);
        if let Some(disk) = read_drive(letter) {
            disks.push(disk);
        }
    }
    Ok(disks)
}

fn read_drive(letter: char) -> Option<Disk> {
    let root: Vec<u16> = format!("{letter}:\\")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let root = PCWSTR(root.as_ptr());
    // SAFETY: `root` points to a NUL-terminated UTF-16 string that outlives the call.
    let kind = unsafe { GetDriveTypeW(root) };
    if kind != DRIVE_FIXED {
        return None;
    }
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    // SAFETY: `root` as above; the two out pointers are to live u64 values of this frame.
    let sizes =
        unsafe { GetDiskFreeSpaceExW(root, None, Some(&raw mut total), Some(&raw mut free)) };
    sizes.ok()?;
    let mut label = [0u16; 261];
    // SAFETY: `root` as above; the label buffer is a live, writable slice whose length the
    // binding passes to Windows; the other outputs are not requested.
    let volume =
        unsafe { GetVolumeInformationW(root, Some(&mut label[..]), None, None, None, None) };
    let label = volume.ok().map(|()| parse::utf16_until_nul(&label));
    parse::disk(format!("{letter}:"), label, total, free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_drive_is_listed() {
        let disks = read().unwrap();
        assert!(!disks.is_empty());
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let found = disks
            .iter()
            .find(|disk| disk.name.eq_ignore_ascii_case(&system));
        let disk = found.unwrap_or_else(|| panic!("{system} not in {disks:?}"));
        assert!(disk.total > 0 && disk.free <= disk.total);
        assert!((0.0..=100.0).contains(&disk.usage));
        assert_ne!(disk.label.as_deref(), Some(""));
    }
}

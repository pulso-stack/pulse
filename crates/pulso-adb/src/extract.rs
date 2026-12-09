//! Extraction of the downloaded zip: an allowlist of files, nothing else (plan 5.2).
//!
//! Names from the archive never become paths: an entry is written only when its name equals
//! `platform-tools/<allowlisted file>`, and then to a path built from the allowlist. An
//! archive with any entry that tries to leave its folder is refused as a whole.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::pin::HostOs;

/// Folder inside Google's zip that holds every file.
pub const ZIP_FOLDER: &str = "platform-tools";

/// Largest file extracted (adb is about 7 MB on Windows and 14 MB on macOS).
pub const MAX_ENTRY_SIZE: u64 = 32 * 1024 * 1024;

/// Most entries an archive may have.
pub const MAX_ENTRIES: usize = 4096;

/// Longest entry name accepted.
const MAX_NAME_LEN: usize = 512;

/// The licence text shipped with the tools; extracted when present.
const NOTICE: &str = "NOTICE.txt";

/// The files Pulso takes from the zip of one OS.
pub fn allowlist(os: HostOs) -> &'static [&'static str] {
    match os {
        HostOs::Windows => &["adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll", NOTICE],
        HostOs::MacOs => &["adb", NOTICE],
    }
}

/// Returns true for an allowlisted file that Google's zip, or a folder of tools, may lack.
pub fn is_optional(name: &str) -> bool {
    name == NOTICE
}

/// Why an archive was refused.
#[derive(Debug)]
pub enum ExtractError {
    /// A file could not be read or written on this PC.
    Io(io::Error),
    /// The file is not a zip archive Pulso can read.
    Archive(String),
    /// An entry tries to leave its folder, or an allowlisted name is not a plain file.
    UnsafeEntry,
    /// An allowlisted file is larger than the cap.
    TooLarge,
    /// A file name appears twice in the archive.
    Duplicate,
    /// An allowlisted file is not in the archive.
    Missing(&'static str),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not write the Android tools: {error}"),
            Self::Archive(detail) => write!(f, "not a readable zip archive: {detail}"),
            Self::UnsafeEntry => write!(f, "an entry of the archive leaves its folder"),
            Self::TooLarge => write!(f, "a file in the archive is too large"),
            Self::Duplicate => write!(f, "a file appears twice in the archive"),
            Self::Missing(name) => write!(f, "{name} is missing from the archive"),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<io::Error> for ExtractError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn archive_error(error: zip::result::ZipError) -> ExtractError {
    ExtractError::Archive(error.to_string())
}

fn open_error(error: io::Error) -> ExtractError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        ExtractError::Duplicate
    } else {
        ExtractError::Io(error)
    }
}

/// Returns true when an entry name stays inside the archive's own tree: relative, no `..`,
/// no drive or stream separator, no backslash, no NUL.
pub fn is_safe_name(raw: &[u8]) -> bool {
    let length_ok = !raw.is_empty() && raw.len() <= MAX_NAME_LEN;
    let bytes_ok = !raw.iter().any(|&b| matches!(b, 0 | b'\\' | b':'));
    let relative = !raw.starts_with(b"/");
    let no_parent = raw.split(|b| *b == b'/').all(|part| part != b"..");
    length_ok && bytes_ok && relative && no_parent
}

fn allowed_name(raw: &[u8], wanted: &'static [&'static str]) -> Option<&'static str> {
    let prefix = format!("{ZIP_FOLDER}/");
    let rest = raw.strip_prefix(prefix.as_bytes())?;
    wanted.iter().copied().find(|n| n.as_bytes() == rest)
}

fn write_entry<R: Read>(entry: &mut R, target: &Path, cap: u64) -> Result<(), ExtractError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options.open(target).map_err(open_error)?;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        // What cannot be read is the archive's fault (wrong checksum, broken deflate
        // stream); only what cannot be written is a problem of this PC.
        let count = match entry.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ExtractError::Archive(error.to_string())),
        };
        // Counted here as well, so a file that lies about its size is still caught.
        total += count as u64;
        if total > cap {
            return Err(ExtractError::TooLarge);
        }
        file.write_all(&chunk[..count])?;
    }
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn extract_entries<R: Read + Seek>(
    reader: R,
    os: HostOs,
    dest: &Path,
    cap: u64,
) -> Result<Vec<PathBuf>, ExtractError> {
    let mut archive = ZipArchive::new(reader).map_err(archive_error)?;
    if archive.len() > MAX_ENTRIES {
        return Err(ExtractError::Archive("too many entries".to_owned()));
    }
    // The zip reader keeps one entry per name, so a second `adb.exe` would never be seen
    // below; `create_new` in `write_entry` stays as a second line of defence.
    if archive.has_duplicate_names() {
        return Err(ExtractError::Duplicate);
    }
    let wanted = allowlist(os);
    let mut written: Vec<PathBuf> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(archive_error)?;
        let raw_name = entry.name_raw().to_vec();
        if !is_safe_name(&raw_name) || entry.enclosed_name().is_none() {
            return Err(ExtractError::UnsafeEntry);
        }
        if let Some(name) = allowed_name(&raw_name, wanted) {
            if entry.is_dir() || entry.is_symlink() {
                return Err(ExtractError::UnsafeEntry);
            }
            if entry.size() > cap {
                return Err(ExtractError::TooLarge);
            }
            let target = dest.join(name);
            write_entry(&mut entry, &target, cap)?;
            written.push(target);
        }
    }
    for name in wanted.iter().copied() {
        let present = written.iter().any(|path| path.ends_with(name));
        if !present && !is_optional(name) {
            return Err(ExtractError::Missing(name));
        }
    }
    make_executable(&dest.join(os.adb_file_name()))?;
    Ok(written)
}

/// Extracts the allowlisted files of `os` from a zip into the new directory `dest`, each
/// file capped at `cap` bytes. Returns the paths written.
///
/// `dest` must not exist: it is created here and removed again when anything fails.
pub fn extract<R: Read + Seek>(
    reader: R,
    os: HostOs,
    dest: &Path,
    cap: u64,
) -> Result<Vec<PathBuf>, ExtractError> {
    fs::create_dir(dest)?;
    let result = extract_entries(reader, os, dest, cap);
    if result.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    result
}

/// Extracts the allowlisted files of `os` from the zip file `zip` into the new
/// directory `dest`, with the standard size cap.
pub fn extract_file(zip: &Path, os: HostOs, dest: &Path) -> Result<Vec<PathBuf>, ExtractError> {
    let file = fs::File::open(zip)?;
    extract(file, os, dest, MAX_ENTRY_SIZE)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::testkit::build_zip;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("pulso-extract-{}-{tag}-{id}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn windows_entries() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("platform-tools/", b"".as_slice()),
            ("platform-tools/adb.exe", b"MZ adb".as_slice()),
            ("platform-tools/AdbWinApi.dll", b"MZ api".as_slice()),
            ("platform-tools/AdbWinUsbApi.dll", b"MZ usb".as_slice()),
            ("platform-tools/NOTICE.txt", b"notice".as_slice()),
            ("platform-tools/fastboot.exe", b"MZ fastboot".as_slice()),
            ("platform-tools/lib/extra.dll", b"MZ extra".as_slice()),
        ]
    }

    fn run(zip: Vec<u8>, os: HostOs, dest: &Path) -> Result<Vec<PathBuf>, ExtractError> {
        extract(Cursor::new(zip), os, dest, 1024)
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("the directory exists")
            .map(|entry| entry.expect("entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn only_the_allowlist_is_extracted() {
        for deflate in [false, true] {
            let dest = temp_dir("allowlist");
            let zip = build_zip(&windows_entries(), deflate);
            let written = run(zip, HostOs::Windows, &dest).expect("extracts");
            assert_eq!(written.len(), 4);
            let expected = "AdbWinApi.dll AdbWinUsbApi.dll NOTICE.txt adb.exe";
            assert_eq!(names_in(&dest).join(" "), expected);
            let adb = fs::read(dest.join("adb.exe")).expect("adb.exe");
            assert_eq!(adb, b"MZ adb");
            let _ = fs::remove_dir_all(&dest);
        }
    }

    #[test]
    fn macos_allowlist() {
        let dest = temp_dir("macos");
        let entries: [(&str, &[u8]); 3] = [
            ("platform-tools/adb", b"adb"),
            ("platform-tools/adb.exe", b"not for this OS"),
            ("platform-tools/fastboot", b"fastboot"),
        ];
        let written = run(build_zip(&entries, false), HostOs::MacOs, &dest).expect("extracts");
        assert_eq!(written, [dest.join("adb")]);
        assert_eq!(names_in(&dest), ["adb"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(dest.join("adb")).expect("adb");
            let mode = meta.permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn zip_slip_is_refused_and_nothing_is_left() {
        let bad_names = [
            "../evil.txt",
            "platform-tools/../../evil.txt",
            "platform-tools/../adb.exe",
            "/absolute.txt",
            "C:/drive.txt",
            "platform-tools\\adb.exe",
            "platform-tools/adb.exe:stream",
        ];
        for bad in bad_names {
            let dest = temp_dir("slip");
            let mut entries = windows_entries();
            entries.push((bad, b"evil".as_slice()));
            let result = run(build_zip(&entries, false), HostOs::Windows, &dest);
            assert!(matches!(result, Err(ExtractError::UnsafeEntry)), "{bad}");
            assert!(!dest.exists(), "{bad}");
            let outside = dest.with_file_name("evil.txt");
            assert!(!outside.exists(), "{bad}");
        }
    }

    #[test]
    fn missing_files_are_reported() {
        let dest = temp_dir("missing");
        let entries: [(&str, &[u8]); 2] = [
            ("platform-tools/adb.exe", b"MZ"),
            ("platform-tools/AdbWinApi.dll", b"MZ"),
        ];
        let result = run(build_zip(&entries, false), HostOs::Windows, &dest);
        assert!(matches!(
            result,
            Err(ExtractError::Missing("AdbWinUsbApi.dll"))
        ));
        assert!(!dest.exists());
    }

    #[test]
    fn the_notice_is_optional() {
        let dest = temp_dir("notice");
        let entries: [(&str, &[u8]); 1] = [("platform-tools/adb", b"adb")];
        let written = run(build_zip(&entries, false), HostOs::MacOs, &dest).expect("extracts");
        assert_eq!(written.len(), 1);
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn oversized_files_are_refused() {
        let dest = temp_dir("large");
        let big = vec![b'x'; 1025];
        let entries: [(&str, &[u8]); 1] = [("platform-tools/adb", &big)];
        for deflate in [false, true] {
            let result = run(build_zip(&entries, deflate), HostOs::MacOs, &dest);
            assert!(matches!(result, Err(ExtractError::TooLarge)));
            assert!(!dest.exists());
        }
        // A large file outside the allowlist is never read, so it does not matter.
        let entries: [(&str, &[u8]); 2] = [
            ("platform-tools/adb", b"adb"),
            ("platform-tools/systrace.zip", &big),
        ];
        run(build_zip(&entries, false), HostOs::MacOs, &dest).expect("extracts");
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn duplicate_names_are_refused() {
        let dest = temp_dir("duplicate");
        let mut entries = windows_entries();
        entries.push(("platform-tools/adb.exe", b"MZ other".as_slice()));
        let result = run(build_zip(&entries, false), HostOs::Windows, &dest);
        assert!(matches!(result, Err(ExtractError::Duplicate)), "{result:?}");
        assert!(!dest.exists());

        // Also when the repeated name is not on the allowlist.
        let mut entries = windows_entries();
        entries.push(("platform-tools/fastboot.exe", b"MZ other".as_slice()));
        let result = run(build_zip(&entries, true), HostOs::Windows, &dest);
        assert!(matches!(result, Err(ExtractError::Duplicate)), "{result:?}");
        assert!(!dest.exists());
    }

    #[test]
    fn a_damaged_entry_is_the_fault_of_the_archive() {
        let dest = temp_dir("damaged");
        let mut zip = build_zip(&windows_entries(), false);
        // The first place these bytes appear is the stored content of adb.exe; its
        // checksum in the headers no longer matches.
        let content = b"MZ adb";
        let found = zip.windows(content.len()).position(|part| part == content);
        let position = found.expect("the stored content");
        zip[position] ^= 0xFF;
        let result = run(zip, HostOs::Windows, &dest);
        let damaged = matches!(result, Err(ExtractError::Archive(_)));
        assert!(damaged, "{result:?}");
        assert!(!dest.exists());
    }

    #[test]
    fn garbage_is_not_an_archive() {
        let dest = temp_dir("garbage");
        let result = run(b"this is not a zip file".to_vec(), HostOs::Windows, &dest);
        assert!(matches!(result, Err(ExtractError::Archive(_))));
        assert!(!dest.exists());

        let mut cut = build_zip(&windows_entries(), false);
        cut.truncate(cut.len() / 2);
        let result = run(cut, HostOs::Windows, &dest);
        assert!(matches!(result, Err(ExtractError::Archive(_))));
        assert!(!dest.exists());
    }

    #[test]
    fn an_existing_destination_is_not_touched() {
        let dest = temp_dir("existing");
        fs::create_dir_all(&dest).expect("create");
        fs::write(dest.join("keep.txt"), b"keep").expect("write");
        let zip = build_zip(&windows_entries(), false);
        let result = run(zip, HostOs::Windows, &dest);
        assert!(matches!(result, Err(ExtractError::Io(_))));
        assert!(dest.join("keep.txt").exists());
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn safe_names() {
        assert!(is_safe_name(b"platform-tools/adb.exe"));
        assert!(is_safe_name(b"platform-tools/"));
        assert!(is_safe_name(b"platform-tools/lib64/libc++.dylib"));
        assert!(is_safe_name(b"a..b/c"));
        assert!(!is_safe_name(b""));
        assert!(!is_safe_name(b".."));
        assert!(!is_safe_name(b"a/../b"));
        assert!(!is_safe_name(b"/a"));
        assert!(!is_safe_name(b"a\\b"));
        assert!(!is_safe_name(b"a:b"));
        assert!(!is_safe_name(b"a\0b"));
        assert!(!is_safe_name(&[b'a'; MAX_NAME_LEN + 1]));
    }
}

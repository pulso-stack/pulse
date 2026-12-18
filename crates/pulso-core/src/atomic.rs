//! Whole-file writes that never leave half a file: a temporary file beside the target is
//! written, flushed to disk and renamed over it. Used for `config.json`, the AI state files
//! and the Claude Code settings Pulso edits.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// `name.json` becomes `name.json.tmp-<pid>`, in the same folder. Readers that look for
/// `*.json` never see it.
pub fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}

/// Writes `bytes` to `path` atomically and durably (flushed to disk before the rename). The
/// folder must exist. With `like` given, the new file gets those permissions: on Unix the
/// temporary file is created with that mode, so it is never readable by others even briefly;
/// on Windows the read-only flag is copied before the rename.
pub fn write_atomically(
    path: &Path,
    bytes: &[u8],
    like: Option<&fs::Permissions>,
) -> io::Result<()> {
    write_with(path, bytes, like, true)
}

/// Like `write_atomically`, without flushing to disk: for small files that are rewritten
/// often and cheap to lose in a power cut (the status line's usage numbers).
pub fn write_atomically_fast(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, bytes, None, false)
}

fn write_with(
    path: &Path,
    bytes: &[u8],
    like: Option<&fs::Permissions>,
    durable: bool,
) -> io::Result<()> {
    let temporary = temporary_path(path);
    let mut written = write_new_file(&temporary, bytes, like, durable);
    if let (Ok(()), Some(permissions), false) = (&written, like, cfg!(unix)) {
        written = fs::set_permissions(&temporary, permissions.clone());
    }
    if written.is_ok() {
        written = fs::rename(&temporary, path);
    }
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Creates (or truncates) `path` with `bytes`; on Unix with the mode of `like`, when given.
pub(crate) fn write_new_file(
    path: &Path,
    bytes: &[u8],
    like: Option<&fs::Permissions>,
    durable: bool,
) -> io::Result<()> {
    let mut options = fs::File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if let Some(permissions) = like {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(permissions.mode());
    }
    #[cfg(not(unix))]
    let _ = like;
    let mut file = options.open(path)?;
    // The mode above counts only for a new file: a temporary file left by an earlier run
    // keeps its own, so it is set again.
    #[cfg(unix)]
    if let Some(permissions) = like {
        file.set_permissions(permissions.clone())?;
    }
    file.write_all(bytes)?;
    match durable {
        true => file.sync_all(),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-atomic-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_temporary_file_does_not_keep_its_wider_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("stale-mode");
        let path = dir.join("copy.json");
        let stale = temporary_path(&path);
        fs::write(&stale, b"left by an earlier run").unwrap();
        fs::set_permissions(&stale, fs::Permissions::from_mode(0o644)).unwrap();
        let private = fs::Permissions::from_mode(0o600);
        write_atomically(&path, b"{}", Some(&private)).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_created_and_replaced_without_leftovers() {
        let dir = scratch_dir("replace");
        let path = dir.join("state.json");
        write_atomically(&path, b"one", None).unwrap();
        write_atomically(&path, b"two", None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(names(&dir), ["state.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_and_no_temporary_file() {
        let dir = scratch_dir("fail");
        let path = dir.join("missing-folder").join("state.json");
        assert!(write_atomically(&path, b"x", None).is_err());
        assert!(names(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn permissions_are_copied() {
        let dir = scratch_dir("permissions");
        let original = dir.join("original");
        fs::write(&original, b"x").unwrap();
        let mut permissions = fs::metadata(&original).unwrap().permissions();
        permissions.set_readonly(true);
        let path = dir.join("copy");
        write_atomically(&path, b"y", Some(&permissions)).unwrap();
        assert!(fs::metadata(&path).unwrap().permissions().readonly());
        let mut writable = fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        fs::set_permissions(&path, writable).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_temporary_name_is_beside_the_target() {
        let path = Path::new("folder").join("a.json");
        let temporary = temporary_path(&path);
        assert_eq!(temporary.parent(), path.parent());
        let name = temporary
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("a.json.tmp-"));
        assert!(!name.ends_with(".json"));
    }
}

//! File-system helpers shared by the OS layers. Nothing here ever follows a link: a symbolic
//! link, a junction or any other reparse point is reported, never opened, copied through or
//! descended into.

// macOS (minimal until M8) uses only part of these helpers.
#![cfg_attr(not(windows), allow(dead_code))]

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a delete is retried while another process (stage 1 exiting, an antivirus scan,
/// the app that just quit) still holds the file.
pub const DELETE_PATIENCE: Duration = Duration::from_secs(15);

/// What sits at a path, without following a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Nothing.
    Missing,
    /// A plain file or directory.
    Plain,
    /// A symbolic link, junction or other reparse point.
    Link,
}

#[cfg(windows)]
fn is_link(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Looks at `path` without following a link.
pub fn entry(path: &Path) -> io::Result<Entry> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if is_link(&metadata) => Ok(Entry::Link),
        Ok(_) => Ok(Entry::Plain),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Entry::Missing),
        Err(error) => Err(error),
    }
}

/// The first of `paths` that is a link, or an error naming a path that cannot be inspected.
pub fn first_link<'a, I>(paths: I) -> Result<Option<String>, String>
where
    I: IntoIterator<Item = &'a Path>,
{
    for path in paths {
        match entry(path) {
            Ok(Entry::Link) => return Ok(Some(path.display().to_string())),
            Ok(_) => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        }
    }
    Ok(None)
}

/// SHA-256 of a whole file, lower-case hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let data = std::fs::read(path)?;
    Ok(pulso_adb::pin::sha256_hex(&data))
}

fn comparable(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// True when both paths name the same file (case-insensitive on Windows).
pub fn same_file(a: &Path, b: &Path) -> bool {
    comparable(a) == comparable(b)
}

/// Deletes one plain file if it exists; retries for [`DELETE_PATIENCE`]. A link is refused.
pub fn delete_plain_file(path: &Path) -> Result<(), String> {
    let deadline = Instant::now() + DELETE_PATIENCE;
    loop {
        match entry(path) {
            Ok(Entry::Missing) => return Ok(()),
            Ok(Entry::Link) => return Err("is a link; not touched".to_string()),
            Ok(Entry::Plain) => {}
            Err(error) => return Err(error.to_string()),
        }
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if Instant::now() >= deadline => return Err(error.to_string()),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Removes the directory `dir` and everything under it, never following a link. A link
/// found inside is left in place and reported, so its parent directories stay too. Retries
/// the whole walk for [`DELETE_PATIENCE`] while files are still busy. A missing `dir` is fine.
pub fn remove_tree(dir: &Path) -> Result<(), String> {
    let deadline = Instant::now() + DELETE_PATIENCE;
    loop {
        match entry(dir) {
            Ok(Entry::Missing) => return Ok(()),
            Ok(Entry::Link) => return Err(format!("{} is a link; not touched", dir.display())),
            Ok(Entry::Plain) => {}
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
        let mut links = Vec::new();
        let result = remove_walk(dir, &mut links);
        if !links.is_empty() {
            return Err(format!("links left in place: {}", links.join(", ")));
        }
        match result {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("{}: {error}", dir.display()));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn remove_walk(dir: &Path, links: &mut Vec<String>) -> io::Result<()> {
    let mut first_error: Option<io::Error> = None;
    for item in std::fs::read_dir(dir)? {
        let path = item?.path();
        let outcome = match entry(&path)? {
            Entry::Missing => Ok(()),
            Entry::Link => {
                links.push(path.display().to_string());
                Ok(())
            }
            Entry::Plain if path.is_dir() => remove_walk(&path, links),
            Entry::Plain => std::fs::remove_file(&path),
        };
        if let Err(error) = outcome {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    if !links.is_empty() {
        return Ok(());
    }
    match std::fs::remove_dir(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pulso-fsutil-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn entries_without_following() {
        let dir = scratch("entry");
        let file = dir.join("a.txt");
        assert_eq!(entry(&file).expect("entry"), Entry::Missing);
        std::fs::write(&file, b"x").expect("write");
        assert_eq!(entry(&file).expect("entry"), Entry::Plain);
        assert_eq!(entry(&dir).expect("entry"), Entry::Plain);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tree_is_removed() {
        let dir = scratch("tree");
        std::fs::create_dir_all(dir.join("x").join("y")).expect("mkdir");
        std::fs::write(dir.join("x").join("y").join("f"), b"1").expect("write");
        std::fs::write(dir.join("g"), b"2").expect("write");
        remove_tree(&dir).expect("removed");
        assert_eq!(entry(&dir).expect("entry"), Entry::Missing);
        remove_tree(&dir).expect("missing is fine");
    }

    #[test]
    fn hashes_and_same_file() {
        let dir = scratch("hash");
        let a = dir.join("a");
        std::fs::write(&a, b"abc").expect("write");
        assert_eq!(
            sha256_file(&a).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(same_file(&a, &dir.join(".").join("a")));
        assert!(!same_file(&a, &dir.join("b")));
        delete_plain_file(&a).expect("deleted");
        delete_plain_file(&a).expect("missing is fine");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

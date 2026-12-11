//! The state files of the AI folder: one `session-<tool>-<id>.json` per agent session, holding
//! exactly `{"tool", "session", "state", "since"}`. Written by the hook (a separate, short-lived
//! process per event) atomically, read by the collector. A file that is too large, does not
//! parse or names an invalid session is ignored, never repaired.

use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::is_valid_session;
use crate::atomic;
use crate::model::{AiState, AiTool};

/// File name prefix of a session state file.
pub const SESSION_PREFIX: &str = "session-";

/// Largest state file that is read.
pub const MAX_STATE_BYTES: u64 = 4 * 1024;

/// What one session is doing, as stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFile {
    /// Which agent.
    pub tool: AiTool,
    /// The agent's session id (checked with `is_valid_session`).
    pub session: String,
    /// The state.
    pub state: AiState,
    /// When the session entered this state, Unix seconds.
    pub since: u64,
}

impl SessionFile {
    /// Parses the text of a state file; `None` when it is not a valid one.
    pub fn from_json(text: &[u8]) -> Option<Self> {
        let file: Self = serde_json::from_slice(text).ok()?;
        is_valid_session(&file.session).then_some(file)
    }
}

/// `session-claude-<id>.json`; `None` for an invalid id.
pub fn file_name(tool: AiTool, session: &str) -> Option<String> {
    if !is_valid_session(session) {
        return None;
    }
    Some(format!("{SESSION_PREFIX}{}-{session}.json", tool.as_str()))
}

/// True for a name the reader considers: `session-*.json`, nothing else (temporary files end
/// in `.tmp-<pid>`).
pub fn is_state_file_name(name: &str) -> bool {
    name.starts_with(SESSION_PREFIX) && name.ends_with(".json")
}

/// The path of the state file of `session` in `dir`.
pub fn path_of(dir: &Path, tool: AiTool, session: &str) -> Option<PathBuf> {
    file_name(tool, session).map(|name| dir.join(name))
}

/// Reads one state file; `None` when it is missing, too large or invalid.
pub fn read(path: &Path) -> Option<SessionFile> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return None;
    }
    SessionFile::from_json(&bytes)
}

/// Writes the state file of `state.session` in `dir`, creating the folder when needed.
pub fn write(dir: &Path, state: &SessionFile) -> io::Result<()> {
    let path = path_of(dir, state.tool, &state.session)
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "invalid session id"))?;
    let text = serde_json::to_vec(state).map_err(io::Error::other)?;
    fs::create_dir_all(dir)?;
    atomic::write_atomically(&path, &text, None)
}

/// Removes the state file of `session`; a missing file is not an error.
pub fn remove(dir: &Path, tool: AiTool, session: &str) -> io::Result<()> {
    let Some(path) = path_of(dir, tool, session) else {
        return Ok(());
    };
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Every valid state file in `dir`; a missing folder gives none.
pub fn read_all(dir: &Path) -> Vec<SessionFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let named = entries.flatten().filter(|entry| {
        let name = entry.file_name();
        name.to_str().is_some_and(is_state_file_name)
    });
    named.filter_map(|entry| read(&entry.path())).collect()
}

/// Temporary files older than this are leftovers of a writer that was killed mid-write.
pub const STALE_TEMPORARY: std::time::Duration = std::time::Duration::from_secs(3600);

/// Removes leftover temporary files (`*.tmp-<pid>`, see `crate::atomic`) older than
/// `STALE_TEMPORARY` from `dir`. Returns how many were removed.
pub fn sweep_temporaries(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| name.contains(".tmp-")) {
            continue;
        }
        let old = entry
            .metadata()
            .ok()
            .filter(|meta| meta.is_file())
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_TEMPORARY);
        if old && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Removes every session state file of `dir` ("Turn off"). Returns how many were removed.
pub fn remove_all(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let named = entries.flatten().filter(|entry| {
        let name = entry.file_name();
        name.to_str().is_some_and(is_state_file_name)
    });
    named
        .filter(|entry| fs::remove_file(entry.path()).is_ok())
        .count()
}

/// Removes the state files whose state began more than `max_age` seconds before `now`, and
/// files that are not valid state files: sessions that ended without a `SessionEnd` (a closed
/// terminal, a crash), and leftover temporary files. Returns how many were removed.
pub fn prune(dir: &Path, now: u64, max_age: u64) -> usize {
    let swept = sweep_temporaries(dir);
    let Ok(entries) = fs::read_dir(dir) else {
        return swept;
    };
    let mut removed = swept;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_state_file_name) {
            continue;
        }
        let path = entry.path();
        let stale = match read(&path) {
            Some(state) => now.saturating_sub(state.since) > max_age,
            None => entry.file_type().is_ok_and(|kind| kind.is_file()),
        };
        if stale && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-state-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn sample(session: &str, state: AiState, since: u64) -> SessionFile {
        SessionFile {
            tool: AiTool::Claude,
            session: session.to_string(),
            state,
            since,
        }
    }

    #[test]
    fn the_file_holds_exactly_four_keys() {
        let state = sample("abc-123", AiState::Waiting, 1_765_400_000);
        let text = serde_json::to_string(&state).unwrap();
        let expected =
            r#"{"tool":"claude","session":"abc-123","state":"waiting","since":1765400000}"#;
        assert_eq!(text, expected);
        assert_eq!(SessionFile::from_json(text.as_bytes()), Some(state));
    }

    #[test]
    fn invalid_files_are_refused() {
        let refused = [
            r#"{"tool":"claude","session":"../x","state":"waiting","since":1}"#,
            r#"{"tool":"claude","session":"a","state":"asleep","since":1}"#,
            r#"{"tool":"cursor","session":"a","state":"done","since":1}"#,
            r#"{"tool":"claude","session":"a","state":"done","since":-1}"#,
            r#"{"tool":"claude","session":"a","state":"done"}"#,
            r#"{"tool":"claude","session":"a","state":"done","since":1,"prompt":"hi"}"#,
            "[]",
            "",
            "not json",
        ];
        for text in refused {
            assert_eq!(SessionFile::from_json(text.as_bytes()), None, "{text}");
        }
    }

    #[test]
    fn names_are_built_only_from_valid_ids() {
        let name = file_name(AiTool::Claude, "abc-123").unwrap();
        assert_eq!(name, "session-claude-abc-123.json");
        assert!(is_state_file_name(&name));
        assert_eq!(file_name(AiTool::Claude, "../../x"), None);
        assert_eq!(file_name(AiTool::Claude, ""), None);
        assert!(!is_state_file_name("session-claude-a.json.tmp-42"));
        assert!(!is_state_file_name("settings.json"));
    }

    #[test]
    fn write_read_and_remove() {
        let dir = scratch_dir("write");
        let state = sample("s1", AiState::Working, 100);
        write(&dir, &state).unwrap();
        let path = path_of(&dir, AiTool::Claude, "s1").unwrap();
        assert_eq!(read(&path), Some(state.clone()));
        let replaced = sample("s1", AiState::Done, 200);
        write(&dir, &replaced).unwrap();
        assert_eq!(read_all(&dir), [replaced]);
        let names: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(names.len(), 1, "no temporary file is left");
        remove(&dir, AiTool::Claude, "s1").unwrap();
        remove(&dir, AiTool::Claude, "s1").unwrap();
        assert!(read_all(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_folder_reads_as_empty() {
        let dir = scratch_dir("missing");
        assert!(read_all(&dir).is_empty());
        assert_eq!(prune(&dir, 10, 1), 0);
        assert!(remove(&dir, AiTool::Claude, "s1").is_ok());
    }

    #[test]
    fn oversized_and_foreign_files_are_ignored() {
        let dir = scratch_dir("foreign");
        fs::create_dir_all(&dir).unwrap();
        let large = format!(
            r#"{{"tool":"claude","session":"big","state":"done","since":1,"x":"{}"}}"#,
            "a".repeat(MAX_STATE_BYTES as usize)
        );
        fs::write(dir.join("session-claude-big.json"), large).unwrap();
        fs::write(dir.join("notes.txt"), "hello").unwrap();
        fs::create_dir_all(dir.join("session-claude-folder.json")).unwrap();
        let good = sample("good", AiState::Idle, 5);
        write(&dir, &good).unwrap();
        assert_eq!(read_all(&dir), [good]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_and_broken_files_are_pruned() {
        let dir = scratch_dir("prune");
        write(&dir, &sample("old", AiState::Working, 1_000)).unwrap();
        write(&dir, &sample("new", AiState::Working, 9_000)).unwrap();
        fs::write(dir.join("session-claude-broken.json"), "{").unwrap();
        fs::write(dir.join("keep.txt"), "not ours to judge").unwrap();
        assert_eq!(prune(&dir, 10_000, 5_000), 2);
        let left: Vec<String> = read_all(&dir).into_iter().map(|s| s.session).collect();
        assert_eq!(left, ["new"]);
        assert!(dir.join("keep.txt").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftovers_and_all_sessions_can_be_removed() {
        let dir = scratch_dir("sweep");
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("session-claude-a.json.tmp-123");
        fs::write(&old, "{").unwrap();
        let aged =
            std::time::SystemTime::now() - STALE_TEMPORARY - std::time::Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(aged)
            .unwrap();
        let fresh = dir.join("session-claude-b.json.tmp-456");
        fs::write(&fresh, "{").unwrap();
        assert_eq!(sweep_temporaries(&dir), 1);
        assert!(
            !old.exists() && fresh.exists(),
            "a writer may still be using a fresh one"
        );
        write(&dir, &sample("a", AiState::Done, 1)).unwrap();
        write(&dir, &sample("b", AiState::Waiting, 2)).unwrap();
        fs::write(dir.join("keep.txt"), "x").unwrap();
        assert_eq!(remove_all(&dir), 2);
        assert!(read_all(&dir).is_empty());
        assert!(dir.join("keep.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

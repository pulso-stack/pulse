//! Journal of what Pulso changed on each phone (`phone-journal.json`, plan 5.5).
//!
//! Every change is written here before it is applied, so it can be undone after a crash, a
//! pulled cable or a restart. Writes are atomic (temporary file, then rename). The entry of
//! a phone that has not been set up for 30 days expires; while a phone is in use its entry
//! gets a new date once a day (`Phone::configure`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::commands;

/// File name of the journal inside Pulso's data directory.
pub const JOURNAL_FILE: &str = "phone-journal.json";

/// How long an entry waits for its phone to come back, counted from `applied_at`: 30 days.
pub const EXPIRY_SECS: u64 = 30 * 24 * 60 * 60;

/// Most phones kept in the journal.
pub const MAX_ENTRIES: usize = 64;

/// Largest journal file that is read.
const MAX_FILE_SIZE: u64 = 64 * 1024;

/// Version of the file format.
const FORMAT: u32 = 1;

/// What Pulso changed on one phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalEntry {
    /// Port of the reverse rule `tcp:<port> -> tcp:<port>`.
    pub port: u16,
    /// True when Pulso created the reverse rule (it removes only its own).
    pub reverse_created: bool,
    /// `stay_on_while_plugged_in` before Pulso changed it; `None` when it was not changed.
    pub original_stayon: Option<u8>,
    /// The value found on the phone after Pulso's change.
    pub written_stayon: Option<u8>,
    /// When the last change was applied, or when the phone was last set up while this
    /// entry existed (renewed at most once a day), in seconds since the Unix epoch.
    pub applied_at: u64,
}

impl JournalEntry {
    /// An entry that records no change yet.
    pub fn new(port: u16, now: u64) -> Self {
        Self {
            port,
            reverse_created: false,
            original_stayon: None,
            written_stayon: None,
            applied_at: now,
        }
    }

    /// Returns true when there is nothing to undo.
    pub fn is_empty(&self) -> bool {
        !self.reverse_created && self.written_stayon.is_none()
    }

    fn is_sane(&self) -> bool {
        let original_ok = self.original_stayon.is_none_or(|value| value <= 7);
        let written_ok = self.written_stayon.is_none_or(|value| value <= 7);
        self.port != 0 && original_ok && written_ok
    }
}

#[derive(Deserialize)]
struct StoredFile {
    version: u32,
    phones: BTreeMap<String, JournalEntry>,
}

#[derive(Serialize)]
struct FileToStore<'a> {
    version: u32,
    phones: &'a BTreeMap<String, JournalEntry>,
}

/// The journal: one entry per phone serial, mirrored in a file.
#[derive(Debug)]
pub struct Journal {
    path: PathBuf,
    entries: BTreeMap<String, JournalEntry>,
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Writes `bytes` to `path` through a temporary file in the same directory and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(".tmp");
    let temp = PathBuf::from(temp_name);
    let mut file = fs::File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)
}

fn read_entries(path: &Path) -> Option<BTreeMap<String, JournalEntry>> {
    let size = fs::metadata(path).ok()?.len();
    if size > MAX_FILE_SIZE {
        log::warn!("phone journal ignored: the file is too large");
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<StoredFile>(&text) {
        Ok(file) if file.version == FORMAT => Some(file.phones),
        Ok(_) => {
            log::warn!("phone journal ignored: unknown format version");
            None
        }
        Err(error) => {
            log::warn!("phone journal ignored: {error}");
            None
        }
    }
}

fn keep(serial: &str, entry: &JournalEntry, now: u64) -> bool {
    let fresh = now.saturating_sub(entry.applied_at) <= EXPIRY_SECS;
    fresh && entry.is_sane() && commands::is_valid_serial(serial)
}

impl Journal {
    /// Loads the journal at `path`. A missing or unreadable file gives an empty journal;
    /// expired and invalid entries are dropped.
    pub fn load(path: &Path, now: u64) -> Self {
        let mut entries = read_entries(path).unwrap_or_default();
        entries.retain(|serial, entry| keep(serial, entry, now));
        while entries.len() > MAX_ENTRIES {
            let _ = entries.pop_last();
        }
        Self {
            path: path.to_path_buf(),
            entries,
        }
    }

    /// The file this journal is stored in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entry of one phone.
    pub fn get(&self, serial: &str) -> Option<&JournalEntry> {
        self.entries.get(serial)
    }

    /// Serials of every phone with an entry.
    pub fn serials(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// Number of phones with an entry.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true when no phone has an entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Stores the entry of one phone and writes the file before returning.
    pub fn set(&mut self, serial: &str, entry: JournalEntry) -> io::Result<()> {
        if !commands::is_valid_serial(serial) || !entry.is_sane() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid journal entry",
            ));
        }
        if self.entries.get(serial) == Some(&entry) {
            return Ok(());
        }
        let is_new = !self.entries.contains_key(serial);
        if is_new && self.entries.len() >= MAX_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "phone journal is full",
            ));
        }
        self.entries.insert(serial.to_owned(), entry);
        self.save()
    }

    /// Removes the entry of one phone and writes the file before returning.
    pub fn remove(&mut self, serial: &str) -> io::Result<()> {
        if self.entries.remove(serial).is_none() {
            return Ok(());
        }
        self.save()
    }

    /// Forgets every phone ("keep the phone as it is").
    pub fn clear(&mut self) -> io::Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        self.entries.clear();
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let file = FileToStore {
            version: FORMAT,
            phones: &self.entries,
        };
        let text = serde_json::to_string_pretty(&file).map_err(io::Error::from)?;
        write_atomic(&self.path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_file(tag: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("pulso-journal-{}-{tag}-{id}", std::process::id());
        std::env::temp_dir().join(name).join(JOURNAL_FILE)
    }

    fn cleanup(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    fn entry(now: u64) -> JournalEntry {
        JournalEntry {
            port: 8080,
            reverse_created: true,
            original_stayon: Some(0),
            written_stayon: Some(2),
            applied_at: now,
        }
    }

    #[test]
    fn missing_file_is_an_empty_journal() {
        let path = temp_file("missing");
        let journal = Journal::load(&path, 1000);
        assert!(journal.is_empty());
        assert_eq!(journal.len(), 0);
        assert!(!path.exists());
        cleanup(&path);
    }

    #[test]
    fn entries_survive_a_reload() {
        let path = temp_file("reload");
        let mut journal = Journal::load(&path, 1000);
        journal.set("a1b2c3d4", entry(1000)).expect("write");
        let other = JournalEntry::new(8081, 1000);
        journal.set("other-1", other).expect("write");

        let reloaded = Journal::load(&path, 2000);
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.get("a1b2c3d4"), Some(&entry(1000)));
        assert_eq!(reloaded.serials(), ["a1b2c3d4", "other-1"]);
        assert!(!path.with_extension("json.tmp").exists());
        cleanup(&path);
    }

    #[test]
    fn remove_and_clear_are_written() {
        let path = temp_file("remove");
        let mut journal = Journal::load(&path, 1000);
        journal.set("a", entry(1000)).expect("write");
        journal.set("b", entry(1000)).expect("write");
        journal.remove("a").expect("write");
        journal.remove("never-there").expect("nothing to do");
        assert_eq!(Journal::load(&path, 1000).serials(), ["b"]);
        journal.clear().expect("write");
        assert!(Journal::load(&path, 1000).is_empty());
        cleanup(&path);
    }

    #[test]
    fn entries_expire_after_thirty_days() {
        let path = temp_file("expiry");
        let mut journal = Journal::load(&path, 1000);
        journal.set("old", entry(1000)).expect("write");
        let later = entry(1000 + EXPIRY_SECS);
        journal.set("new", later).expect("write");

        let on_the_last_day = Journal::load(&path, 1000 + EXPIRY_SECS);
        assert_eq!(on_the_last_day.len(), 2);
        let one_second_later = Journal::load(&path, 1001 + EXPIRY_SECS);
        assert_eq!(one_second_later.serials(), ["new"]);
        cleanup(&path);
    }

    #[test]
    fn a_damaged_file_is_ignored() {
        let path = temp_file("damaged");
        write_atomic(&path, b"{ not json").expect("write");
        assert!(Journal::load(&path, 1000).is_empty());

        let unknown = br#"{"version":1,"phones":{"a":{"port":1,"surprise":true}}}"#;
        write_atomic(&path, unknown).expect("write");
        assert!(Journal::load(&path, 1000).is_empty());

        let future = br#"{"version":2,"phones":{}}"#;
        write_atomic(&path, future).expect("write");
        assert!(Journal::load(&path, 1000).is_empty());

        // A journal that works again after being damaged.
        let mut journal = Journal::load(&path, 1000);
        journal.set("a", entry(1000)).expect("write");
        assert_eq!(Journal::load(&path, 1000).len(), 1);
        cleanup(&path);
    }

    #[test]
    fn invalid_entries_are_dropped_or_refused() {
        let path = temp_file("invalid");
        let stored = r#"{"version":1,"phones":{
            "bad serial":{"port":8080,"reverse_created":true,
                "original_stayon":null,"written_stayon":null,"applied_at":1000},
            "zero":{"port":0,"reverse_created":true,
                "original_stayon":null,"written_stayon":null,"applied_at":1000},
            "nine":{"port":8080,"reverse_created":true,
                "original_stayon":9,"written_stayon":2,"applied_at":1000},
            "good":{"port":8080,"reverse_created":true,
                "original_stayon":0,"written_stayon":2,"applied_at":1000}}}"#;
        write_atomic(&path, stored.as_bytes()).expect("write");
        let mut journal = Journal::load(&path, 1000);
        assert_eq!(journal.serials(), ["good"]);

        assert!(journal.set("bad serial", entry(1000)).is_err());
        assert!(journal.set("zero", JournalEntry::new(0, 1000)).is_err());
        assert_eq!(journal.len(), 1);
        cleanup(&path);
    }

    #[test]
    fn empty_entries() {
        assert!(JournalEntry::new(8080, 1).is_empty());
        assert!(!entry(1).is_empty());
        let mut only_reverse = JournalEntry::new(8080, 1);
        only_reverse.reverse_created = true;
        assert!(!only_reverse.is_empty());
    }

    #[test]
    fn the_clock_runs() {
        assert!(unix_now() > 1_700_000_000);
    }
}

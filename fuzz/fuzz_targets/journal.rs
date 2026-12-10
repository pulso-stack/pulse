//! The phone journal (settings to restore on each phone) is read back from disk at start.
//! Any file content must load without panicking, and only sane entries survive.
#![no_main]

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use libfuzzer_sys::fuzz_target;
use pulso_adb::journal::Journal;

static RUN: AtomicU64 = AtomicU64::new(0);

/// A fixed "now" well after any plausible `applied_at`, plus the edge of the clock.
const NOWS: [u64; 3] = [1_800_000_000, 0, u64::MAX];

fuzz_target!(|data: &[u8]| {
    let dir = std::env::temp_dir().join(format!(
        "pulso-fuzz-journal-{}-{}",
        std::process::id(),
        RUN.fetch_add(1, Ordering::Relaxed)
    ));
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("journal.json");
    if fs::write(&path, data).is_ok() {
        for now in NOWS {
            let journal = Journal::load(&path, now);
            for serial in journal.serials() {
                assert!(journal.get(&serial).is_some());
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
});

//! Extraction of the platform-tools zip: any archive either fails cleanly (and leaves no
//! destination folder behind) or writes only allowlisted files inside the destination.
#![no_main]

use std::fs;
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

use libfuzzer_sys::fuzz_target;
use pulso_adb::extract;
use pulso_adb::pin::HostOs;

static RUN: AtomicU64 = AtomicU64::new(0);

/// Per-file cap, small so that a fuzzed "zip bomb" stays cheap.
const CAP: u64 = 1024 * 1024;

fuzz_target!(|data: &[u8]| {
    let root = std::env::temp_dir().join(format!(
        "pulso-fuzz-extract-{}-{}",
        std::process::id(),
        RUN.fetch_add(1, Ordering::Relaxed)
    ));
    if fs::create_dir_all(&root).is_err() {
        return;
    }
    for os in [HostOs::Windows, HostOs::MacOs] {
        let dest = root.join("platform-tools");
        match extract::extract(Cursor::new(data), os, &dest, CAP) {
            Ok(written) => {
                let allowed = extract::allowlist(os);
                for path in &written {
                    // Allowlisted names are bare file names: each file sits right in `dest`.
                    assert_eq!(
                        path.parent(),
                        Some(dest.as_path()),
                        "{} is outside the destination",
                        path.display()
                    );
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    assert!(
                        allowed.contains(&name.as_ref()),
                        "{name} is not allowlisted"
                    );
                }
                let _ = fs::remove_dir_all(&dest);
            }
            Err(_) => assert!(
                !dest.exists(),
                "a failed extraction left {}",
                dest.display()
            ),
        }
    }
    let _ = fs::remove_dir_all(&root);
});

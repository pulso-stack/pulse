//! The file logger end to end. A process has one global logger, so this file holds a single
//! test: it starts the logger in a scratch folder, writes lines of each kind and reads the
//! file back.

use std::fs;
use std::path::{Path, PathBuf};

use pulso_core::logging;

fn is_log_file(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with(logging::BASENAME) && name.ends_with(".log")
}

fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).expect("read the log folder") {
        let path = entry.expect("folder entry").path();
        if is_log_file(&path) {
            files.push(path);
        }
    }
    files
}

fn fits(kind: char, symbol: char) -> bool {
    match kind {
        'd' => symbol.is_ascii_digit(),
        other => other == symbol,
    }
}

fn looks_like_a_time_stamp(text: &str) -> bool {
    let pattern = "dddd-dd-dd dd:dd:dd";
    let mut pairs = pattern.chars().zip(text.chars());
    text.len() == pattern.len() && pairs.all(|(kind, symbol)| fits(kind, symbol))
}

#[test]
fn the_log_file_has_v0_lines() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pulso-logging-init");
    let _ = fs::remove_dir_all(&dir);
    let handle = logging::init(&dir.join("logs"), false).expect("start the logger");
    log::info!("Pulso: server at http://localhost:8080/");
    log::warn!("port 8080 is answered by another program");
    log::error!("first line\nsecond line");
    log::debug!("not written at the default level");
    handle.flush();

    let files = log_files(&dir.join("logs"));
    assert_eq!(files.len(), 1, "{files:?}");
    let text = fs::read_to_string(&files[0]).expect("read the log file");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    let expected = [
        "  Pulso: server at http://localhost:8080/",
        "  WARNING: port 8080 is answered by another program",
        "  ERROR: first line second line",
    ];
    for (line, ending) in lines.iter().zip(expected) {
        assert!(line.len() > 19, "{line}");
        let (stamp, rest) = line.split_at(19);
        assert!(looks_like_a_time_stamp(stamp), "{line}");
        assert_eq!(rest, ending);
    }
}

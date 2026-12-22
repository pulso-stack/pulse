//! Input of the AI agent feature: the JSON Claude Code hands `pulso --ai-hook` and
//! `pulso --statusline`, the state and usage files of the AI folder, a line of a Codex session
//! log, and Claude Code's settings file, which Pulso edits. No input may panic; turning the
//! hook or the status line on is idempotent, turning the hook off removes every Pulso hook, and
//! a status line Pulso cannot read back is never rewritten.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pulso_core::ai::claude::{
    Removed, add_hooks, add_statusline, check_fidelity, has_hooks, has_statusline, remove_hooks,
    remove_statusline, wrap_problem, wrapped_command,
};
use pulso_core::ai::json::{Style, parse_file};
use pulso_core::ai::state::SessionFile;
use pulso_core::ai::usage::{Snapshot, merge};
use pulso_core::ai::{codex, codex_sessions, hook, kiro, statusline};

const COMMAND: &str = "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook";
const PROGRAM: &str = "C:/Pulso/pulso.exe";

fuzz_target!(|data: &[u8]| {
    let _ = kiro::parse_event(data);
    if let Some(event) = hook::parse(data) {
        assert!(pulso_core::ai::is_valid_session(&event.session));
    }
    if let Some(file) = SessionFile::from_json(data) {
        assert!(pulso_core::ai::is_valid_session(&file.session));
    }
    if let Some(snapshot) = statusline::parse(data, 1_765_400_000) {
        let _ = snapshot.at(1_765_400_100);
        let _ = statusline::line(Some(&snapshot));
        let _ = merge(Some(&snapshot), &snapshot, 1_765_400_200);
    }
    if let Some(snapshot) = Snapshot::from_json(data) {
        let _ = snapshot.at(u64::MAX);
        let _ = snapshot.at(0);
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(snapshot) = codex::parse_line(text, 1_765_400_000) {
        assert!(snapshot.has_windows());
    }
    let _ = codex::parse_utc(text);
    let _ = codex_sessions::parse_task(text, 1_765_400_000);
    let _ = wrap_problem(text);
    let _ = wrapped_command(text);
    let Ok(mut doc) = parse_file(text) else {
        return;
    };
    let style = Style::of(text);
    let _ = style.write(&doc);
    let _ = check_fidelity(text, &doc);
    if add_hooks(&mut doc, COMMAND).is_ok() {
        assert!(has_hooks(&doc));
        let once = doc.clone();
        let again = add_hooks(&mut doc, COMMAND).ok().map(|added| added.changed);
        assert_eq!(again, Some(false));
        assert_eq!(doc, once);
        let _ = style.write(&doc);
    }
    remove_hooks(&mut doc, None);
    assert!(!has_hooks(&doc));
    let before = doc.clone();
    match add_statusline(&mut doc, PROGRAM) {
        Ok((_, previous)) => {
            assert!(has_statusline(&doc));
            assert_eq!(add_statusline(&mut doc, PROGRAM).ok(), Some((false, None)));
            let removed = remove_statusline(&mut doc, previous.as_ref());
            assert!(matches!(removed, Ok(outcome) if outcome != Removed::NotPulso));
        }
        Err(_) => assert_eq!(doc, before, "a refused change leaves the document alone"),
    }
    let before = doc.clone();
    if remove_statusline(&mut doc, None).is_err() {
        assert_eq!(doc, before);
    }
});

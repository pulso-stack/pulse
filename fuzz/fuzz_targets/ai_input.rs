//! Input of the AI agent feature: the JSON Claude Code hands `pulso --ai-hook`, the state files
//! of the AI folder, and Claude Code's settings file, which Pulso edits. No input may panic;
//! turning the hook on is idempotent and turning it off removes every Pulso entry.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pulso_core::ai::claude::{add_hooks, check_fidelity, has_hooks, remove_hooks};
use pulso_core::ai::hook;
use pulso_core::ai::json::{Style, parse_file};
use pulso_core::ai::state::SessionFile;

const COMMAND: &str = "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook";

fuzz_target!(|data: &[u8]| {
    if let Some(event) = hook::parse(data) {
        assert!(pulso_core::ai::is_valid_session(&event.session));
    }
    if let Some(file) = SessionFile::from_json(data) {
        assert!(pulso_core::ai::is_valid_session(&file.session));
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(mut doc) = parse_file(text) else {
        return;
    };
    let style = Style::of(text);
    let _ = style.write(&doc);
    let _ = check_fidelity(text, &doc);
    if add_hooks(&mut doc, COMMAND).is_ok() {
        assert!(has_hooks(&doc));
        let once = doc.clone();
        assert_eq!(add_hooks(&mut doc, COMMAND).ok().map(|added| added.changed), Some(false));
        assert_eq!(doc, once);
        let _ = style.write(&doc);
    }
    remove_hooks(&mut doc, None);
    assert!(!has_hooks(&doc));
});

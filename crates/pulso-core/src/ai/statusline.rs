//! `pulso --statusline`: the bridge to Claude Code's plan limits
//! (https://code.claude.com/docs/en/statusline).
//!
//! Claude Code runs its status line command after each answer and hands it a JSON document on
//! standard input. Only that document carries `rate_limits.five_hour` and
//! `rate_limits.seven_day` (`used_percentage`, `resets_at` in Unix seconds), for Pro and Max
//! plans and only after the first answer. The bridge keeps exactly those numbers and the
//! model's display name in `usage-claude.json` ([`super::usage`]); paths, the session, the cost
//! estimate and everything else are dropped.
//!
//! Output: on its own, the bridge prints one short line (model, 5-hour and weekly use). With
//! `--pass-through` it prints its input unchanged instead, so that a status line command the
//! user already had can read it from a pipe: Pulso's entry is then
//! `{ pulso --statusline --pass-through || cat; } | (<the user's command>)` (see
//! `claude::statusline_command`), and the shell Claude Code started runs the user's command
//! exactly as before; if `pulso` is missing, `cat` hands the input on instead. Pulso itself
//! starts no process. The line (or the input) is written and flushed before the numbers are
//! stored, numbers that did not change are not written again, and nothing is stored while
//! the switch in Pulso's settings is off. The bridge always ends with status 0.

use std::io::{self, Read, Write};
use std::path::Path;

use serde_json::Value;

use super::usage::{self, FIVE_HOURS_SECS, Snapshot, StoredWindow, WEEK_SECS, clean_model};
use crate::model::AiTool;

/// Largest input that is parsed; a longer one is still passed through whole.
pub const MAX_INPUT_BYTES: u64 = 1024 * 1024;

/// What the status line input says, reduced to what Pulso keeps.
pub fn parse(input: &[u8], now: u64) -> Option<Snapshot> {
    let value: Value = serde_json::from_slice(input).ok()?;
    let window = |name: &str, length: u64| -> Option<StoredWindow> {
        let limit = value.get("rate_limits")?.get(name)?;
        let used = limit.get("used_percentage")?.as_f64()?;
        let resets_at = limit.get("resets_at").and_then(Value::as_f64);
        let resets_at = resets_at.filter(|at| at.is_finite() && *at > 0.0 && *at < 1e12);
        StoredWindow::new(used, length, resets_at.map(|at| at as u64))
    };
    let model = value
        .get("model")
        .and_then(|model| model.get("display_name"))
        .and_then(Value::as_str)
        .and_then(clean_model);
    Some(Snapshot {
        tool: AiTool::Claude,
        time: now,
        model,
        five_hour: window("five_hour", FIVE_HOURS_SECS),
        week: window("seven_day", WEEK_SECS),
    })
}

/// The line printed when Pulso is the only status line: `Opus · 5h 23% · week 41%`.
pub fn line(snapshot: Option<&Snapshot>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(model) = snapshot.and_then(|s| s.model.clone()) {
        parts.push(model);
    }
    let windows = snapshot.map(|s| [("5h", &s.five_hour), ("week", &s.week)]);
    for (name, window) in windows.into_iter().flatten() {
        if let Some(window) = window {
            parts.push(format!("{name} {}%", window.used.round()));
        }
    }
    if parts.is_empty() {
        return "Claude Code".to_string();
    }
    parts.join(" · ")
}

/// Reads the status line input from `input`, writes the status line (or, with `pass_through`,
/// the unchanged input) to `output` and flushes it, and only then keeps the numbers in `dir`,
/// when `enabled` (the switch in Pulso's settings). Never fails. With `pass_through` the input
/// is handed on before Pulso looks at it, so nothing Pulso does with it can hold back the
/// user's own status line.
pub fn run(
    mut input: impl Read,
    mut output: impl Write,
    dir: &Path,
    now: u64,
    pass_through: bool,
    enabled: bool,
) {
    let mut bytes = Vec::new();
    let read = input.by_ref().take(MAX_INPUT_BYTES).read_to_end(&mut bytes);
    let complete = read.is_ok() && (bytes.len() as u64) < MAX_INPUT_BYTES;
    if pass_through {
        let _ = output.write_all(&bytes);
        let _ = io::copy(&mut input, &mut output);
        let _ = output.flush();
    }
    let snapshot = match complete {
        true => parse(&bytes, now),
        false => None,
    };
    if !pass_through {
        let _ = io::copy(&mut input, &mut io::sink());
        let _ = writeln!(output, "{}", line(snapshot.as_ref()));
        let _ = output.flush();
    }
    drop(output);
    if let Some(snapshot) = snapshot.as_ref().filter(|s| enabled && s.has_windows()) {
        let _ = usage::write_claude(dir, snapshot, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// A status line input as documented, with the fields Pulso must not keep.
    const INPUT: &str = r#"{
  "hook_event_name": "Status",
  "session_id": "2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10",
  "transcript_path": "C:\\Users\\me\\.claude\\projects\\secret\\t.jsonl",
  "cwd": "C:\\work\\secret-project",
  "model": { "id": "claude-opus-4-5", "display_name": "Opus" },
  "workspace": { "current_dir": "C:\\work\\secret-project", "project_dir": "C:\\work\\secret-project" },
  "version": "2.1.0",
  "cost": { "total_cost_usd": 1.23, "total_duration_ms": 45000 },
  "context_window": { "used_percentage": 37 },
  "rate_limits": {
    "five_hour": { "used_percentage": 23.4, "resets_at": 1765404000 },
    "seven_day": { "used_percentage": 41, "resets_at": 1765900000 }
  }
}"#;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-statusline-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn only_the_counters_and_the_model_are_kept() {
        let snapshot = parse(INPUT.as_bytes(), 1_765_400_000).unwrap();
        assert_eq!(snapshot.model.as_deref(), Some("Opus"));
        let five = snapshot.five_hour.clone().unwrap();
        assert_eq!(
            (five.used, five.length, five.resets_at),
            (23.4, FIVE_HOURS_SECS, Some(1_765_404_000))
        );
        let week = snapshot.week.clone().unwrap();
        assert_eq!(
            (week.used, week.length, week.resets_at),
            (41.0, WEEK_SECS, Some(1_765_900_000))
        );
        let dir = scratch_dir("private");
        let mut out = Vec::new();
        run(INPUT.as_bytes(), &mut out, &dir, 1_765_400_000, false, true);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Opus · 5h 23% · week 41%\n"
        );
        let stored = fs::read_to_string(dir.join(usage::CLAUDE_USAGE_FILE)).unwrap();
        for private in ["secret", "2f3c1a9e", "1.23", "cost", "claude-opus", "37"] {
            assert!(!stored.contains(private), "{private} in {stored}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_limits_are_no_data() {
        let free_plan = r#"{"model":{"display_name":"Sonnet"},"cost":{"total_cost_usd":0.5}}"#;
        let snapshot = parse(free_plan.as_bytes(), 5).unwrap();
        assert!(!snapshot.has_windows());
        let dir = scratch_dir("free");
        let mut out = Vec::new();
        run(free_plan.as_bytes(), &mut out, &dir, 5, false, true);
        assert_eq!(String::from_utf8(out).unwrap(), "Sonnet\n");
        assert!(
            !dir.join(usage::CLAUDE_USAGE_FILE).exists(),
            "nothing written, nothing zeroed"
        );
        let only_week = r#"{"rate_limits":{"seven_day":{"used_percentage":12}}}"#;
        let snapshot = parse(only_week.as_bytes(), 5).unwrap();
        assert!(snapshot.five_hour.is_none());
        assert_eq!(snapshot.week.unwrap().resets_at, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn odd_values_are_dropped() {
        let odd = r#"{"model":{"display_name":7},"rate_limits":{"five_hour":{"used_percentage":"23"},"seven_day":{"used_percentage":160,"resets_at":1}}}"#;
        let snapshot = parse(odd.as_bytes(), 5).unwrap();
        assert_eq!(snapshot.model, None);
        assert!(!snapshot.has_windows());
        let overrun = r#"{"rate_limits":{"seven_day":{"used_percentage":104.5}}}"#;
        let snapshot = parse(overrun.as_bytes(), 5).unwrap();
        assert_eq!(
            snapshot.week.unwrap().used,
            100.0,
            "a small overrun shows as 100 %"
        );
        let negative_reset =
            r#"{"rate_limits":{"five_hour":{"used_percentage":3,"resets_at":-5}}}"#;
        let snapshot = parse(negative_reset.as_bytes(), 5).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().resets_at, None);
        assert_eq!(parse(b"not json", 5), None);
        let mut out = Vec::new();
        run(
            &b"not json"[..],
            &mut out,
            &scratch_dir("odd"),
            5,
            false,
            true,
        );
        assert_eq!(String::from_utf8(out).unwrap(), "Claude Code\n");
    }

    #[test]
    fn pass_through_hands_the_input_on_unchanged() {
        let dir = scratch_dir("pass");
        let mut out = Vec::new();
        run(INPUT.as_bytes(), &mut out, &dir, 1_765_400_000, true, true);
        assert_eq!(out, INPUT.as_bytes());
        assert!(dir.join(usage::CLAUDE_USAGE_FILE).is_file());
        // A very large input is still handed on whole, only not parsed.
        let large = format!("{{\"x\":\"{}\"}}", "y".repeat(MAX_INPUT_BYTES as usize));
        let mut out = Vec::new();
        run(large.as_bytes(), &mut out, &dir, 1, true, true);
        assert_eq!(out, large.as_bytes());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_stored_while_turned_off() {
        let dir = scratch_dir("off");
        let mut out = Vec::new();
        run(INPUT.as_bytes(), &mut out, &dir, 1_765_400_000, true, false);
        assert_eq!(out, INPUT.as_bytes(), "the line is still handed on");
        assert!(!dir.join(usage::CLAUDE_USAGE_FILE).exists());
    }
}

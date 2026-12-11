//! Plan usage of the AI coding agents (issue #19): how much of the 5-hour and weekly limits is
//! used and when each window resets, as the agent itself reported it.
//!
//! Claude Code reports it only to its status line command, so `pulso --statusline`
//! ([`super::statusline`]) keeps the numbers in `usage-claude.json` in the AI folder. Codex
//! writes them into its own session logs ([`super::codex`]). Both end up as a [`Snapshot`]:
//! absolute times, so the page gets fresh "resets in" values on every tick.
//!
//! Missing means "no data", never zero: a window the agent did not report, or whose reset time
//! has passed, is left out, and a snapshot older than 24 hours hides the agent's usage.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::atomic;
use crate::model::{AiTool, AiUsage, AiWindow, round1};

/// File of the Claude Code numbers in the AI folder.
pub const CLAUDE_USAGE_FILE: &str = "usage-claude.json";

/// Largest usage file that is read.
pub const MAX_USAGE_BYTES: u64 = 4 * 1024;

/// Length of the short window.
pub const FIVE_HOURS_SECS: u64 = 5 * 3600;

/// Length of the weekly window.
pub const WEEK_SECS: u64 = 7 * 24 * 3600;

/// A snapshot older than this is not shown.
pub const SHOWN_FOR_SECS: u64 = 24 * 3600;

/// Longest model name kept.
pub const MAX_MODEL_CHARS: usize = 40;

/// Highest use accepted from a report (shown as 100 %); anything above is not a percentage.
pub const MAX_REPORTED_USE: f64 = 150.0;

/// Two reset times this close are the same window.
pub const SAME_RESET_SECS: u64 = 60;

/// Stored numbers younger than this are not lowered by a report (see `merge`).
pub const PROTECT_SECS: u64 = 5 * 60;

/// Re-confirmed numbers get a fresh time at most this often.
pub const REFRESH_SECS: u64 = 60;

/// One window as reported, with an absolute reset time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredWindow {
    /// Used share in percent (0..=100).
    pub used: f64,
    /// Length of the window in seconds.
    pub length: u64,
    /// When the window resets, Unix seconds, if known.
    #[serde(rename = "resetsAt")]
    pub resets_at: Option<u64>,
}

impl StoredWindow {
    /// A window from a reported percentage; `None` unless it is a number from 0 to 150. A use
    /// a little above 100 % (an overrun the agent allowed) shows as 100 %.
    pub fn new(used: f64, length: u64, resets_at: Option<u64>) -> Option<Self> {
        let valid = used.is_finite() && (0.0..=MAX_REPORTED_USE).contains(&used) && length > 0;
        valid.then(|| Self {
            used: round1(used.min(100.0)),
            length,
            resets_at,
        })
    }

    /// Two reports of the same window: reset times within a minute of each other, or none.
    fn same_window(&self, other: &Self) -> bool {
        match (self.resets_at, other.resets_at) {
            (Some(a), Some(b)) => a.abs_diff(b) <= SAME_RESET_SECS,
            (None, None) => true,
            _ => false,
        }
    }

    fn is_valid(&self) -> bool {
        Self::new(self.used, self.length, self.resets_at).is_some()
    }

    /// The window for the page at `now`; `None` once its reset time has passed.
    fn at(&self, now: u64) -> Option<AiWindow> {
        let resets_in = match self.resets_at {
            Some(at) if at <= now => return None,
            Some(at) => Some(at - now),
            None => None,
        };
        Some(AiWindow {
            used: round1(self.used.clamp(0.0, 100.0)),
            length: self.length,
            resets_in,
        })
    }
}

/// What one agent last reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// Which agent.
    pub tool: AiTool,
    /// When it was reported, Unix seconds.
    pub time: u64,
    /// The model's display name.
    pub model: Option<String>,
    /// The short window.
    #[serde(rename = "fiveHour")]
    pub five_hour: Option<StoredWindow>,
    /// The weekly window.
    pub week: Option<StoredWindow>,
}

impl Snapshot {
    /// True when at least one window was reported.
    pub fn has_windows(&self) -> bool {
        self.five_hour.is_some() || self.week.is_some()
    }

    /// The usage for the page at `now`; `None` when the snapshot is older than 24 hours or no
    /// window is still current.
    pub fn at(&self, now: u64) -> Option<AiUsage> {
        let age = now.saturating_sub(self.time);
        if age > SHOWN_FOR_SECS {
            return None;
        }
        let five_hour = self.five_hour.as_ref().and_then(|window| window.at(now));
        let week = self.week.as_ref().and_then(|window| window.at(now));
        if five_hour.is_none() && week.is_none() {
            return None;
        }
        Some(AiUsage {
            tool: self.tool,
            model: self.model.clone(),
            five_hour,
            week,
            age,
        })
    }

    /// Parses a usage file; `None` when it is invalid.
    pub fn from_json(bytes: &[u8]) -> Option<Self> {
        let snapshot: Self = serde_json::from_slice(bytes).ok()?;
        let windows = [&snapshot.five_hour, &snapshot.week];
        let windows_ok = windows
            .iter()
            .all(|w| w.as_ref().is_none_or(StoredWindow::is_valid));
        let model_ok = snapshot
            .model
            .as_deref()
            .is_none_or(|m| clean_model(m).is_some());
        (windows_ok && model_ok).then_some(snapshot)
    }
}

/// A model name fit for the page: trimmed, 1 to 40 characters, no control characters.
pub fn clean_model(name: &str) -> Option<String> {
    let name = name.trim();
    let fits = !name.is_empty() && name.chars().count() <= MAX_MODEL_CHARS;
    (fits && !name.chars().any(char::is_control)).then(|| name.to_string())
}

/// Reads a usage file; `None` when it is missing, too large or invalid.
pub fn read(path: &Path) -> Option<Snapshot> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_USAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_USAGE_BYTES {
        return None;
    }
    Snapshot::from_json(&bytes)
}

/// One window of a new report merged with the stored one, `stored_age` seconds old.
///
/// - A window the new report lacks keeps its stored value (missing is no data, not zero).
/// - Without reset times on either side, the new value wins.
/// - Same window (reset times within a minute): a higher use always wins. A lower use wins only
///   once the stored numbers are `PROTECT_SECS` old: just after one session reported, another,
///   idle session may still report the numbers from before that work; a lower use that holds
///   longer is real (a plan upgrade).
/// - A window that resets later is newer and wins. One that resets earlier wins only once the
///   stored numbers are `PROTECT_SECS` old (another account), for the same reason.
fn merge_window(
    stored: Option<&StoredWindow>,
    new: Option<&StoredWindow>,
    stored_age: u64,
) -> Option<StoredWindow> {
    let (stored, new) = match (stored, new) {
        (None, new) => return new.cloned(),
        (Some(stored), None) => return Some(stored.clone()),
        (Some(stored), Some(new)) => (stored, new),
    };
    let protected = stored_age < PROTECT_SECS;
    let take_new = match (stored.resets_at, new.resets_at) {
        (None, None) => true,
        (Some(_), Some(_)) if stored.same_window(new) => {
            if new.used >= stored.used || !protected {
                // Keep the stored reset time: the same window, give or take a few seconds.
                return Some(StoredWindow {
                    resets_at: stored.resets_at,
                    ..new.clone()
                });
            }
            false
        }
        (Some(old), Some(next)) => next > old || !protected,
        // One report knows the reset time and the other does not: treat as another window.
        _ => !protected,
    };
    match take_new {
        true => Some(new.clone()),
        false => Some(stored.clone()),
    }
}

/// True when `new` reports exactly what `stored` holds (or does not report that window).
fn confirms(stored: Option<&StoredWindow>, new: Option<&StoredWindow>) -> bool {
    match (stored, new) {
        (_, None) => true,
        (Some(stored), Some(new)) => stored.used == new.used && stored.same_window(new),
        (None, Some(_)) => false,
    }
}

/// `new` merged with the `stored` snapshot at `now`; `None` when nothing needs to be written.
/// When Claude Code re-confirms the stored numbers, only their time is refreshed, at most once
/// every `REFRESH_SECS`, so steady numbers (a user at 100 %) do not age out of the card.
pub fn merge(stored: Option<&Snapshot>, new: &Snapshot, now: u64) -> Option<Snapshot> {
    let Some(stored) = stored.filter(|stored| stored.tool == new.tool) else {
        return Some(Snapshot {
            time: now,
            ..new.clone()
        });
    };
    let stored_age = now.saturating_sub(stored.time);
    // A stored window whose reset time has passed is over.
    let current = |window: &Option<StoredWindow>| {
        window
            .as_ref()
            .filter(|w| w.resets_at.is_none_or(|at| at > now))
            .cloned()
    };
    let (old_five, old_week) = (current(&stored.five_hour), current(&stored.week));
    let five_hour = merge_window(old_five.as_ref(), new.five_hour.as_ref(), stored_age);
    let week = merge_window(old_week.as_ref(), new.week.as_ref(), stored_age);
    let model = new.model.clone().or_else(|| stored.model.clone());
    let unchanged = five_hour == stored.five_hour && week == stored.week && model == stored.model;
    let merged = Snapshot {
        tool: new.tool,
        time: now,
        model,
        five_hour,
        week,
    };
    if !unchanged {
        return Some(merged);
    }
    let reconfirmed = new.has_windows()
        && confirms(stored.five_hour.as_ref(), new.five_hour.as_ref())
        && confirms(stored.week.as_ref(), new.week.as_ref());
    (reconfirmed && stored_age >= REFRESH_SECS).then_some(merged)
}

/// Stores `snapshot` as the Claude Code numbers in `dir` at `now`, merged with the stored ones
/// ([`merge`]). Nothing is written when nothing changed. The file is replaced atomically but
/// not flushed to disk (it is rewritten after each answer); leftover temporary files of killed
/// writers are swept. True when the file was written.
pub fn write_claude(dir: &Path, snapshot: &Snapshot, now: u64) -> io::Result<bool> {
    let path = dir.join(CLAUDE_USAGE_FILE);
    let Some(merged) = merge(read(&path).as_ref(), snapshot, now) else {
        return Ok(false);
    };
    let text = serde_json::to_vec(&merged).map_err(io::Error::other)?;
    fs::create_dir_all(dir)?;
    super::state::sweep_temporaries(dir);
    atomic::write_atomically_fast(&path, &text)?;
    Ok(true)
}

/// Removes the Claude Code numbers ("Turn off").
pub fn remove_claude(dir: &Path) {
    let _ = fs::remove_file(dir.join(CLAUDE_USAGE_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used: f64, length: u64, resets_at: Option<u64>) -> Option<StoredWindow> {
        StoredWindow::new(used, length, resets_at)
    }

    fn snapshot(time: u64) -> Snapshot {
        Snapshot {
            tool: AiTool::Claude,
            time,
            model: Some("Opus".to_string()),
            five_hour: window(23.46, FIVE_HOURS_SECS, Some(time + 3600)),
            week: window(41.0, WEEK_SECS, Some(time + 86_400)),
        }
    }

    #[test]
    fn windows_must_be_percentages() {
        assert!(window(0.0, 1, None).is_some());
        assert!(window(100.0, 1, None).is_some());
        assert_eq!(window(12.34, 1, None).unwrap().used, 12.3);
        for bad in [-0.1, 150.1, f64::NAN, f64::INFINITY] {
            assert!(window(bad, 1, None).is_none(), "{bad}");
        }
        assert!(window(5.0, 0, None).is_none());
        assert_eq!(
            window(120.0, 1, None).unwrap().used,
            100.0,
            "an overrun shows as 100 %"
        );
    }

    #[test]
    fn resets_are_counted_down_and_passed_windows_dropped() {
        let reported = snapshot(1_000);
        let usage = reported.at(1_100).unwrap();
        assert_eq!(usage.age, 100);
        let five = usage.five_hour.unwrap();
        assert_eq!(
            (five.used, five.length, five.resets_in),
            (23.5, FIVE_HOURS_SECS, Some(3500))
        );
        assert_eq!(usage.week.unwrap().resets_in, Some(86_300));
        // After the 5-hour reset only the week is left: missing, not zero.
        let later = reported.at(1_000 + 3600).unwrap();
        assert!(later.five_hour.is_none());
        assert!(later.week.is_some());
        assert_eq!(reported.at(1_000 + 86_400), None);
    }

    #[test]
    fn old_snapshots_are_hidden() {
        let mut reported = snapshot(0);
        reported.five_hour = window(1.0, FIVE_HOURS_SECS, None);
        reported.week = None;
        assert!(reported.at(SHOWN_FOR_SECS).is_some());
        assert_eq!(reported.at(SHOWN_FOR_SECS + 1), None);
        reported.five_hour = None;
        assert!(!reported.has_windows());
        assert_eq!(reported.at(1), None);
    }

    #[test]
    fn the_file_round_trips_and_bad_files_are_refused() {
        let text = serde_json::to_string(&snapshot(7)).unwrap();
        let expected = r#"{"tool":"claude","time":7,"model":"Opus","fiveHour":{"used":23.5,"length":18000,"resetsAt":3607},"week":{"used":41.0,"length":604800,"resetsAt":86407}}"#;
        assert_eq!(text, expected);
        assert_eq!(Snapshot::from_json(text.as_bytes()), Some(snapshot(7)));
        let refused = [
            text.replace("23.5", "223.5"),
            text.replace("23.5", "-1"),
            text.replace("\"Opus\"", "\"\""),
            text.replace("\"Opus\"", &format!("\"{}\"", "x".repeat(41))),
            text.replace("\"time\":7", "\"time\":7,\"cost\":1.2"),
            text.replace("claude", "cursor"),
            "{}".to_string(),
        ];
        for bad in refused {
            assert_eq!(Snapshot::from_json(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn model_names_are_cleaned() {
        assert_eq!(clean_model("  Opus 4.5 "), Some("Opus 4.5".to_string()));
        assert_eq!(clean_model(""), None);
        assert_eq!(clean_model("a\u{1b}[31m"), None);
        assert_eq!(clean_model(&"m".repeat(40)), Some("m".repeat(40)));
        assert_eq!(clean_model(&"m".repeat(41)), None);
    }

    #[test]
    fn the_claude_file_is_written_and_read() {
        let dir = std::env::temp_dir().join(format!("pulso-core-ai-usage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(write_claude(&dir, &snapshot(9), 9).unwrap());
        assert!(
            !write_claude(&dir, &snapshot(9), 50).unwrap(),
            "re-confirmed within a minute: not written"
        );
        assert_eq!(read(&dir.join(CLAUDE_USAGE_FILE)), Some(snapshot(9)));
        assert_eq!(read(&dir.join("missing.json")), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_idle_session_does_not_lower_fresh_numbers() {
        let stored = snapshot(1_000);
        let soon = 1_000 + PROTECT_SECS - 1;
        // Same windows (reset times within a minute), lower use, shortly after: kept.
        let mut idle = snapshot(soon);
        idle.five_hour = window(5.0, FIVE_HOURS_SECS, Some(1_000 + 3600 + 30));
        idle.week = window(41.0, WEEK_SECS, Some(1_000 + 86_400));
        assert_eq!(merge(Some(&stored), &idle, soon), None);
        // Higher use of the same window wins at once, with the new time.
        let mut busy = idle.clone();
        busy.five_hour = window(30.0, FIVE_HOURS_SECS, Some(1_000 + 3600));
        let merged = merge(Some(&stored), &busy, soon).unwrap();
        assert_eq!(merged.time, soon);
        assert_eq!(merged.five_hour.unwrap().used, 30.0);
        // A newer window (later reset) replaces the stored one even with a lower use.
        let mut next = snapshot(9_000);
        next.five_hour = window(2.0, FIVE_HOURS_SECS, Some(9_000 + 3600));
        next.week = None;
        let merged = merge(Some(&stored), &next, 1_100).unwrap();
        assert_eq!(merged.five_hour.unwrap().used, 2.0);
        assert_eq!(
            merged.week, stored.week,
            "a window the report lacks is kept"
        );
        // An older window from a stale session does not replace a newer one shortly after.
        let mut stale = snapshot(500);
        stale.five_hour = window(90.0, FIVE_HOURS_SECS, Some(100 + 4_000));
        assert_eq!(merge(Some(&stored), &stale, soon), None);
    }

    #[test]
    fn a_plan_upgrade_lowers_the_use_once_it_holds() {
        let stored = snapshot(1_000);
        let mut upgraded = snapshot(0);
        upgraded.five_hour = window(8.0, FIVE_HOURS_SECS, Some(1_000 + 3600));
        upgraded.week = window(12.0, WEEK_SECS, Some(1_000 + 86_400));
        let later = 1_000 + PROTECT_SECS;
        let merged = merge(Some(&stored), &upgraded, later).unwrap();
        assert_eq!(merged.five_hour.unwrap().used, 8.0);
        assert_eq!(merged.week.unwrap().used, 12.0);
    }

    #[test]
    fn another_account_with_an_earlier_reset_is_taken_once_it_holds() {
        let stored = snapshot(1_000);
        let mut other = snapshot(0);
        other.five_hour = window(70.0, FIVE_HOURS_SECS, Some(1_000 + 600));
        other.week = window(5.0, WEEK_SECS, Some(1_000 + 3_600));
        assert_eq!(
            merge(Some(&stored), &other, 1_000 + 60),
            None,
            "fresh: protected"
        );
        let merged = merge(Some(&stored), &other, 1_000 + PROTECT_SECS).unwrap();
        assert_eq!(merged.five_hour.unwrap().resets_at, Some(1_600));
        assert_eq!(merged.week.unwrap().used, 5.0);
    }

    #[test]
    fn without_reset_times_the_new_value_wins() {
        let mut stored = snapshot(1_000);
        stored.five_hour = window(50.0, FIVE_HOURS_SECS, None);
        stored.week = None;
        let mut lower = stored.clone();
        lower.five_hour = window(10.0, FIVE_HOURS_SECS, None);
        let merged = merge(Some(&stored), &lower, 1_010).unwrap();
        assert_eq!(merged.five_hour.unwrap().used, 10.0);
    }

    #[test]
    fn steady_numbers_get_a_fresh_time_once_a_minute() {
        let stored = snapshot(1_000);
        let same = snapshot(1_000);
        assert_eq!(merge(Some(&stored), &same, 1_000 + REFRESH_SECS - 1), None);
        let refreshed = merge(Some(&stored), &same, 1_000 + REFRESH_SECS).unwrap();
        assert_eq!(refreshed.time, 1_000 + REFRESH_SECS);
        assert_eq!(refreshed.five_hour, stored.five_hour);
        // A report that does not confirm the numbers (lower, protected) does not refresh them.
        let mut lower = snapshot(1_000);
        lower.five_hour = window(1.0, FIVE_HOURS_SECS, Some(1_000 + 3600));
        assert_eq!(merge(Some(&stored), &lower, 1_000 + REFRESH_SECS), None);
    }
}

//! Codex CLI plan usage, read from its own session logs: `$CODEX_HOME/sessions/YYYY/MM/DD/
//! rollout-*.jsonl` (`CODEX_HOME` defaults to `.codex` in the user's home folder).
//!
//! Codex writes an `event_msg` line with `payload.type = "token_count"` after each answer; its
//! `rate_limits.primary` (the 300-minute window) and `rate_limits.secondary` (the week) carry
//! `used_percent`, `window_minutes` and the reset either as `resets_in_seconds` (older Codex,
//! counted from the line's `timestamp`) or `resets_at` (newer). This is not an official API, so
//! every field is optional and anything unexpected means "no data", never zero.
//!
//! This module reads usage only while "Show Codex's usage limits" is on in its window (off by
//! default). Only the newest such line of the last 24 hours is used. The logs also hold the
//! conversation: only the end of the newest files is read (at most 4 MB each), only lines that
//! mention `token_count` are parsed, and nothing but the percentages and reset times is kept.
//! Sessions resumed more than 30 days after they started are not found.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::usage::{FIVE_HOURS_SECS, Snapshot, StoredWindow, WEEK_SECS};
use crate::model::AiTool;

/// Only usage reported this recently is shown (as for Claude Code), so only log files changed
/// this recently are read.
pub const LOOK_BACK_SECS: u64 = super::usage::SHOWN_FOR_SECS;

/// Day folders looked at, counting back from today (sessions resumed within this many days).
pub const DAY_FOLDERS: i64 = 30;

/// Bytes read at a time from the end of one log file.
pub const TAIL_BYTES: u64 = 256 * 1024;

/// Most bytes read from the end of one log file.
pub const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;

/// Most bytes read from all log files in one refresh, so a refresh never costs the collector
/// tick more than this.
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

/// Log files looked at, newest first.
pub const MAX_FILES: usize = 4;

/// Codex's folder: `$CODEX_HOME` when set to an absolute path, else `.codex` in the user's home
/// folder.
pub fn home() -> Option<PathBuf> {
    let custom = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    if let Some(dir) = custom.filter(|dir| dir.is_absolute()) {
        return Some(dir);
    }
    let home_variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = PathBuf::from(std::env::var_os(home_variable)?);
    home.is_absolute().then(|| home.join(".codex"))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The civil date of a day number (inverse of `days_from_civil`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Unix seconds of an RFC 3339 UTC time such as `2026-12-10T12:34:56.789Z`.
pub fn parse_utc(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let separators = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if bytes.len() < 20 || separators.iter().any(|(at, byte)| bytes[*at] != *byte) {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let rest = &text[19..];
    let rest = match rest.strip_prefix('.') {
        Some(fraction) => fraction.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => rest,
    };
    let valid = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 61;
    if !valid || !(rest == "Z" || rest == "+00:00") {
        return None;
    }
    let days = days_from_civil(i64::from(year), month, day);
    let seconds = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    u64::try_from(seconds).ok()
}

/// Windows up to this long are the short window; longer ones are the week.
pub const SHORT_WINDOW_MAX_MINUTES: u64 = 24 * 60;

/// A count of seconds as Codex writes it (whole or with a fraction), rounded; `None` unless it
/// is a finite number that is not negative.
fn whole_seconds(value: &Value) -> Option<u64> {
    let seconds = value.as_f64()?;
    (0.0..1e15)
        .contains(&seconds)
        .then(|| seconds.round() as u64)
}

/// One window of a `token_count` line with its length in minutes when Codex gave one, or
/// `None` when it is not usable.
fn window(limits: &Value, name: &str, time: u64) -> Option<(Option<u64>, f64, Option<u64>)> {
    let entry = limits.get(name)?;
    let used = entry.get("used_percent")?.as_f64()?;
    let minutes = entry
        .get("window_minutes")
        .and_then(Value::as_u64)
        .filter(|minutes| *minutes > 0 && *minutes <= 60 * 24 * 31);
    let resets_in = entry.get("resets_in_seconds").and_then(whole_seconds);
    let resets_at = match entry.get("resets_at") {
        Some(number @ Value::Number(_)) => {
            whole_seconds(number).filter(|at| *at < 1_000_000_000_000)
        }
        Some(Value::String(text)) => parse_utc(text),
        _ => None,
    };
    let resets_at = resets_at.or_else(|| resets_in.map(|seconds| time.saturating_add(seconds)));
    Some((minutes, used, resets_at))
}

/// The usage in one log line; `None` unless it is a `token_count` event with rate limits.
/// `fallback_time` is used when the line has no readable `timestamp`. A window is the short
/// one or the week by its `window_minutes` (up to a day is short); only without it does its
/// place decide (`primary` short, `secondary` week).
pub fn parse_line(line: &str, fallback_time: u64) -> Option<Snapshot> {
    if !line.contains("token_count") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("type")?.as_str()? != "event_msg" {
        return None;
    }
    let payload = value.get("payload")?;
    if payload.get("type")?.as_str()? != "token_count" {
        return None;
    }
    let limits = payload
        .get("rate_limits")
        .filter(|limits| limits.is_object())?;
    let time = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_utc)
        .unwrap_or(fallback_time);
    let mut snapshot = Snapshot {
        tool: AiTool::Codex,
        time,
        model: None,
        five_hour: None,
        week: None,
    };
    for (name, short_by_place) in [("primary", true), ("secondary", false)] {
        let Some((minutes, used, resets_at)) = window(limits, name, time) else {
            continue;
        };
        let short = minutes.map_or(short_by_place, |m| m <= SHORT_WINDOW_MAX_MINUTES);
        let default_length = if short { FIVE_HOURS_SECS } else { WEEK_SECS };
        let length = minutes.map_or(default_length, |m| m * 60);
        let slot = match short {
            true => &mut snapshot.five_hour,
            false => &mut snapshot.week,
        };
        if slot.is_none() {
            *slot = StoredWindow::new(used, length, resets_at);
        }
    }
    snapshot.has_windows().then_some(snapshot)
}

fn modified_secs(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
}

/// The newest usage line of one file, read backwards from the end in chunks of `TAIL_BYTES`,
/// at most `MAX_READ_BYTES` in all (a long answer can make the last line very long).
fn newest_in_file(path: &Path, fallback_time: u64, budget: &mut u64) -> Option<Snapshot> {
    let mut file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let mut end = length;
    // Bytes after the last line break seen so far, carried to the next (earlier) chunk.
    let mut carry: Vec<u8> = Vec::new();
    while end > 0 && length - end < MAX_READ_BYTES && *budget > 0 {
        let start = end.saturating_sub(TAIL_BYTES.min(*budget));
        *budget = budget.saturating_sub(end - start);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut chunk = Vec::new();
        (&mut file).take(end - start).read_to_end(&mut chunk).ok()?;
        chunk.extend_from_slice(&carry);
        // Every line but the first is complete; the first may continue in the earlier chunk.
        let first_break = match start {
            0 => None,
            _ => chunk.iter().position(|b| *b == b'\n'),
        };
        let (head, complete) = match first_break {
            Some(at) => chunk.split_at(at + 1),
            None if start == 0 => (&chunk[..0], &chunk[..]),
            None => (&chunk[..], &chunk[..0]),
        };
        let text = String::from_utf8_lossy(complete);
        if let Some(found) = text
            .lines()
            .rev()
            .find_map(|line| parse_line(line, fallback_time))
        {
            return Some(found);
        }
        carry = head.to_vec();
        end = start;
    }
    None
}

/// The day folder `sessions/YYYY/MM/DD` of Unix time `at` (UTC) under `home`.
pub fn day_folder(home: &Path, at: u64) -> PathBuf {
    let (year, month, day) = civil_from_days(i64::try_from(at / 86_400).unwrap_or(0));
    home.join("sessions")
        .join(format!("{year:04}"))
        .join(format!("{month:02}"))
        .join(format!("{day:02}"))
}

/// The `rollout-*.jsonl` files changed within `LOOK_BACK_SECS`, newest first. The day folders
/// are named by the day a session started (local date), so the folders of the last
/// `DAY_FOLDERS` days are looked at: a session resumed later appends to its first folder.
pub fn recent_logs(home: &Path, now: u64) -> Vec<(u64, PathBuf)> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    for back in -1..=DAY_FOLDERS {
        let at = now.saturating_add_signed(-back * 86_400);
        let Ok(entries) = fs::read_dir(day_folder(home, at)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
                continue;
            }
            let path = entry.path();
            let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
            match modified_secs(&path) {
                Some(modified) if is_file && now.saturating_sub(modified) <= LOOK_BACK_SECS => {
                    found.push((modified, path));
                }
                _ => {}
            }
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    found
}

/// The newest Codex usage of the last `LOOK_BACK_SECS` under `home`, if any.
pub fn read(home: &Path, now: u64) -> Option<Snapshot> {
    let logs = recent_logs(home, now);
    let mut newest: Option<Snapshot> = None;
    let mut budget = MAX_TOTAL_BYTES;
    for (modified, path) in logs.into_iter().take(MAX_FILES) {
        if newest
            .as_ref()
            .is_some_and(|snapshot| snapshot.time >= modified)
        {
            break;
        }
        if let Some(snapshot) = newest_in_file(&path, modified, &mut budget) {
            let newer = newest
                .as_ref()
                .is_none_or(|current| snapshot.time > current.time);
            if newer {
                newest = Some(snapshot);
            }
        }
    }
    newest.filter(|snapshot| now.saturating_sub(snapshot.time) <= LOOK_BACK_SECS)
}

/// How often the Codex logs are read again (the collector ticks every second).
pub const READ_EVERY: Duration = Duration::from_secs(15);

/// Seconds since the Unix epoch of a `SystemTime` (0 before it).
pub fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NOW: u64 = 1_765_400_000; // 2025-12-10T20:53:20Z

    fn line(timestamp: &str, limits: &str) -> String {
        format!(
            r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":1200}}}},"rate_limits":{limits}}}}}"#
        )
    }

    #[test]
    fn dates_convert_both_ways() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for days in [0, 11_016, 11_017, 20_432, 20_454, 30_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(parse_utc("2025-12-10T20:53:20Z"), Some(NOW));
        assert_eq!(parse_utc("2025-12-10T20:53:20.123456Z"), Some(NOW));
        assert_eq!(parse_utc("2025-12-10T20:53:20+00:00"), Some(NOW));
        for bad in [
            "",
            "2025-12-10",
            "2025-12-10T20:53:20",
            "2025-12-10T20:53:20+01:00",
            "2025-13-10T20:53:20Z",
            "2025-12-10 20:53:20Z",
            "20x5-12-10T20:53:20Z",
        ] {
            assert_eq!(parse_utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn both_reset_forms_are_read() {
        let older = line(
            "2025-12-10T20:53:20.000Z",
            r#"{"primary":{"used_percent":12.5,"window_minutes":300,"resets_in_seconds":600},"secondary":{"used_percent":40.0,"window_minutes":10080,"resets_in_seconds":86400}}"#,
        );
        let snapshot = parse_line(&older, 0).unwrap();
        assert_eq!(snapshot.tool, AiTool::Codex);
        assert_eq!(snapshot.time, NOW);
        let five = snapshot.five_hour.unwrap();
        assert_eq!(
            (five.used, five.length, five.resets_at),
            (12.5, 18_000, Some(NOW + 600))
        );
        let week = snapshot.week.unwrap();
        assert_eq!((week.length, week.resets_at), (604_800, Some(NOW + 86_400)));

        let newer = line(
            "2025-12-10T20:53:20Z",
            r#"{"primary":{"used_percent":3,"window_minutes":300,"resets_at":1765401000},"secondary":null}"#,
        );
        let snapshot = parse_line(&newer, 0).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().resets_at, Some(1_765_401_000));
        assert!(snapshot.week.is_none());
    }

    #[test]
    fn other_lines_are_no_data() {
        let lines = [
            String::new(),
            "{not json token_count".to_string(),
            r#"{"type":"response_item","payload":{"type":"message","content":"token_count"}}"#
                .to_string(),
            line("2025-12-10T20:53:20Z", "null"),
            line("2025-12-10T20:53:20Z", "{}"),
            line(
                "2025-12-10T20:53:20Z",
                r#"{"primary":{"used_percent":"12"}}"#,
            ),
            line(
                "2025-12-10T20:53:20Z",
                r#"{"primary":{"used_percent":180}}"#,
            ),
        ];
        for text in &lines {
            assert_eq!(parse_line(text, 0), None, "{text}");
        }
        let no_time = line("yesterday", r#"{"primary":{"used_percent":1}}"#);
        assert_eq!(parse_line(&no_time, 77).unwrap().time, 77);
    }

    fn write_log(home: &Path, date: (i64, u32, u32), name: &str, lines: &[String]) -> PathBuf {
        let (year, month, day) = date;
        let folder = home
            .join("sessions")
            .join(format!("{year:04}"))
            .join(format!("{month:02}"))
            .join(format!("{day:02}"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        let mut file = fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        path
    }

    #[test]
    fn the_newest_line_of_the_recent_logs_wins() {
        let home = std::env::temp_dir().join(format!("pulso-core-ai-codex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let now = unix_secs(SystemTime::now());
        let today = civil_from_days(i64::try_from(now / 86_400).unwrap());
        assert_eq!(read(&home, now), None, "no folder, no data");
        let stamp = |secs_ago: u64| {
            let at = now - secs_ago;
            let (y, m, d) = civil_from_days(i64::try_from(at / 86_400).unwrap());
            let rest = at % 86_400;
            format!(
                "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
                rest / 3600,
                rest % 3600 / 60,
                rest % 60
            )
        };
        let usage = |used: u32| {
            format!(r#"{{"primary":{{"used_percent":{used},"resets_in_seconds":3600}}}}"#)
        };
        let chat = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":"my secret plan"}}"#.to_string();
        write_log(
            &home,
            today,
            "rollout-a.jsonl",
            &[
                line(&stamp(600), &usage(10)),
                line(&stamp(300), &usage(20)),
                chat.clone(),
            ],
        );
        write_log(&home, today, "notes.txt", &[line(&stamp(10), &usage(99))]);
        let snapshot = read(&home, now).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().used, 20.0);
        assert_eq!(snapshot.time, now - 300);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn windows_are_sorted_by_their_length() {
        let swapped = line(
            "2025-12-10T20:53:20Z",
            r#"{"primary":{"used_percent":40,"window_minutes":10080},"secondary":{"used_percent":12,"window_minutes":300}}"#,
        );
        let snapshot = parse_line(&swapped, 0).unwrap();
        let five = snapshot.five_hour.unwrap();
        assert_eq!((five.used, five.length), (12.0, 18_000));
        let week = snapshot.week.unwrap();
        assert_eq!((week.used, week.length), (40.0, 604_800));
        let by_place = line(
            "2025-12-10T20:53:20Z",
            r#"{"primary":{"used_percent":1},"secondary":{"used_percent":2}}"#,
        );
        let snapshot = parse_line(&by_place, 0).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().used, 1.0);
        assert_eq!(snapshot.week.unwrap().used, 2.0);
    }

    #[test]
    fn a_long_last_line_is_read_backwards() {
        let home =
            std::env::temp_dir().join(format!("pulso-core-ai-codex-long-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let now = unix_secs(SystemTime::now());
        let folder = day_folder(&home, now);
        fs::create_dir_all(&folder).unwrap();
        let usage = r#"{"primary":{"used_percent":33,"resets_in_seconds":3600}}"#;
        let answer = format!(
            r#"{{"type":"response_item","payload":{{"type":"message","content":"{}"}}}}"#,
            "z".repeat(700 * 1024)
        );
        let at = now - 60;
        let rest = at % 86_400;
        let (y, m, d) = civil_from_days(i64::try_from(at / 86_400).unwrap());
        let stamp = format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            rest / 3600,
            rest % 3600 / 60,
            rest % 60
        );
        let text = format!("{}\n{answer}\n{answer}\n", line(&stamp, usage));
        fs::write(folder.join("rollout-long.jsonl"), text).unwrap();
        let snapshot = read(&home, now).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().used, 33.0);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn fractional_resets_are_rounded() {
        let fractional = line(
            "2025-12-10T20:53:20Z",
            r#"{"primary":{"used_percent":5,"window_minutes":300,"resets_in_seconds":599.6},"secondary":{"used_percent":9,"window_minutes":10080,"resets_at":1765900000.4}}"#,
        );
        let snapshot = parse_line(&fractional, 0).unwrap();
        assert_eq!(snapshot.five_hour.unwrap().resets_at, Some(NOW + 600));
        assert_eq!(snapshot.week.unwrap().resets_at, Some(1_765_900_000));
        let negative = line(
            "2025-12-10T20:53:20Z",
            r#"{"primary":{"used_percent":5,"resets_in_seconds":-3}}"#,
        );
        assert_eq!(
            parse_line(&negative, 0)
                .unwrap()
                .five_hour
                .unwrap()
                .resets_at,
            None
        );
    }
}

//! What Codex's sessions are doing, read from Codex's own session logs (see [`super::codex`] for
//! where they are). Nothing is written anywhere: Codex keeps its settings as they are.
//!
//! Codex adds an `event_msg` line when a task starts (`task_started`), ends (`task_complete`, with
//! the last answer) or is stopped (`turn_aborted`). The last such line of a log is the state of
//! its session: working, done, or waiting when the last paragraph of the answer asks a question
//! (the rule of the Claude Code hook). The answer is looked at while its line is parsed, and only
//! that yes or no is kept. Codex does not write down that it waits for a permission, so such a
//! session shows as working. This is not an official format: what cannot be read is not shown.
//!
//! Each log is read once from near its end, and from then on only what was added. The log of a
//! subagent is left out: its parent session is on the card.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::codex::{parse_utc, recent_logs};
use super::hook::Asks;
use super::is_valid_session;
use super::state::SessionFile;
use crate::model::{AiState, AiTool};

/// How often the logs are looked at.
pub const READ_EVERY: Duration = Duration::from_secs(2);

/// Most logs followed, newest first.
pub const MAX_LOGS: usize = 12;

/// How much of a log is read the first time, from its end. A longer single line is skipped.
pub const FIRST_READ_BYTES: u64 = 4 * 1024 * 1024;

/// Most bytes read from all logs in one go, so it never costs the collector tick more than this.
/// What is left is read the next time.
pub const MAX_STEP_BYTES: u64 = 8 * 1024 * 1024;

/// Most bytes of the first line of a log, which says whether it belongs to a subagent.
const MAX_FIRST_LINE_BYTES: u64 = 1024 * 1024;

/// A working session whose log did not grow for this long is not shown: Codex was closed.
pub const SILENT_AFTER_SECS: u64 = 30 * 60;

const TASK_EVENTS: [&str; 3] = ["task_started", "task_complete", "turn_aborted"];

#[derive(Deserialize)]
struct Line {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    payload: Payload,
}

/// Every other field, the conversation included, is skipped by the parser.
#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<String>,
    last_agent_message: Option<Asks>,
}

/// The state a log line puts its session in and when (Unix seconds); `None` for every line that
/// is no task event. `fallback_time` is used when the line has no readable `timestamp`.
pub fn parse_task(line: &str, fallback_time: u64) -> Option<(AiState, u64)> {
    if !TASK_EVENTS.iter().any(|event| line.contains(event)) {
        return None;
    }
    let parsed: Line = serde_json::from_str(line).ok()?;
    if parsed.kind != "event_msg" {
        return None;
    }
    let state = match parsed.payload.kind.as_deref()? {
        "task_started" => AiState::Working,
        "task_complete" => match parsed.payload.last_agent_message {
            Some(Asks(true)) => AiState::Waiting,
            _ => AiState::Done,
        },
        "turn_aborted" => AiState::Done,
        _ => return None,
    };
    let time = parsed.timestamp.as_deref().and_then(parse_utc);
    Some((state, time.unwrap_or(fallback_time)))
}

/// The end of the session id in a log's name, `rollout-<time>-<id>.jsonl`. The start of the id is
/// a time, the same for sessions started together, so it would not tell them apart.
fn short_id(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let id = stem.rsplit('-').next()?;
    is_valid_session(id).then(|| id.to_string())
}

/// True when the first line of the log says that a subagent wrote it.
fn is_subagent(path: &Path) -> bool {
    let first_line = || -> io::Result<Vec<u8>> {
        let mut start = Vec::new();
        let file = fs::File::open(path)?;
        file.take(MAX_FIRST_LINE_BYTES).read_to_end(&mut start)?;
        let end = start.iter().position(|byte| *byte == b'\n');
        start.truncate(end.unwrap_or(start.len()));
        Ok(start)
    };
    let meta: Option<Value> = first_line()
        .ok()
        .and_then(|line| serde_json::from_slice(&line).ok());
    meta.is_some_and(|meta| !meta["payload"]["source"]["subagent"].is_null())
}

/// One log and how far it was read.
#[derive(Debug)]
struct Log {
    id: String,
    subagent: bool,
    /// Where to go on reading; `None` before the first read.
    offset: Option<u64>,
    /// The start of a line whose end is not there yet.
    carry: Vec<u8>,
    /// True until the next line break: the bytes before it are the rest of a line.
    skipping: bool,
    last: Option<(AiState, u64)>,
}

impl Log {
    fn new(path: &Path) -> Option<Self> {
        Some(Self {
            id: short_id(path)?,
            subagent: is_subagent(path),
            offset: None,
            carry: Vec::new(),
            skipping: false,
            last: None,
        })
    }

    /// Reads what was added since the last time, at most `budget` bytes.
    fn follow(&mut self, path: &Path, modified: u64, budget: &mut u64) -> io::Result<()> {
        let mut file = fs::File::open(path)?;
        let length = file.metadata()?.len();
        if self.offset.is_some_and(|offset| offset > length) {
            // The log was replaced by a shorter one.
            self.offset = None;
            self.carry.clear();
            self.last = None;
        }
        let from = match self.offset {
            Some(offset) => offset,
            None => {
                let start = length.saturating_sub(FIRST_READ_BYTES);
                self.skipping = start > 0;
                start
            }
        };
        let size = (length - from).min(*budget);
        if size == 0 && length > from {
            return Ok(());
        }
        file.seek(SeekFrom::Start(from))?;
        let mut added = Vec::new();
        let read = file.take(size).read_to_end(&mut added)? as u64;
        *budget = budget.saturating_sub(read);
        self.offset = Some(from + read);
        self.take_in(&added, modified);
        Ok(())
    }

    fn take_in(&mut self, added: &[u8], modified: u64) {
        let Some(end) = added.iter().rposition(|byte| *byte == b'\n') else {
            if !self.skipping {
                self.carry.extend_from_slice(added);
            }
            if self.carry.len() as u64 > FIRST_READ_BYTES {
                self.carry.clear();
                self.skipping = true;
            }
            return;
        };
        let (complete, rest) = added.split_at(end + 1);
        let mut text = std::mem::take(&mut self.carry);
        match (
            self.skipping,
            complete.iter().position(|byte| *byte == b'\n'),
        ) {
            (true, Some(first)) => text.extend_from_slice(&complete[first + 1..]),
            _ => text.extend_from_slice(complete),
        }
        self.skipping = false;
        let text = String::from_utf8_lossy(&text);
        let newest = text.lines().rev().find_map(|one| parse_task(one, modified));
        self.last = newest.or(self.last);
        self.carry = rest.to_vec();
    }
}

/// Follows the logs of the recent sessions. Dropping it forgets everything.
#[derive(Debug, Default)]
pub struct CodexSessions {
    logs: HashMap<PathBuf, Option<Log>>,
}

impl CodexSessions {
    /// The sessions under Codex's folder `home` at time `now` (Unix seconds), newest log first.
    pub fn read(&mut self, home: &Path, now: u64) -> Vec<SessionFile> {
        let recent: Vec<(u64, PathBuf)> =
            recent_logs(home, now).into_iter().take(MAX_LOGS).collect();
        self.logs
            .retain(|path, _| recent.iter().any(|(_, one)| one == path));
        let mut budget = MAX_STEP_BYTES;
        let mut sessions = Vec::new();
        for (modified, path) in recent {
            let log = self
                .logs
                .entry(path.clone())
                .or_insert_with(|| Log::new(&path));
            let Some(log) = log.as_mut().filter(|log| !log.subagent) else {
                continue;
            };
            // A log that cannot be read now keeps its last state.
            let _ = log.follow(&path, modified, &mut budget);
            let Some((state, since)) = log.last else {
                continue;
            };
            let silent = now.saturating_sub(modified) > SILENT_AFTER_SECS;
            if state == AiState::Working && silent {
                continue;
            }
            sessions.push(SessionFile {
                tool: AiTool::Codex,
                session: log.id.clone(),
                state,
                since,
            });
        }
        sessions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::codex::day_folder;
    use crate::ai::unix_now;
    use std::io::Write;

    const STARTED: &str = r#"{"timestamp":"2025-12-10T20:53:20Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}"#;

    fn complete(answer: &str) -> String {
        let answer = serde_json::to_string(answer).unwrap();
        format!(
            r#"{{"timestamp":"2025-12-10T20:53:30Z","type":"event_msg","payload":{{"type":"task_complete","turn_id":"t","last_agent_message":{answer}}}}}"#
        )
    }

    fn scratch(name: &str) -> PathBuf {
        let unique = format!("pulso-core-codex-sessions-{}-{name}", std::process::id());
        let home = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(day_folder(&home, unix_now())).unwrap();
        home
    }

    fn log_path(home: &Path, id: &str) -> PathBuf {
        let name = format!("rollout-2025-12-10T20-53-00-019cd000-0000-7000-8000-{id}.jsonl");
        day_folder(home, unix_now()).join(name)
    }

    fn append(path: &Path, text: &str) {
        let mut options = fs::OpenOptions::new();
        let mut file = options.create(true).append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn states(reader: &mut CodexSessions, home: &Path) -> Vec<(String, AiState)> {
        let read = reader.read(home, unix_now());
        assert!(read.iter().all(|one| one.tool == AiTool::Codex));
        let mut seen: Vec<_> = read
            .into_iter()
            .map(|one| (one.session, one.state))
            .collect();
        seen.sort_by(|a, b| a.0.cmp(&b.0));
        seen
    }

    #[test]
    fn task_events_give_the_state_and_the_time() {
        assert_eq!(
            parse_task(STARTED, 7),
            Some((AiState::Working, 1_765_400_000))
        );
        let done = parse_task(&complete("All tests pass."), 7);
        assert_eq!(done, Some((AiState::Done, 1_765_400_010)));
        let asks = parse_task(&complete("It works.\n\nShall I push it? Say yes or no."), 7);
        assert_eq!(asks, Some((AiState::Waiting, 1_765_400_010)));
        let stopped =
            r#"{"type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}}"#;
        assert_eq!(parse_task(stopped, 7), Some((AiState::Done, 7)));
        let no_answer =
            r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":null}}"#;
        assert_eq!(parse_task(no_answer, 7), Some((AiState::Done, 7)));
    }

    #[test]
    fn other_lines_say_nothing() {
        for line in [
            "",
            "task_started",
            r#"{"type":"event_msg","payload":{"type":"token_count"}}"#,
            // The words inside a message are no event.
            r#"{"type":"response_item","payload":{"type":"message","text":"task_complete"}}"#,
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"task_started"}}"#,
            r#"{"type":"event_msg","payload":"task_started"}"#,
            r#"{"type":"event_msg","payload":{"type":7,"x":"task_started"}}"#,
        ] {
            assert_eq!(parse_task(line, 7), None, "{line}");
        }
    }

    #[test]
    fn a_log_is_followed_as_it_grows() {
        let home = scratch("grows");
        let path = log_path(&home, "aaaaaaaaaaaa");
        let mut reader = CodexSessions::default();
        assert!(states(&mut reader, &home).is_empty());
        append(
            &path,
            "{\"type\":\"session_meta\",\"payload\":{\"source\":\"cli\"}}\n",
        );
        assert!(states(&mut reader, &home).is_empty(), "no task yet");
        append(&path, &format!("{STARTED}\n"));
        let id = || "aaaaaaaaaaaa".to_string();
        assert_eq!(states(&mut reader, &home), [(id(), AiState::Working)]);
        // Half a line is not read as a whole one, and is finished later.
        let end = complete("Which one do you want?");
        let (first, second) = end.split_at(60);
        append(&path, first);
        assert_eq!(states(&mut reader, &home), [(id(), AiState::Working)]);
        append(&path, &format!("{second}\n"));
        assert_eq!(states(&mut reader, &home), [(id(), AiState::Waiting)]);
        append(&path, &format!("{STARTED}\n"));
        assert_eq!(states(&mut reader, &home), [(id(), AiState::Working)]);
        // A new reader finds the same state from the end of the log.
        let mut fresh = CodexSessions::default();
        assert_eq!(states(&mut fresh, &home), [(id(), AiState::Working)]);
        // A log that was replaced by a shorter one is read again.
        fs::write(&path, format!("{}\n", complete("Done."))).unwrap();
        assert_eq!(states(&mut reader, &home), [(id(), AiState::Done)]);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_long_log_is_read_from_its_end() {
        let home = scratch("long");
        let path = log_path(&home, "bbbbbbbbbbbb");
        let filler = format!(
            "{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{}\"}}}}\n",
            "x".repeat(FIRST_READ_BYTES as usize + 100)
        );
        append(
            &path,
            &format!("{STARTED}\n{filler}{}\n", complete("Done.")),
        );
        let mut reader = CodexSessions::default();
        let expected = [("bbbbbbbbbbbb".to_string(), AiState::Done)];
        assert_eq!(states(&mut reader, &home), expected);
        // One very long line that is not finished yet does not hide the next event.
        append(&path, &filler[..filler.len() - 1]);
        assert_eq!(states(&mut reader, &home), expected);
        append(&path, &format!("\n{STARTED}\n"));
        let expected = [("bbbbbbbbbbbb".to_string(), AiState::Working)];
        assert_eq!(states(&mut reader, &home), expected);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn subagents_and_closed_sessions_are_left_out() {
        let home = scratch("left-out");
        let subagent = log_path(&home, "cccccccccccc");
        let meta =
            r#"{"type":"session_meta","payload":{"source":{"subagent":{"thread_spawn":{}}}}}"#;
        append(&subagent, &format!("{meta}\n{STARTED}\n"));
        let own = log_path(&home, "dddddddddddd");
        append(&own, &format!("{STARTED}\n"));
        let mut reader = CodexSessions::default();
        let expected = [("dddddddddddd".to_string(), AiState::Working)];
        assert_eq!(states(&mut reader, &home), expected);
        // Codex was closed in the middle of a task: nothing is added to the log any more.
        let later = unix_now() + SILENT_AFTER_SECS + 60;
        assert!(reader.read(&home, later).is_empty());
        let _ = fs::remove_dir_all(&home);
    }
}

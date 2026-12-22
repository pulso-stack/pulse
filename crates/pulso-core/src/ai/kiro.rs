//! Kiro CLI v3 and IDE 1.x use the same local session store. The files do not reliably
//! distinguish the two clients. Read main sessions only, never modify hooks or settings.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Deserialize;

use super::codex::parse_utc;
use super::state::SessionFile;
use crate::model::{AiState, AiTool};

const MAX_SESSIONS: usize = 12;
const MAX_ENTRIES: usize = 4096;
const META_BYTES: u64 = 64 * 1024;
const TAIL_BYTES: u64 = 512 * 1024;
const REFRESH: Duration = Duration::from_secs(5);

/// Native Kiro configuration directory. The caller also supplies running WSL homes.
pub fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let base = PathBuf::from(std::env::var_os(var)?);
    if let Some(dir) = std::env::var_os("KIRO_HOME").map(PathBuf::from)
        && dir.is_absolute()
        && dir.parent().is_some()
        && !base.starts_with(&dir)
    {
        return Some(dir);
    }
    base.is_absolute().then(|| base.join(".kiro"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    id: String,
    parent_session_id: Option<String>,
    parent_execution_id: Option<String>,
    created_reason: Option<String>,
    status: Option<String>,
    last_modified_at: Option<String>,
}

#[derive(Deserialize)]
struct Record {
    timestamp: String,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    status: Option<String>,
    sub_execution_id: Option<String>,
    prompt_turn_summaries: Option<Vec<Charge>>,
}

#[derive(Deserialize)]
struct Charge {
    unit: Option<String>,
    usage: Option<f64>,
}

/// Only these fields survive parsing. Credits are the latest reported turn, never a
/// running account total. Reading the same log again cannot charge a turn twice.
#[derive(Debug, PartialEq)]
pub enum Event {
    State(AiState, u64),
    Credits(Option<f64>),
}

/// Extract one event, skipping conversation, reasoning, tool arguments and paths.
pub fn parse_event(line: &[u8]) -> Option<Event> {
    let record: Record = serde_json::from_slice(line).ok()?;
    let payload = record.payload;
    if payload.sub_execution_id.is_some() {
        return None;
    }
    let time = parse_utc(&record.timestamp)?;
    let state = match payload.kind.as_str() {
        "turn_start" | "interaction_resolved" => AiState::Working,
        "pending_interaction" => AiState::Waiting,
        "tool_call" if payload.status.as_deref() == Some("awaiting_approval") => AiState::Waiting,
        "tool_call" if matches!(payload.status.as_deref(), Some("approved" | "executing")) => {
            AiState::Working
        }
        "turn_end" => AiState::Done,
        "usage_summary" => {
            let charges = payload.prompt_turn_summaries.unwrap_or_default();
            let mut total = 0.0;
            let mut found = false;
            for charge in charges {
                if matches!(charge.unit.as_deref(), Some("credit" | "credits")) {
                    let Some(value) = charge.usage.filter(|x| x.is_finite() && *x >= 0.0) else {
                        return Some(Event::Credits(None));
                    };
                    total += value;
                    found = true;
                }
            }
            return Some(Event::Credits(
                (found && total.is_finite()).then_some(total),
            ));
        }
        _ => return None,
    };
    Some(Event::State(state, time))
}

fn plain(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None; // FILE_ATTRIBUTE_REPARSE_POINT
        }
    }
    (!meta.is_symlink()).then_some(meta)
}

fn modified(path: &Path) -> Option<u64> {
    let file = plain(path).filter(fs::Metadata::is_file)?;
    Some(
        file.modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

fn tail(path: &Path) -> Option<Vec<u8>> {
    plain(path).filter(fs::Metadata::is_file)?;
    let mut file = fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL_BYTES + 1);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if start > 0 {
        let first = bytes.iter().position(|b| *b == b'\n')?;
        bytes.drain(..=first);
    }
    // Kiro appends JSONL. Never treat a partial final write as a state transition.
    bytes.truncate(bytes.iter().rposition(|b| *b == b'\n')?);
    Some(bytes)
}

type Session = (SessionFile, Option<f64>);

fn session(dir: &Path, modified: u64, now: u64) -> Option<Session> {
    let path = dir.join("session.json");
    plain(&path).filter(fs::Metadata::is_file)?;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(META_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > META_BYTES {
        return None;
    }
    let meta: Metadata = serde_json::from_slice(&bytes).ok()?;
    if meta.id != dir.file_name()?.to_str()?
        || meta.parent_session_id.is_some()
        || meta.parent_execution_id.is_some()
        || meta.created_reason.as_deref() == Some("subagent")
    {
        return None;
    }
    let id = meta.id.strip_prefix("sess_")?;
    let mut last = None;
    let mut credits = None;
    if let Some(data) = tail(&dir.join("messages.jsonl")) {
        for line in data.rsplit(|b| *b == b'\n') {
            match parse_event(line) {
                Some(Event::State(state, since)) if last.is_none() => last = Some((state, since)),
                Some(Event::Credits(value)) if credits.is_none() => credits = Some(value),
                _ => {}
            }
            if last.is_some() && credits.is_some() {
                break;
            }
        }
    }
    // Metadata covers quiet sessions and a start event outside the bounded tail.
    let status = match meta.status.as_deref() {
        Some("waiting_on_user") => Some(AiState::Waiting),
        Some("in_progress") => Some(AiState::Working),
        Some("completed" | "failed" | "idle") => Some(AiState::Done),
        _ => None,
    };
    let time = meta
        .last_modified_at
        .as_deref()
        .and_then(parse_utc)
        .unwrap_or(modified);
    let (state, since) = match (last, status) {
        (Some((AiState::Done, end)), Some(AiState::Waiting)) if time >= end => {
            (AiState::Waiting, time)
        }
        (Some(event), _) => event,
        (None, Some(state)) => (state, time),
        _ => return None,
    };
    if since > now.saturating_add(60)
        || (state == AiState::Working && now.saturating_sub(modified) > 1800)
    {
        return None;
    }
    Some((
        SessionFile {
            tool: AiTool::Kiro,
            session: id.chars().take(super::SHORT_ID_LEN).collect(),
            state,
            since,
        },
        credits.flatten(),
    ))
}

fn entries(path: &Path, limit: usize) -> impl Iterator<Item = fs::DirEntry> {
    plain(path)
        .filter(fs::Metadata::is_dir)
        .and_then(|_| fs::read_dir(path).ok())
        .into_iter()
        .flatten()
        .take(limit)
        .flatten()
}

/// Bounded discovery across native and running WSL stores. All names come from the
/// directory listing. A path or id inside JSON is never used to open another file.
pub fn read(homes: &[PathBuf], now: u64) -> Vec<Session> {
    scan(homes, now, || true)
}

fn scan(homes: &[PathBuf], now: u64, enabled: impl Fn() -> bool) -> Vec<Session> {
    let mut candidates = Vec::new();
    let mut remaining = MAX_ENTRIES;
    for home in homes {
        if !enabled() {
            return Vec::new();
        }
        if !plain(home).is_some_and(|m| m.is_dir()) {
            continue;
        }
        for workspace in entries(&home.join("sessions"), 256) {
            if !enabled() {
                return Vec::new();
            }
            let name = workspace.file_name();
            let Some(bucket) = name.to_str() else {
                continue;
            };
            if bucket != "_global"
                && !(bucket.len() == 16 && bucket.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                continue;
            }
            for entry in entries(&workspace.path(), remaining) {
                if !enabled() {
                    return Vec::new();
                }
                remaining -= 1;
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|s| s.strip_prefix("sess_")) else {
                    continue;
                };
                if !super::is_valid_session(id) || !plain(&entry.path()).is_some_and(|m| m.is_dir())
                {
                    continue;
                }
                let dir = entry.path();
                let Some(meta) = modified(&dir.join("session.json")) else {
                    continue;
                };
                let time = modified(&dir.join("messages.jsonl")).unwrap_or(0).max(meta);
                if now.saturating_sub(time) <= 6 * 3600 {
                    candidates.push((time, dir));
                }
            }
            if remaining == 0 {
                break;
            }
        }
        if remaining == 0 {
            break;
        }
    }
    candidates.sort_unstable_by(|a, b| b.cmp(a));
    candidates
        .into_iter()
        .take(MAX_SESSIONS)
        .take_while(|_| enabled())
        .filter_map(|(modified, dir)| session(&dir, modified, now))
        .collect()
}

/// WSL and large stores may take seconds to respond. Keep at most one scan in flight
/// and never wait for it on the metrics sampler.
#[derive(Debug, Default)]
pub(super) struct Monitor {
    task: Option<JoinHandle<Vec<Session>>>,
    started: Option<Instant>,
    sessions: Vec<Session>,
}

impl Monitor {
    pub(super) fn poll(
        &mut self,
        homes: fn() -> Vec<PathBuf>,
        now: u64,
        switches: Arc<super::AiSwitches>,
    ) -> Vec<Session> {
        if self.task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(task) = self.task.take()
        {
            self.sessions = task.join().unwrap_or_default();
        }
        if self.task.is_none() && self.started.is_none_or(|at| at.elapsed() >= REFRESH) {
            self.started = Some(Instant::now());
            self.task = thread::Builder::new()
                .name("pulso-kiro".into())
                .spawn(move || {
                    if !switches.kiro() {
                        return Vec::new();
                    }
                    scan(&homes(), now, || switches.kiro())
                })
                .ok();
        }
        self.sessions.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_765_400_000;

    fn line(payload: &str) -> String {
        format!("{{\"timestamp\":\"2025-12-10T20:53:20.123Z\",\"payload\":{payload}}}\n")
    }

    #[test]
    fn interactions_change_state_without_reading_the_question() {
        for (kind, state) in [
            ("turn_start", AiState::Working),
            ("pending_interaction", AiState::Waiting),
            ("interaction_resolved", AiState::Working),
            ("turn_end", AiState::Done),
        ] {
            let text = line(&format!(r#"{{"type":"{kind}","question":"private"}}"#));
            assert_eq!(parse_event(text.as_bytes()), Some(Event::State(state, NOW)));
        }
        for payload in [
            r#"{"type":"assistant","content":"turn_end"}"#,
            r#"{"type":"tool_call","args":{"type":"pending_interaction"}}"#,
            r#"{"type":"turn_end","subExecutionId":"child"}"#,
            r#"{"type":42}"#,
            "not json",
        ] {
            assert_eq!(parse_event(line(payload).as_bytes()), None);
        }
    }

    #[test]
    fn only_credits_from_one_summary_are_combined() {
        for (items, value) in [
            (
                r#"{"unit":"credit","usage":0.25},{"unit":"credits","usage":0.5},{"unit":"tokens","usage":90}"#,
                Some(0.75),
            ),
            (r#"{"unit":"credit","usage":0}"#, Some(0.0)),
            (r#"{"unit":"credit","usage":-1}"#, None),
            (r#"{"usage":1}"#, None),
            ("", None),
        ] {
            let text = line(&format!(
                r#"{{"type":"usage_summary","promptTurnSummaries":[{items}]}}"#
            ));
            assert_eq!(parse_event(text.as_bytes()), Some(Event::Credits(value)));
        }
    }

    fn fixture(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("pulso-kiro-{}-{name}", std::process::id()));
        let dir = root.join("sessions/_global/sess_01234567-test");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("session.json"), r#"{"id":"sess_01234567-test"}"#).unwrap();
        (root, dir)
    }

    #[test]
    fn a_long_log_uses_the_latest_summary_and_complete_event() {
        let (home, dir) = fixture("long");
        let path = dir.join("messages.jsonl");
        let text = "a".repeat(TAIL_BYTES as usize + 10)
            + "\n"
            + &line(
                r#"{"type":"usage_summary","promptTurnSummaries":[{"unit":"credit","usage":3}]}"#,
            )
            + &line(
                r#"{"type":"usage_summary","promptTurnSummaries":[{"unit":"credit","usage":0.1}]}"#,
            )
            + &line(r#"{"type":"turn_end"}"#)
            + &line(r#"{"type":"turn_start"}"#)
            + r#"{"timestamp":"2025-12-10T20:53:20Z","payload":{"type":"turn_end"}"#;
        fs::write(&path, &text).unwrap();
        for _ in 0..2 {
            let result = read(std::slice::from_ref(&home), NOW);
            assert_eq!(result.len(), 1);
            assert_eq!(result[0].0.state, AiState::Working);
            assert_eq!(result[0].1, Some(0.1));
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert!(session(&dir, NOW, NOW + 1801).is_none());
        fs::write(&path, line(r#"{"type":"turn_end"}"#)).unwrap();
        let result = read(std::slice::from_ref(&home), NOW);
        assert_eq!(result[0].0.state, AiState::Done);
        assert_eq!(result[0].1, None);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn metadata_covers_quiet_sessions_and_excludes_children_and_mismatches() {
        let (home, dir) = fixture("metadata");
        let file = dir.join("session.json");
        fs::write(&file,r#"{"id":"sess_01234567-test","status":"waiting_on_user","lastModifiedAt":"2025-12-10T20:53:20Z"}"#).unwrap();
        let result = read(std::slice::from_ref(&home), NOW);
        assert_eq!(result[0].0.state, AiState::Waiting);
        for text in [
            r#"{"id":"sess_01234567-test","status":"in_progress","parentSessionId":"parent"}"#,
            r#"{"id":"sess_01234567-test","status":"in_progress","createdReason":"subagent"}"#,
            r#"{"id":"sess_other","status":"in_progress"}"#,
        ] {
            fs::write(&file, text).unwrap();
            assert!(session(&dir, NOW, NOW).is_none());
        }
        fs::write(&file, " ".repeat(META_BYTES as usize + 1)).unwrap();
        assert!(session(&dir, NOW, NOW).is_none());
        let _ = fs::remove_dir_all(home);
    }
}

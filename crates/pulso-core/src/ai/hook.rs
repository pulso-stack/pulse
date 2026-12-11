//! `pulso --ai-hook`: the Claude Code command hook (https://code.claude.com/docs/en/hooks).
//!
//! Claude Code starts it once per event with the event's JSON on standard input. The hook
//! reads only `hook_event_name`, `session_id`, `notification_type`, `source` and whether
//! `agent_id` is present; every other field (the prompt, the last message, tool input, the
//! folder) is skipped by the parser without being buffered and is never stored. It then writes
//! the session's state file, or removes it when the session ends:
//!
//! | Event | State |
//! |---|---|
//! | `SessionStart` (not after a compaction) | `idle` |
//! | `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure` | `working` |
//! | `Notification` `permission_prompt`, `idle_prompt`, `elicitation_dialog`, `elicitation_url_dialog`, `agent_needs_input` | `waiting` |
//! | `Notification` `elicitation_complete`, `elicitation_response` | `working` |
//! | `Stop`, `Interrupt` (Esc), `PostToolUseFailure` with `is_interrupt` | `done` |
//! | `SessionEnd` | file removed |
//!
//! `PostToolUse` and `PostToolUseFailure` bring a session back from `waiting` once the tool the
//! user allowed has run, but not when they come from a subagent (`agent_id` present): another
//! agent's tool finishing does not answer the question the user was asked.
//!
//! While "Show when Claude Code is waiting" is off in Pulso's settings, the hook records nothing:
//! Claude Code sessions that were already running may keep calling it after "Turn off". The hook
//! prints nothing (the stdout of some events becomes context for the model) and always ends with
//! status 0, so it can never block or disturb Claude Code.

use std::io::{self, BufReader, Read};
use std::path::Path;

use serde::Deserialize;

use super::is_valid_session;
use super::state::{self, SessionFile};
use crate::model::{AiState, AiTool};

/// Largest hook input that is parsed. Big fields Pulso does not read (the last message of
/// `Stop`, tool output) are skipped while parsing, never held in memory; past this size the
/// input is dropped and nothing is recorded.
pub const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

/// A state file whose state began this long ago is removed at the next `SessionStart`.
pub const PRUNE_AFTER_SECS: u64 = 24 * 3600;

/// Notification types that mean "waiting for the user".
pub const WAITING_NOTIFICATIONS: [&str; 5] = [
    "permission_prompt",
    "idle_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

/// Notification types that mean "the user answered, the agent goes on".
pub const ANSWERED_NOTIFICATIONS: [&str; 2] = ["elicitation_complete", "elicitation_response"];

/// The only fields read from the hook input. Unknown fields are skipped without being kept.
#[derive(Debug, Deserialize)]
struct Input {
    hook_event_name: Option<String>,
    session_id: Option<String>,
    notification_type: Option<String>,
    source: Option<String>,
    agent_id: Option<serde::de::IgnoredAny>,
    is_interrupt: Option<serde_json::Value>,
}

/// What an event does to the session's state file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The session is now in this state.
    Enter(AiState),
    /// A tool finished: `working`, except that a subagent's tool does not end `waiting`.
    ToolDone,
    /// The session ended: its file is removed.
    End,
    /// Nothing to record.
    Nothing,
}

/// One parsed hook event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The session id (valid for a file name).
    pub session: String,
    /// What to record.
    pub effect: Effect,
    /// A `SessionStart`: stale state files are removed.
    pub starts: bool,
    /// The event comes from a subagent (`agent_id` is present).
    pub subagent: bool,
}

/// Maps an event to its effect.
pub fn effect_of(event: &str, notification: Option<&str>, source: Option<&str>) -> Effect {
    match event {
        "SessionStart" if source == Some("compact") => Effect::Nothing,
        "SessionStart" => Effect::Enter(AiState::Idle),
        "UserPromptSubmit" => Effect::Enter(AiState::Working),
        "PostToolUse" | "PostToolUseFailure" => Effect::ToolDone,
        "Notification" => match notification {
            Some(kind) if WAITING_NOTIFICATIONS.contains(&kind) => Effect::Enter(AiState::Waiting),
            Some(kind) if ANSWERED_NOTIFICATIONS.contains(&kind) => Effect::Enter(AiState::Working),
            _ => Effect::Nothing,
        },
        "Stop" | "Interrupt" => Effect::Enter(AiState::Done),
        "SessionEnd" => Effect::End,
        _ => Effect::Nothing,
    }
}

fn event_of(input: Input) -> Option<Event> {
    let session = input.session_id.filter(|id| is_valid_session(id))?;
    let event = input.hook_event_name?;
    let effect = effect_of(
        &event,
        input.notification_type.as_deref(),
        input.source.as_deref(),
    );
    // A tool cut short by Esc: the turn is over, as with `Interrupt`. Treating it as "a tool
    // finished" could leave the session shown as working, whichever hook process writes last.
    let interrupted = input
        .is_interrupt
        .as_ref()
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let effect = match (event.as_str(), interrupted) {
        ("PostToolUseFailure", true) => Effect::Enter(AiState::Done),
        _ => effect,
    };
    Some(Event {
        session,
        effect,
        starts: event == "SessionStart",
        subagent: input.agent_id.is_some(),
    })
}

/// Parses the hook input. `None` when it is not JSON, has no event name or no valid session id.
pub fn parse(input: &[u8]) -> Option<Event> {
    event_of(serde_json::from_slice(input).ok()?)
}

/// Parses the hook input straight from a reader (at most `MAX_INPUT_BYTES`).
pub fn parse_reader(input: impl Read) -> Option<Event> {
    let limited = BufReader::new(input.take(MAX_INPUT_BYTES));
    event_of(serde_json::from_reader(limited).ok()?)
}

/// Records `event` in `dir` at time `now` (Unix seconds). A state that does not change keeps
/// its file and its `since` untouched, so "working for 12 min" counts from the start of the
/// work, not from the last tool call.
pub fn apply(dir: &Path, event: &Event, now: u64) -> io::Result<()> {
    if event.starts {
        state::prune(dir, now, PRUNE_AFTER_SECS);
    }
    let tool = AiTool::Claude;
    let current = || state::path_of(dir, tool, &event.session).and_then(|p| state::read(&p));
    let next = match event.effect {
        Effect::Nothing => return Ok(()),
        Effect::End => return state::remove(dir, tool, &event.session),
        Effect::Enter(next) => next,
        Effect::ToolDone => {
            let waiting = current().is_some_and(|file| file.state == AiState::Waiting);
            if event.subagent && waiting {
                return Ok(());
            }
            AiState::Working
        }
    };
    if current().is_some_and(|file| file.state == next) {
        return Ok(());
    }
    let file = SessionFile {
        tool,
        session: event.session.clone(),
        state: next,
        since: now,
    };
    state::write(dir, &file)
}

/// Reads the hook input, records the event when `enabled`, and drains whatever is left so the
/// writer never sees a broken pipe. Never fails: an unreadable or unknown input records nothing.
pub fn run(mut input: impl Read, dir: &Path, now: u64, enabled: bool) {
    let event = match enabled {
        true => parse_reader(input.by_ref()),
        false => None,
    };
    let _ = io::copy(&mut input, &mut io::sink());
    if let Some(event) = event {
        let _ = apply(dir, &event, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const SESSION: &str = "2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10";

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-hook-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn input(event: &str, extra: &str) -> String {
        format!(
            r#"{{"session_id":"{SESSION}","transcript_path":"C:\\Users\\me\\.claude\\projects\\x.jsonl","cwd":"C:\\work\\secret-project","hook_event_name":"{event}"{extra}}}"#
        )
    }

    fn record(input: &[u8], dir: &Path, now: u64) {
        run(input, dir, now, true);
    }

    fn effect(event: &str, extra: &str) -> Effect {
        parse(input(event, extra).as_bytes()).unwrap().effect
    }

    fn current(dir: &Path) -> Option<SessionFile> {
        state::read(&state::path_of(dir, AiTool::Claude, SESSION).unwrap())
    }

    #[test]
    fn events_map_to_states() {
        assert_eq!(
            effect("SessionStart", r#","source":"startup""#),
            Effect::Enter(AiState::Idle)
        );
        assert_eq!(
            effect("SessionStart", r#","source":"resume""#),
            Effect::Enter(AiState::Idle)
        );
        assert_eq!(
            effect("SessionStart", r#","source":"compact""#),
            Effect::Nothing
        );
        let prompt = r#","prompt":"refactor the billing module""#;
        assert_eq!(
            effect("UserPromptSubmit", prompt),
            Effect::Enter(AiState::Working)
        );
        assert_eq!(
            effect("PostToolUse", r#","tool_name":"Bash""#),
            Effect::ToolDone
        );
        assert_eq!(effect("PostToolUseFailure", ""), Effect::ToolDone);
        let interrupt = r#","source":"user","reason":"stop","via":"terminal""#;
        assert_eq!(effect("Interrupt", interrupt), Effect::Enter(AiState::Done));
        let stop = r#","stop_hook_active":false,"last_assistant_message":"Done.""#;
        assert_eq!(effect("Stop", stop), Effect::Enter(AiState::Done));
        assert_eq!(
            effect("SessionEnd", r#","reason":"prompt_input_exit""#),
            Effect::End
        );
        assert_eq!(effect("PreToolUse", ""), Effect::Nothing);
        assert_eq!(effect("SubagentStop", ""), Effect::Nothing);
    }

    #[test]
    fn only_waiting_notifications_mean_waiting() {
        for kind in WAITING_NOTIFICATIONS {
            let extra = format!(
                r#","message":"Claude needs your permission","notification_type":"{kind}""#
            );
            assert_eq!(
                effect("Notification", &extra),
                Effect::Enter(AiState::Waiting),
                "{kind}"
            );
        }
        for kind in ["auth_success", "agent_completed", "plugin_notification"] {
            let extra = format!(r#","notification_type":"{kind}""#);
            assert_eq!(effect("Notification", &extra), Effect::Nothing, "{kind}");
        }
        assert_eq!(effect("Notification", r#","message":"x""#), Effect::Nothing);
    }

    #[test]
    fn bad_inputs_record_nothing() {
        let refused = [
            String::new(),
            "not json".to_string(),
            "[]".to_string(),
            r#"{"hook_event_name":"Stop"}"#.to_string(),
            r#"{"session_id":"abc"}"#.to_string(),
            r#"{"session_id":"../../evil","hook_event_name":"Stop"}"#.to_string(),
            r#"{"session_id":7,"hook_event_name":"Stop"}"#.to_string(),
            r#"{"session_id":"abc","hook_event_name":["Stop"]}"#.to_string(),
        ];
        for text in &refused {
            assert_eq!(parse(text.as_bytes()), None, "{text}");
        }
    }

    #[test]
    fn nothing_from_the_conversation_reaches_the_file() {
        let dir = scratch_dir("private");
        let extra = r#","prompt":"my password is hunter2","permission_mode":"default""#;
        record(input("UserPromptSubmit", extra).as_bytes(), &dir, 1_000);
        let mut text = String::new();
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            text.push_str(&fs::read_to_string(entry.path()).unwrap());
        }
        assert!(!text.contains("hunter2"));
        assert!(!text.contains("secret-project"));
        assert!(!text.contains("transcript"));
        let expected =
            format!(r#"{{"tool":"claude","session":"{SESSION}","state":"working","since":1000}}"#);
        assert_eq!(text, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_moves_through_its_states() {
        let dir = scratch_dir("states");
        record(
            input("SessionStart", r#","source":"startup""#).as_bytes(),
            &dir,
            100,
        );
        assert_eq!(current(&dir).unwrap().state, AiState::Idle);
        record(
            input("UserPromptSubmit", r#","prompt":"go""#).as_bytes(),
            &dir,
            110,
        );
        let notification = r#","notification_type":"permission_prompt""#;
        record(input("Notification", notification).as_bytes(), &dir, 120);
        let waiting = current(&dir).unwrap();
        assert_eq!((waiting.state, waiting.since), (AiState::Waiting, 120));
        record(input("PostToolUse", "").as_bytes(), &dir, 130);
        record(input("PostToolUse", "").as_bytes(), &dir, 140);
        let working = current(&dir).unwrap();
        assert_eq!((working.state, working.since), (AiState::Working, 130));
        record(input("Stop", "").as_bytes(), &dir, 150);
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        record(
            input("SessionEnd", r#","reason":"other""#).as_bytes(),
            &dir,
            160,
        );
        assert_eq!(current(&dir), None);
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(left.is_empty(), "no file is left behind");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_session_prunes_stale_files() {
        let dir = scratch_dir("prune");
        let stale = SessionFile {
            tool: AiTool::Claude,
            session: "crashed".to_string(),
            state: AiState::Working,
            since: 1_000,
        };
        state::write(&dir, &stale).unwrap();
        let later = 1_000 + PRUNE_AFTER_SECS + 1;
        record(
            input("SessionStart", r#","source":"startup""#).as_bytes(),
            &dir,
            later,
        );
        let sessions: Vec<String> = state::read_all(&dir)
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(sessions, [SESSION]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_large_input_is_parsed_without_keeping_its_big_fields() {
        let dir = scratch_dir("large");
        // Larger than any buffer the hook would keep: skipped while parsing.
        let message = "x".repeat(3 * 1024 * 1024);
        let extra = format!(r#","last_assistant_message":"{message}""#);
        record(input("Stop", &extra).as_bytes(), &dir, 5);
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        // Input that is not one JSON value records nothing and is still drained.
        let mut trailing = input("UserPromptSubmit", "").into_bytes();
        trailing.extend_from_slice(b" garbage");
        let mut reader = &trailing[..];
        run(&mut reader, &dir, 6, true);
        assert!(reader.is_empty(), "everything was read");
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_recorded_while_turned_off() {
        let dir = scratch_dir("off");
        let text = input("UserPromptSubmit", r#","prompt":"go""#);
        let mut reader = text.as_bytes();
        run(&mut reader, &dir, 7, false);
        assert!(reader.is_empty(), "the input is drained anyway");
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_subagent_tool_does_not_answer_the_user() {
        let dir = scratch_dir("subagent");
        let waiting = r#","notification_type":"permission_prompt""#;
        record(input("Notification", waiting).as_bytes(), &dir, 10);
        let subagent = r#","agent_id":"a1b2","agent_type":"Explore","tool_name":"Read""#;
        record(input("PostToolUse", subagent).as_bytes(), &dir, 11);
        record(input("PostToolUseFailure", subagent).as_bytes(), &dir, 12);
        let still = current(&dir).unwrap();
        assert_eq!((still.state, still.since), (AiState::Waiting, 10));
        record(input("PostToolUseFailure", "").as_bytes(), &dir, 13);
        assert_eq!(current(&dir).unwrap().state, AiState::Working);
        record(
            input("Interrupt", r#","reason":"stop""#).as_bytes(),
            &dir,
            14,
        );
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        record(input("PostToolUse", subagent).as_bytes(), &dir, 15);
        assert_eq!(
            current(&dir).unwrap().state,
            AiState::Working,
            "not waiting: any tool counts"
        );
        let answered = r#","notification_type":"elicitation_response""#;
        record(input("Notification", waiting).as_bytes(), &dir, 16);
        record(input("Notification", answered).as_bytes(), &dir, 17);
        assert_eq!(current(&dir).unwrap().state, AiState::Working);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_interrupted_tool_ends_the_turn() {
        let interrupted = r#","tool_name":"Bash","error":"cancelled","is_interrupt":true"#;
        assert_eq!(
            effect("PostToolUseFailure", interrupted),
            Effect::Enter(AiState::Done)
        );
        let failed = r#","tool_name":"Bash","error":"exit 1","is_interrupt":false"#;
        assert_eq!(effect("PostToolUseFailure", failed), Effect::ToolDone);
        let odd = r#","is_interrupt":"yes""#;
        assert_eq!(effect("PostToolUseFailure", odd), Effect::ToolDone);
        let dir = scratch_dir("interrupt");
        record(input("UserPromptSubmit", "").as_bytes(), &dir, 1);
        record(input("PostToolUseFailure", interrupted).as_bytes(), &dir, 2);
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        let _ = fs::remove_dir_all(&dir);
    }
}

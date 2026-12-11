//! `pulso --ai-hook`: the Claude Code command hook (https://code.claude.com/docs/en/hooks).
//!
//! Claude Code starts it once per event with the event's JSON on standard input. The hook
//! reads only `hook_event_name`, `session_id`, `notification_type` and `source`; every other
//! field (the prompt, the last message, tool input, the folder) is skipped by the parser and
//! never stored. It then writes the session's state file, or removes it when the session ends:
//!
//! | Event | State |
//! |---|---|
//! | `SessionStart` (not after a compaction) | `idle` |
//! | `UserPromptSubmit`, `PostToolUse` | `working` |
//! | `Notification` `permission_prompt`, `idle_prompt`, `elicitation_dialog`, `elicitation_url_dialog`, `agent_needs_input` | `waiting` |
//! | `Stop` | `done` |
//! | `SessionEnd` | file removed |
//!
//! `PostToolUse` brings a session back from `waiting` once the tool the user allowed has run.
//! The hook prints nothing (the stdout of some events becomes context for the model) and
//! always ends with status 0, so it can never block or disturb Claude Code.

use std::io::{self, Read};
use std::path::Path;

use serde::Deserialize;

use super::is_valid_session;
use super::state::{self, SessionFile};
use crate::model::{AiState, AiTool};

/// Largest hook input that is parsed; the rest is read and dropped.
pub const MAX_INPUT_BYTES: u64 = 1024 * 1024;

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

/// The only fields read from the hook input. Unknown fields are skipped without being kept.
#[derive(Debug, Deserialize)]
struct Input {
    hook_event_name: Option<String>,
    session_id: Option<String>,
    notification_type: Option<String>,
    source: Option<String>,
}

/// What an event does to the session's state file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The session is now in this state.
    Enter(AiState),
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
}

/// Maps an event to its effect.
pub fn effect_of(event: &str, notification: Option<&str>, source: Option<&str>) -> Effect {
    match event {
        "SessionStart" if source == Some("compact") => Effect::Nothing,
        "SessionStart" => Effect::Enter(AiState::Idle),
        "UserPromptSubmit" | "PostToolUse" => Effect::Enter(AiState::Working),
        "Notification" => match notification {
            Some(kind) if WAITING_NOTIFICATIONS.contains(&kind) => Effect::Enter(AiState::Waiting),
            _ => Effect::Nothing,
        },
        "Stop" => Effect::Enter(AiState::Done),
        "SessionEnd" => Effect::End,
        _ => Effect::Nothing,
    }
}

/// Parses the hook input. `None` when it is not JSON, has no event name or no valid session id.
pub fn parse(input: &[u8]) -> Option<Event> {
    let input: Input = serde_json::from_slice(input).ok()?;
    let session = input.session_id.filter(|id| is_valid_session(id))?;
    let event = input.hook_event_name?;
    let effect = effect_of(
        &event,
        input.notification_type.as_deref(),
        input.source.as_deref(),
    );
    Some(Event {
        session,
        effect,
        starts: event == "SessionStart",
    })
}

/// Records `event` in `dir` at time `now` (Unix seconds). A state that does not change keeps
/// its file and its `since` untouched, so "working for 12 min" counts from the start of the
/// work, not from the last tool call.
pub fn apply(dir: &Path, event: &Event, now: u64) -> io::Result<()> {
    if event.starts {
        state::prune(dir, now, PRUNE_AFTER_SECS);
    }
    let tool = AiTool::Claude;
    match event.effect {
        Effect::Nothing => Ok(()),
        Effect::End => state::remove(dir, tool, &event.session),
        Effect::Enter(next) => {
            let current = state::path_of(dir, tool, &event.session).and_then(|p| state::read(&p));
            if current.is_some_and(|file| file.state == next) {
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
    }
}

/// Reads at most `MAX_INPUT_BYTES` of `input`, drops the rest, and records the event. Never
/// fails: an unreadable or unknown input records nothing.
pub fn run(mut input: impl Read, dir: &Path, now: u64) {
    let mut bytes = Vec::new();
    let read = input.by_ref().take(MAX_INPUT_BYTES).read_to_end(&mut bytes);
    // Claude Code writes the whole input before it reads anything back: drain it so the
    // writer never sees a broken pipe.
    let _ = io::copy(&mut input, &mut io::sink());
    if read.is_err() {
        return;
    }
    if let Some(event) = parse(&bytes) {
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
            Effect::Enter(AiState::Working)
        );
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
        run(input("UserPromptSubmit", extra).as_bytes(), &dir, 1_000);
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
        run(
            input("SessionStart", r#","source":"startup""#).as_bytes(),
            &dir,
            100,
        );
        assert_eq!(current(&dir).unwrap().state, AiState::Idle);
        run(
            input("UserPromptSubmit", r#","prompt":"go""#).as_bytes(),
            &dir,
            110,
        );
        let notification = r#","notification_type":"permission_prompt""#;
        run(input("Notification", notification).as_bytes(), &dir, 120);
        let waiting = current(&dir).unwrap();
        assert_eq!((waiting.state, waiting.since), (AiState::Waiting, 120));
        run(input("PostToolUse", "").as_bytes(), &dir, 130);
        run(input("PostToolUse", "").as_bytes(), &dir, 140);
        let working = current(&dir).unwrap();
        assert_eq!((working.state, working.since), (AiState::Working, 130));
        run(input("Stop", "").as_bytes(), &dir, 150);
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        run(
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
        run(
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
    fn a_large_input_is_drained_and_still_parsed_when_it_fits() {
        let dir = scratch_dir("large");
        let message = "x".repeat(200_000);
        let extra = format!(r#","last_assistant_message":"{message}""#);
        run(input("Stop", &extra).as_bytes(), &dir, 5);
        assert_eq!(current(&dir).unwrap().state, AiState::Done);
        let huge = "y".repeat(MAX_INPUT_BYTES as usize + 10);
        let extra = format!(r#","last_assistant_message":"{huge}""#);
        run(input("UserPromptSubmit", &extra).as_bytes(), &dir, 6);
        assert_eq!(
            current(&dir).unwrap().state,
            AiState::Done,
            "cut input records nothing"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

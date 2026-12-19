//! `pulso --ai-hook`: the Claude Code command hook (https://code.claude.com/docs/en/hooks).
//!
//! Claude Code starts it once per event with the event's JSON on standard input. The hook
//! reads only `hook_event_name`, `session_id`, `notification_type`, `source`, `is_interrupt`,
//! whether `agent_id` is present and whether the last paragraph of `last_assistant_message`
//! asks a question. The parser reads that last message whole into memory, the hook looks at its
//! last paragraph, and the memory is freed when parsing ends: only the yes or no leaves the
//! parser. Every other field (the prompt, tool input, the folder) is skipped by the parser
//! without being buffered. Nothing of any field is stored except the session id. The hook then
//! writes the session's state file, or removes it when the session ends:
//!
//! | Event | State |
//! |---|---|
//! | `SessionStart` (not after a compaction) | `idle` |
//! | `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure` | `working` |
//! | `Notification` `permission_prompt`, `idle_prompt`, `elicitation_dialog`, `elicitation_url_dialog`, `agent_needs_input` | `waiting` |
//! | `Notification` `elicitation_complete`, `elicitation_response` | `working` |
//! | `Stop` when the last paragraph of the last message asks a question | `waiting` |
//! | `Stop` otherwise, `Interrupt` (Esc), `PostToolUseFailure` with `is_interrupt` | `done` |
//! | `SessionEnd` | file removed |
//!
//! `PostToolUse` and `PostToolUseFailure` bring a session back from `waiting` once the tool the
//! user allowed has run, but not when they come from a subagent (`agent_id` present): another
//! agent's tool finishing does not answer the question the user was asked.
//!
//! Claude Code does not say when a turn ends with a question to the user: `Stop` looks the
//! same as for a finished task. Pulso goes by one sign, a question mark at the end of a sentence
//! in the last paragraph of the last message. So a question written without one, or followed by
//! another paragraph, shows as `done`, and a paragraph that asks and answers its own question
//! shows as `waiting`: a needless "waiting" costs a look, a missed one leaves the user waiting
//! for an agent that waits for them. If Claude Code then goes on by itself (a background task
//! finished), the session shows `waiting` until the main agent's next tool finishes.
//!
//! A last message the parser cannot read as text (an unpaired `\ud83d` escape, bytes that are
//! not UTF-8) fails the whole parse: that `Stop` records nothing and the session keeps its
//! earlier state until the next event.
//!
//! While "Show when Claude Code is waiting" is off in Pulso's settings, the hook records nothing:
//! Claude Code sessions that were already running may keep calling it after "Turn off". The hook
//! prints nothing (the stdout of some events becomes context for the model) and always ends with
//! status 0, so it can never block or disturb Claude Code.

use std::fmt;
use std::io::{self, BufReader, Read};
use std::path::Path;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::is_valid_session;
use super::state::{self, SessionFile};
use crate::model::{AiState, AiTool};

/// Largest hook input that is parsed. Big fields Pulso does not read (tool input and output)
/// are skipped while parsing, never held in memory; the last message of `Stop` is read whole
/// into memory, so the hook's memory grows with that message. Past this size the input is
/// dropped and nothing is recorded.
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

/// Marks that may stand between a question mark and the space after it: Markdown emphasis and
/// code, quotes and closing brackets (the last three are the CJK ones).
const AFTER_QUESTION: [char; 13] = [
    '*', '_', '`', '"', '\'', ')', ']', '\u{201d}', '\u{2019}', '\u{bb}', '\u{300d}', '\u{300f}',
    '\u{ff09}',
];

/// The text after the last blank line, not counting blank lines at the end.
fn last_paragraph(text: &str) -> &str {
    let text = text.trim_end();
    let mut start = text.len();
    for line in text.split_inclusive('\n').rev() {
        if line.trim().is_empty() {
            break;
        }
        start -= line.len();
    }
    &text[start..]
}

/// True when a sentence in the last paragraph of `text` ends with a question mark: the usual or
/// the Arabic one before white space or the end (so the `?` of a web address does not count), or
/// the full-width one anywhere, because no space follows it in Chinese and Japanese.
pub fn last_paragraph_asks(text: &str) -> bool {
    let paragraph = last_paragraph(text);
    paragraph.char_indices().any(|(at, mark)| match mark {
        '\u{ff1f}' => true,
        '?' | '\u{61f}' => paragraph[at + mark.len_utf8()..]
            .trim_start_matches(AFTER_QUESTION)
            .chars()
            .next()
            .is_none_or(char::is_whitespace),
        _ => false,
    })
}

/// Whether the last message of a turn asks the user something. The message is looked at while
/// parsing and dropped: only this yes or no leaves the parser. A value that is not a text is
/// no question, and does not fail the parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Asks(pub(super) bool);

impl<'de> Deserialize<'de> for Asks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Look;
        impl<'de> Visitor<'de> for Look {
            type Value = Asks;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_str<E>(self, text: &str) -> Result<Asks, E> {
                Ok(Asks(last_paragraph_asks(text)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Asks, E> {
                Ok(Asks(false))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Asks, E> {
                Ok(Asks(false))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Asks, E> {
                Ok(Asks(false))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Asks, E> {
                Ok(Asks(false))
            }

            fn visit_unit<E>(self) -> Result<Asks, E> {
                Ok(Asks(false))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Asks, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Asks(false))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Asks, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Asks(false))
            }
        }
        deserializer.deserialize_any(Look)
    }
}

/// The only fields read from the hook input. Unknown fields are skipped without being kept.
#[derive(Debug, Deserialize)]
struct Input {
    hook_event_name: Option<String>,
    session_id: Option<String>,
    notification_type: Option<String>,
    source: Option<String>,
    agent_id: Option<IgnoredAny>,
    is_interrupt: Option<serde_json::Value>,
    last_assistant_message: Option<Asks>,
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
    let asks = input.last_assistant_message == Some(Asks(true));
    let effect = match (event.as_str(), interrupted, asks) {
        ("PostToolUseFailure", true, _) => Effect::Enter(AiState::Done),
        // The turn ended with a question: it is the user who goes on, as with a prompt.
        ("Stop", _, true) => Effect::Enter(AiState::Waiting),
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
    fn a_turn_that_ends_with_a_question_waits_for_the_user() {
        let stop = |message: &str| {
            let message = serde_json::to_string(message).unwrap();
            let extra = format!(r#","stop_hook_active":false,"last_assistant_message":{message}"#);
            effect("Stop", &extra)
        };
        let asked = [
            "Should I merge it now?",
            "Which one do you want?\n",
            "**Want me to push the branch?**",
            "Run `cargo test` first?)",
            "Quer que eu continue? \u{201d}",
            "\u{4f60}\u{597d}\u{5417}\u{ff1f}",
            // More text after the question, in the same paragraph.
            "Which map do you like most, and why? Answer in one full sentence.",
            "**Can I merge it?** It is the only open pull request.",
            "All checks pass.\r\n\r\nShall I go on?\r\n1. Merge\r\n2. Build\r\n",
            "\u{4f60}\u{597d}\u{5417}\u{ff1f}\u{8bf7}\u{56de}\u{7b54}\u{3002}",
            "\u{647}\u{644} \u{623}\u{643}\u{645}\u{644}\u{61f} \u{646}\u{639}\u{645}",
            // Asked and answered in one paragraph: a needless "waiting", accepted.
            "Why did it fail? The path was wrong, and it is fixed now.",
        ];
        for message in asked {
            assert_eq!(stop(message), Effect::Enter(AiState::Waiting), "{message}");
        }
        let told = [
            "",
            "Done.",
            "Why did it fail?\n\nThe path was wrong, and it is fixed now.",
            "Why did it fail?\n \t\nThe path was wrong, and it is fixed now.\n\n",
            "Why did it fail?\r\n\r\nThe path was wrong, and it is fixed now.\r\n",
            " \r\n\t\n",
            "See https://example.com/?page=2 for the details.",
            "?!",
        ];
        for message in told {
            assert_eq!(stop(message), Effect::Enter(AiState::Done), "{message}");
        }
        // No message, or a value that is not a text: a finished turn, and the parse holds.
        for extra in [
            "",
            r#","last_assistant_message":null"#,
            r#","last_assistant_message":7"#,
            r#","last_assistant_message":-7.5"#,
            r#","last_assistant_message":true"#,
            r#","last_assistant_message":["Ready?"]"#,
            r#","last_assistant_message":{"text":"Ready?"}"#,
        ] {
            assert_eq!(
                effect("Stop", extra),
                Effect::Enter(AiState::Done),
                "{extra}"
            );
        }
        // Only the end of a turn counts: a question in another event changes nothing.
        let other = r#","last_assistant_message":"Ready?""#;
        assert_eq!(effect("Interrupt", other), Effect::Enter(AiState::Done));
        assert_eq!(effect("SubagentStop", other), Effect::Nothing);
        assert_eq!(effect("PostToolUse", other), Effect::ToolDone);
    }

    #[test]
    fn the_question_itself_is_not_stored() {
        let dir = scratch_dir("question");
        let extra = r#","last_assistant_message":"Is the password hunter2?""#;
        record(input("Stop", extra).as_bytes(), &dir, 2_000);
        let mut text = String::new();
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            text.push_str(&fs::read_to_string(entry.path()).unwrap());
        }
        let expected =
            format!(r#"{{"tool":"claude","session":"{SESSION}","state":"waiting","since":2000}}"#);
        assert_eq!(text, expected);
        // The user's next prompt ends the wait.
        let prompt = input("UserPromptSubmit", r#","prompt":"yes""#);
        record(prompt.as_bytes(), &dir, 2_010);
        assert_eq!(current(&dir).unwrap().state, AiState::Working);
        let _ = fs::remove_dir_all(&dir);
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
            // A last message that is no valid text: the parser cannot read it.
            r#"{"session_id":"abc","hook_event_name":"Stop","last_assistant_message":"cut \ud83d"}"#
                .to_string(),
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
        let output = "x".repeat(3 * 1024 * 1024);
        let extra = format!(r#","tool_response":"{output}""#);
        record(input("PostToolUse", &extra).as_bytes(), &dir, 4);
        assert_eq!(current(&dir).unwrap().state, AiState::Working);
        // The last message is the one big field that is read whole.
        let extra = format!(r#","last_assistant_message":"{output} Go on?""#);
        record(input("Stop", &extra).as_bytes(), &dir, 5);
        assert_eq!(current(&dir).unwrap().state, AiState::Waiting);
        record(input("Stop", "").as_bytes(), &dir, 5);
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

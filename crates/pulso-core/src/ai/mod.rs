//! AI coding agents on this PC: is a session working, waiting for the user, or done (issue
//! #20), and how much of each plan's 5-hour and weekly limits is used (issue #19)?
//!
//! The data path has three parts, each a separate module:
//!
//! - [`hook`]: `pulso --ai-hook`, a Claude Code command hook. It reads the hook's JSON from
//!   standard input, keeps only the event name, the session id and the notification type, and
//!   writes `{tool, session, state, since}` to one small file per session in the AI folder
//!   ([`state`]). Nothing from the conversation (prompt, messages, tool input, folder) is kept.
//! - [`reader`]: the collector reads that folder on every tick and adds the sessions to
//!   `/api/stats` as the optional `ai` section, so a change reaches the phone within about 2 s.
//! - [`claude`]: turning the hook on and off in `~/.claude/settings.json`, only after the user
//!   agrees in the Pulso window. Pulso adds its own entries next to the user's and removes only
//!   its own; the file is written atomically and everything else in it is kept as it was
//!   ([`json`] keeps the key order).
//! - [`statusline`]: `pulso --statusline`, Claude Code's status line command. It keeps only the
//!   plan limits and the model name ([`usage`]); wrapping the user's own status line, it hands
//!   its input on. [`codex`] reads the same numbers from Codex's logs, only while its switch
//!   is on.
//! - [`wsl`]: Claude Code inside a WSL distribution has settings of its own; Pulso writes the
//!   same entries there, naming `pulso.exe` by its Linux path.
//!
//! No network and no new endpoint: the hook is a command, not Claude Code's `http` hook type,
//! because a localhost endpoint that accepts POSTs could be reached by any web page.

pub mod claude;
pub mod codex;
pub mod codex_sessions;
pub mod hook;
pub mod json;
pub mod kiro;
pub mod reader;
pub mod shell;
pub mod state;
pub mod statusline;
pub mod usage;
pub mod wsl;

use std::time::{SystemTime, UNIX_EPOCH};

pub use reader::{AiReader, AiSwitches, with_ai, with_reader};

/// Name of the AI folder inside Pulso's data folder (`%LOCALAPPDATA%\Pulso\ai` on Windows).
pub const AI_FOLDER: &str = "ai";

/// Longest session id accepted.
pub const MAX_SESSION_LEN: usize = 128;

/// Characters of the session id shown on the page.
pub const SHORT_ID_LEN: usize = 8;

/// True for a session id that is safe in a file name: 1 to 128 ASCII letters, digits, `-` and
/// `_` (Claude Code uses UUIDs). Anything else is ignored, so no id can name another path.
pub fn is_valid_session(id: &str) -> bool {
    let length_ok = !id.is_empty() && id.len() <= MAX_SESSION_LEN;
    length_ok
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Seconds since the Unix epoch (0 if the clock is before it).
pub fn unix_now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_follow_the_grammar() {
        assert!(is_valid_session("2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10"));
        assert!(is_valid_session("abc_DEF-123"));
        assert!(!is_valid_session(""));
        assert!(!is_valid_session("../config"));
        assert!(!is_valid_session("a/b"));
        assert!(!is_valid_session("a\\b"));
        assert!(!is_valid_session("a.json"));
        assert!(!is_valid_session("a b"));
        assert!(!is_valid_session("sessão"));
        assert!(is_valid_session(&"a".repeat(MAX_SESSION_LEN)));
        assert!(!is_valid_session(&"a".repeat(MAX_SESSION_LEN + 1)));
    }

    #[test]
    fn the_clock_is_after_the_epoch() {
        assert!(unix_now() > 1_700_000_000);
    }
}

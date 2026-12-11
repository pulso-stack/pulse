//! The window's "AI coding tools" section (issue #20): shows whether Pulso's Claude Code hook
//! is on and turns it on or off through `pulso_core::ai::claude`, which owns the rules for
//! editing `~/.claude/settings.json`. Pressing "Turn on" is the user's agreement; nothing is
//! written before it.

use std::path::PathBuf;

use pulso_core::ai::claude::{self, Status};
use serde::Serialize;

use crate::app::AppCore;

/// What the window shows in the section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiView {
    /// Claude Code's folder exists on this PC.
    pub found: bool,
    /// "Show when Claude Code is waiting for you" is on.
    pub waiting: bool,
    /// Why the settings could not be read or changed, in one sentence.
    pub problem: Option<String>,
}

/// The section's state: the settings file as it is now, and the error of the last action.
pub fn view(core: &AppCore) -> AiView {
    let last_problem = core.ai_problem();
    let Some(dir) = claude::config_dir() else {
        return AiView {
            problem: last_problem,
            ..AiView::default()
        };
    };
    match claude::status(&dir) {
        Ok(Status { found, waiting }) => AiView {
            found,
            waiting,
            problem: last_problem,
        },
        Err(error) => AiView {
            found: dir.is_dir(),
            waiting: false,
            problem: last_problem.or_else(|| Some(error.to_string())),
        },
    }
}

fn this_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("Pulso could not find its own file ({error})"))
}

/// "Turn on": adds Pulso's hook to Claude Code's settings.
pub fn turn_on(core: &AppCore) {
    let result = match (claude::config_dir(), this_exe()) {
        (None, _) => Err("Claude Code's folder was not found".to_string()),
        (_, Err(problem)) => Err(problem),
        (Some(dir), Ok(exe)) => claude::turn_on_waiting(&dir, &exe, &core.paths.data_dir)
            .map_err(|error| error.to_string()),
    };
    finish(core, "on", result);
}

/// "Turn off": removes Pulso's hook entries, and nothing else.
pub fn turn_off(core: &AppCore) {
    let result = match claude::config_dir() {
        None => Ok(false),
        Some(dir) => {
            claude::turn_off_waiting(&dir, &core.paths.data_dir).map_err(|error| error.to_string())
        }
    };
    finish(core, "off", result);
}

fn finish(core: &AppCore, what: &str, result: Result<bool, String>) {
    match result {
        Ok(changed) => {
            log::info!("Claude Code hook turned {what} (settings changed: {changed})");
            core.set_ai_problem(None);
        }
        Err(problem) => {
            log::warn!("Claude Code hook could not be turned {what}: {problem}");
            core.set_ai_problem(Some(problem));
        }
    }
}

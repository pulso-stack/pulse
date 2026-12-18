//! The window's "AI coding tools" section (issues #20 and #19):
//!
//! - "Show when Claude Code is waiting for you": Pulso's Claude Code hook.
//! - "Show Claude Code's usage limits": Pulso's status line bridge.
//! - "Show Codex's usage limits": reading Codex's session logs (nothing to write anywhere).
//!
//! The first two edit `~/.claude/settings.json` through `pulso_core::ai::claude`, which owns
//! the rules for that file; pressing "Allow and turn on" is the user's agreement and nothing is
//! written before it. Each switch itself lives in Pulso's settings (`Config::ai_waiting`,
//! `ai_usage`, `ai_codex`, mirrored in [`AiSwitches`] for the collector): while a switch is off
//! the hook, the bridge and the collector do nothing for it, whatever Claude Code's settings
//! still say, and Codex's folder is not read at all.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use pulso_core::ai::claude::{self, SettingsError, Setup, Status};
use pulso_core::ai::shell::{self, Shell};
use pulso_core::ai::{AiSwitches, state, usage};
use pulso_core::config::Config;
use serde::Serialize;

use crate::app::AppCore;

/// How long the section's state is kept when Claude Code's settings file did not change.
const CACHE_FOR: Duration = Duration::from_secs(10);

/// What the window shows in the section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiView {
    /// Claude Code's folder exists on this PC.
    pub found: bool,
    /// Claude Code would run Pulso's commands with bash (false: Windows without Git Bash).
    pub shell_ok: bool,
    /// Pulso's hook entries in Claude Code's settings: `off` (none), `on` or `outdated`
    /// (older or for another copy of Pulso: update needed).
    pub waiting: Setup,
    /// Pulso's own switch for "Show when Claude Code is waiting for you". It can differ from the
    /// entries: after a failed "Turn off" the switch is off and the entries are still there.
    pub waiting_on: bool,
    /// Pulso's status line entry in Claude Code's settings: `off`, `on` or `outdated`.
    pub usage: Setup,
    /// Pulso's own switch for "Show Claude Code's usage limits".
    pub usage_on: bool,
    /// "Show Codex's usage limits" is on.
    pub codex: bool,
    /// Why the settings could not be read or changed, in one sentence.
    pub problem: Option<String>,
}

/// The section's state kept by the app: the switches, the last problem and a cache of what
/// Claude Code's settings say, so the window's polling does not parse the file twice a second.
#[derive(Debug)]
pub struct AiPanel {
    /// The switches shared with the collector.
    pub switches: Arc<AiSwitches>,
    problem: Mutex<Option<String>>,
    cache: Mutex<Option<Cached>>,
}

#[derive(Debug, Clone)]
struct Cached {
    key: Option<(SystemTime, u64)>,
    at: Instant,
    shell: Shell,
    status: Result<Status, String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AiPanel {
    /// The panel for these settings.
    pub fn new(config: &Config) -> Self {
        Self {
            switches: AiSwitches::new(config.ai_waiting, config.ai_usage, config.ai_codex),
            problem: Mutex::new(None),
            cache: Mutex::new(None),
        }
    }

    fn forget(&self) {
        *lock(&self.cache) = None;
    }
}

fn this_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Said when "Allow and turn on" or "Update" is pressed in a Pulso that is not the installed
/// copy.
const NOT_INSTALLED: &str = match cfg!(windows) {
    true => {
        "This Pulso is not the installed copy, so Claude Code's settings were not changed. Install Pulso and turn this on there."
    }
    false => {
        "This Pulso is not in the Applications folder, so Claude Code's settings were not changed. Move Pulso to the Applications folder and open it from there."
    }
};

/// The program Pulso's entries are compared with ("on" or "outdated"): this file when it is
/// the installed copy. Any other copy (a disk image, a build folder) cannot write entries, so
/// it must not call the installed copy's entries outdated and offer "Update": for it every
/// Pulso entry counts as on.
fn compared_program(exe: Option<PathBuf>, installed: Option<bool>) -> Option<PathBuf> {
    exe.filter(|_| installed == Some(true))
}

/// The program to name in Claude Code's settings: Pulso's own file, and only when it is the
/// installed copy. The entry holds the full path and Claude Code starts it at every event; a
/// copy in Downloads, on a disk image or in a build folder may be gone tomorrow, and another
/// file put at that path would then be started.
fn entry_program(exe: Option<PathBuf>, installed: Result<bool, String>) -> Result<PathBuf, String> {
    match (exe, installed) {
        (None, _) => Err("Pulso could not find its own file".to_string()),
        (Some(exe), Ok(true)) => Ok(exe),
        (Some(_), Ok(false)) => Err(NOT_INSTALLED.to_string()),
        (Some(_), Err(error)) => Err(format!(
            "Pulso could not check that it is the installed copy ({error})"
        )),
    }
}

/// Modification time and size of the settings file, the cache key.
fn file_key(dir: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(dir.join(claude::SETTINGS_FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The section's state: Claude Code's settings as they are now, Pulso's own switches, and the
/// error of the last action.
pub fn view(core: &AppCore) -> AiView {
    let panel = &core.ai;
    let problem = lock(&panel.problem).clone();
    let codex = panel.switches.codex();
    let Some(dir) = claude::config_dir() else {
        return AiView {
            codex,
            problem,
            ..AiView::default()
        };
    };
    let key = file_key(&dir);
    let mut cache = lock(&panel.cache);
    let fresh = cache
        .as_ref()
        .is_some_and(|cached| cached.key == key && cached.at.elapsed() < CACHE_FOR);
    if !fresh {
        let exe = compared_program(this_exe(), pulso_install::runs_installed_copy().ok());
        let status = claude::status(&dir, exe.as_deref()).map_err(|error| error.to_string());
        *cache = Some(Cached {
            key,
            at: Instant::now(),
            shell: shell::detect(),
            status,
        });
    }
    let Some(cached) = cache.as_ref() else {
        return AiView::default();
    };
    match &cached.status {
        Ok(status) => AiView {
            found: status.found,
            shell_ok: cached.shell.is_supported(),
            waiting: status.waiting,
            waiting_on: panel.switches.waiting(),
            usage: status.usage,
            usage_on: panel.switches.usage(),
            codex,
            problem,
        },
        Err(error) => AiView {
            found: dir.is_dir(),
            shell_ok: cached.shell.is_supported(),
            waiting: Setup::Off,
            waiting_on: panel.switches.waiting(),
            usage: Setup::Off,
            usage_on: panel.switches.usage(),
            codex,
            problem: problem.or_else(|| Some(error.clone())),
        },
    }
}

type TurnOn = fn(&Path, &Path, &Path, &Shell) -> Result<bool, SettingsError>;

/// Writes Pulso's entry with `change`; true when it worked.
fn write_entry(core: &AppCore, what: &str, change: TurnOn) -> bool {
    let installed = pulso_install::runs_installed_copy().map_err(|error| error.to_string());
    let result = match (claude::config_dir(), entry_program(this_exe(), installed)) {
        (None, _) => Err("Claude Code's folder was not found".to_string()),
        (_, Err(problem)) => Err(problem),
        (Some(dir), Ok(exe)) => change(&dir, &exe, &core.paths.data_dir, &shell::detect())
            .map_err(|error| error.to_string()),
    };
    let worked = result.is_ok();
    finish(core, what, result);
    worked
}

/// Removes Pulso's entry with `change`.
fn remove_entry(
    core: &AppCore,
    what: &str,
    change: fn(&Path, &Path) -> Result<bool, SettingsError>,
) {
    let result = match claude::config_dir() {
        None => Ok(false),
        Some(dir) => change(&dir, &core.paths.data_dir).map_err(|error| error.to_string()),
    };
    finish(core, what, result);
}

/// "Allow and turn on" (or "Update") the waiting status: writes Pulso's hook, then turns
/// Pulso's own switch on.
pub fn waiting_on(core: &AppCore) {
    if write_entry(core, "the hook on", claude::turn_on_waiting) {
        // A state a running session wrote after the last "Turn off" must not come back. The
        // hook records nothing until the switch below is on.
        state::remove_all(&core.paths.ai_dir());
        core.update_config(|config| config.ai_waiting = true);
        core.ai.switches.set_waiting(true);
    }
}

/// "Turn off" the waiting status: Pulso's switch first (running sessions may keep calling the
/// hook), then the recorded sessions, then Pulso's hook entries, and nothing else.
pub fn waiting_off(core: &AppCore) {
    core.update_config(|config| config.ai_waiting = false);
    core.ai.switches.set_waiting(false);
    let removed = state::remove_all(&core.paths.ai_dir());
    log::info!("AI sessions removed: {removed}");
    remove_entry(core, "the hook off", claude::turn_off_waiting);
}

/// "Allow and turn on" (or "Update") usage limits: Pulso's status line bridge, wrapping the
/// user's own status line, then Pulso's own switch.
pub fn usage_on(core: &AppCore) {
    if write_entry(core, "the status line on", claude::turn_on_usage) {
        core.update_config(|config| config.ai_usage = true);
        core.ai.switches.set_usage(true);
    }
}

/// "Turn off" usage limits: Pulso's switch, the stored numbers, then the user's status line
/// is put back.
pub fn usage_off(core: &AppCore) {
    core.update_config(|config| config.ai_usage = false);
    core.ai.switches.set_usage(false);
    usage::remove_claude(&core.paths.ai_dir());
    remove_entry(core, "the status line off", claude::turn_off_usage);
}

/// "Turn on" Codex usage limits: from now on Pulso reads Codex's session logs.
pub fn codex_on(core: &AppCore) {
    core.update_config(|config| config.ai_codex = true);
    core.ai.switches.set_codex(true);
    log::info!("Codex usage: turned on");
}

/// "Turn off" Codex usage limits: Pulso stops reading Codex's logs and drops what it read.
pub fn codex_off(core: &AppCore) {
    core.update_config(|config| config.ai_codex = false);
    core.ai.switches.set_codex(false);
    log::info!("Codex usage: turned off");
}

fn finish(core: &AppCore, what: &str, result: Result<bool, String>) {
    core.ai.forget();
    match result {
        Ok(changed) => {
            log::info!("Claude Code: turned {what} (settings changed: {changed})");
            *lock(&core.ai.problem) = None;
        }
        Err(problem) => {
            log::warn!("Claude Code: could not turn {what}: {problem}");
            *lock(&core.ai.problem) = Some(problem);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_copy_is_written_into_claude_codes_settings() {
        let exe = PathBuf::from("pulso");
        assert_eq!(entry_program(Some(exe.clone()), Ok(true)), Ok(exe.clone()));
        assert_eq!(
            entry_program(Some(exe.clone()), Ok(false)),
            Err(NOT_INSTALLED.to_string())
        );
        let unknown = entry_program(Some(exe), Err("no folder".to_string())).unwrap_err();
        assert!(unknown.contains("no folder"), "{unknown}");
        assert!(entry_program(None, Ok(true)).is_err());
    }

    #[test]
    fn a_copy_that_is_not_installed_calls_no_entry_outdated() {
        let exe = PathBuf::from("pulso");
        assert_eq!(
            compared_program(Some(exe.clone()), Some(true)),
            Some(exe.clone())
        );
        assert_eq!(compared_program(Some(exe.clone()), Some(false)), None);
        assert_eq!(compared_program(Some(exe), None), None);
        assert_eq!(compared_program(None, Some(true)), None);
    }

    #[test]
    fn a_test_program_would_not_be_written() {
        // The test binary runs from the build folder, like a copy in Downloads would.
        let installed = pulso_install::runs_installed_copy().map_err(|error| error.to_string());
        assert_eq!(
            entry_program(this_exe(), installed),
            Err(NOT_INSTALLED.to_string())
        );
    }
}

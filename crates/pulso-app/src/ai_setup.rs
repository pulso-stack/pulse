//! The window's "AI coding tools" section (issue #20): shows whether Pulso's Claude Code hook
//! is on and turns it on, updates it or turns it off through `pulso_core::ai::claude`, which
//! owns the rules for editing `~/.claude/settings.json`. Pressing "Allow and turn on" is the
//! user's agreement; nothing is written before it.
//!
//! The switch itself lives in Pulso's settings (`Config::ai_waiting`, mirrored in
//! [`AiSwitches`] for the collector): the hook and the collector do nothing while it is off,
//! whatever Claude Code's settings still say.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use pulso_core::ai::claude::{self, SettingsError, Setup, Status};
use pulso_core::ai::shell::{self, Shell};
use pulso_core::ai::{AiSwitches, state};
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
    /// The panel for settings where "Show when Claude Code is waiting" is `waiting`.
    pub fn new(waiting: bool) -> Self {
        Self {
            switches: AiSwitches::new(waiting),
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

/// Modification time and size of the settings file, the cache key.
fn file_key(dir: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(dir.join(claude::SETTINGS_FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The section's state: Claude Code's settings as they are now, Pulso's own switch, and the
/// error of the last action.
pub fn view(core: &AppCore) -> AiView {
    let panel = &core.ai;
    let problem = lock(&panel.problem).clone();
    let Some(dir) = claude::config_dir() else {
        return AiView {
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
        let exe = this_exe();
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
    let switched_on = panel.switches.waiting();
    match &cached.status {
        Ok(Status { found, waiting }) => AiView {
            found: *found,
            shell_ok: cached.shell.is_supported(),
            waiting: *waiting,
            waiting_on: switched_on,
            problem,
        },
        Err(error) => AiView {
            found: dir.is_dir(),
            shell_ok: cached.shell.is_supported(),
            waiting: Setup::Off,
            waiting_on: switched_on,
            problem: problem.or_else(|| Some(error.clone())),
        },
    }
}

/// "Allow and turn on" (or "Update"): writes Pulso's hook to Claude Code's settings, then turns
/// Pulso's own switch on.
pub fn turn_on(core: &AppCore) {
    // A state a running session wrote after the last "Turn off" must not come back.
    state::remove_all(&core.paths.ai_dir());
    let result = match (claude::config_dir(), this_exe()) {
        (None, _) => Err("Claude Code's folder was not found".to_string()),
        (_, None) => Err("Pulso could not find its own file".to_string()),
        (Some(dir), Some(exe)) => {
            let shell = shell::detect();
            claude::turn_on_waiting(&dir, &exe, &core.paths.data_dir, &shell)
                .map_err(|error: SettingsError| error.to_string())
        }
    };
    if result.is_ok() {
        core.update_config(|config| config.ai_waiting = true);
        core.ai.switches.set_waiting(true);
    }
    finish(core, "on", result);
}

/// "Turn off": turns Pulso's switch off first (running sessions may keep calling the hook),
/// removes the sessions already recorded, then removes Pulso's hook entries, and nothing else.
pub fn turn_off(core: &AppCore) {
    core.update_config(|config| config.ai_waiting = false);
    core.ai.switches.set_waiting(false);
    let removed = state::remove_all(&core.paths.ai_dir());
    log::info!("AI sessions removed: {removed}");
    let result = match claude::config_dir() {
        None => Ok(false),
        Some(dir) => {
            claude::turn_off_waiting(&dir, &core.paths.data_dir).map_err(|error| error.to_string())
        }
    };
    finish(core, "off", result);
}

fn finish(core: &AppCore, what: &str, result: Result<bool, String>) {
    core.ai.forget();
    match result {
        Ok(changed) => {
            log::info!("Claude Code hook turned {what} (settings changed: {changed})");
            *lock(&core.ai.problem) = None;
        }
        Err(problem) => {
            log::warn!("Claude Code hook could not be turned {what}: {problem}");
            *lock(&core.ai.problem) = Some(problem);
        }
    }
}

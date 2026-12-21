//! The window's "AI coding tools" section (issues #20 and #19):
//!
//! - "Show when Claude Code is waiting for you": Pulso's Claude Code hook.
//! - "Show Claude Code's usage limits": Pulso's status line bridge.
//! - "Show Codex's usage limits" and "Show what Codex is doing": reading Codex's session logs
//!   (nothing to write anywhere).
//! - Kiro IDE and CLI v3 sessions and turn credits, from read-only local logs.
//!
//! The first two edit `~/.claude/settings.json` through `pulso_core::ai::claude`, which owns
//! the rules for that file, on this PC and in every running WSL distribution where Claude Code
//! has its folder (`pulso_core::ai::wsl`); pressing "Allow and turn on" is the user's agreement and nothing is
//! written before it. Each switch itself lives in Pulso's settings (`Config::ai_waiting`,
//! `ai_usage`, `ai_codex`, `ai_codex_sessions`, `ai_kiro`, mirrored in [`AiSwitches`] for the collector):
//! while a switch is off the hook, the bridge and the collector do nothing for it, whatever
//! Claude Code's settings still say, and Codex's folder is not read at all while both of its
//! switches are off.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use pulso_core::ai::claude::{self, Place, SettingsError, Setup, Status};
use pulso_core::ai::{AiSwitches, state, usage};
use pulso_core::config::Config;
use pulso_install::WslPick;
use serde::Serialize;

use crate::app::AppCore;

/// How long the section's state is kept when Claude Code's settings file did not change.
const CACHE_FOR: Duration = Duration::from_secs(10);

/// What the window shows in the section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiView {
    /// Claude Code's folder exists on this PC or in a running WSL distribution.
    pub found: bool,
    /// Claude Code can run Pulso in at least one place where it was found.
    pub shell_ok: bool,
    /// Where Claude Code was found, with Pulso's entries there.
    pub places: Vec<PlaceView>,
    /// Pulso's hook entries in Claude Code's settings: `off` (none), `on` or `outdated`
    /// (older, for another copy of Pulso, or on in one place and off in another: update
    /// needed).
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
    /// "Show what Codex is doing" is on.
    pub codex_sessions: bool,
    /// Kiro sessions and turn credits are enabled.
    pub kiro: bool,
    /// Why the settings could not be read or changed, in one sentence.
    pub problem: Option<String>,
}

/// One place where Claude Code was found: this PC or a WSL distribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceView {
    /// "Windows", "this Mac" or "<distribution> (WSL)".
    pub name: String,
    /// A WSL distribution.
    pub wsl: bool,
    /// Why this particular installation cannot start Pulso.
    pub unavailable: Option<String>,
    /// Pulso's hook entries there.
    pub waiting: Setup,
    /// Pulso's status line there.
    pub usage: Setup,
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
    places: Vec<(Place, Result<Status, String>)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AiPanel {
    /// The panel for these settings.
    pub fn new(config: &Config) -> Self {
        let switches = AiSwitches::new(config.ai_waiting, config.ai_usage, config.ai_codex);
        switches.set_codex_sessions(config.ai_codex_sessions);
        switches.set_kiro(config.ai_kiro);
        Self {
            switches,
            problem: Mutex::new(None),
            cache: Mutex::new(None),
        }
    }

    fn forget(&self) {
        *lock(&self.cache) = None;
    }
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

/// The installed copy of Pulso when this program is it (`pulso_install::installed_copy`: the
/// fixed install path on Windows, the running program with links resolved on macOS); `None`
/// for any other copy.
fn installed_program() -> Result<Option<PathBuf>, String> {
    pulso_install::installed_copy().map_err(|error| error.to_string())
}

/// The program to name in Claude Code's settings: the installed copy, and only when this
/// program is it. The entry holds the full path and Claude Code starts it at every event; a
/// copy in Downloads, on a disk image or in a build folder may be gone tomorrow, and another
/// file put at that path would then be started.
fn entry_program(installed: Result<Option<PathBuf>, String>) -> Result<PathBuf, String> {
    match installed {
        Ok(Some(exe)) => Ok(exe),
        Ok(None) => Err(NOT_INSTALLED.to_string()),
        Err(error) => Err(format!(
            "Pulso could not check that it is the installed copy ({error})"
        )),
    }
}

/// Modification time and size of the settings file, the cache key.
fn file_key(dir: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(dir.join(claude::SETTINGS_FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The section's state: Claude Code's settings as they are now (on this PC and in the running
/// WSL distributions, looked at again every 10 seconds or when this PC's file changes),
/// Pulso's own switches, and the error of the last action.
pub fn view(core: &AppCore) -> AiView {
    let panel = &core.ai;
    let key = claude::config_dir().and_then(|dir| file_key(&dir));
    let mut cache = lock(&panel.cache);
    let fresh = cache
        .as_ref()
        .is_some_and(|cached| cached.key == key && cached.at.elapsed() < CACHE_FOR);
    if !fresh {
        // A copy that is not the installed one cannot write entries, so it must not call the
        // installed copy's entries outdated and offer "Update": with no program to compare
        // with, every Pulso entry counts as on.
        let exe = installed_program().ok().flatten();
        // A running distribution that cannot be looked at (one without users, such as Docker's)
        // is simply not a place where Claude Code was found.
        let (places, _) = pulso_install::claude_places(&core.paths.data_dir, WslPick::Running);
        let places = places
            .into_iter()
            .map(|place| {
                let status = claude::status_at(&place, exe.as_deref());
                (place, status.map_err(|error| error.to_string()))
            })
            .collect();
        *cache = Some(Cached {
            key,
            at: Instant::now(),
            places,
        });
    }
    let places = cache.as_ref().map(|cached| cached.places.as_slice());
    let mut view = combine(places.unwrap_or_default());
    view.waiting_on = panel.switches.waiting();
    view.usage_on = panel.switches.usage();
    view.codex = panel.switches.codex();
    view.codex_sessions = panel.switches.codex_sessions();
    view.kiro = panel.switches.kiro();
    if let Some(problem) = lock(&panel.problem).clone() {
        view.problem = Some(problem);
    }
    view
}

/// One setup for several places: `off` when no place has Pulso's entries, `on` when every
/// place has this Pulso's, else `outdated` ("Update" writes them everywhere).
fn combined(setups: &[Setup]) -> Setup {
    if setups.iter().all(|setup| *setup == Setup::Off) {
        Setup::Off
    } else if setups.iter().all(|setup| *setup == Setup::On) {
        Setup::On
    } else {
        Setup::Outdated
    }
}

/// The view of Claude Code's places (Pulso's switches are filled in by the caller). A place
/// whose Claude Code cannot run Pulso's commands (Windows without Git Bash) and has none of
/// Pulso's entries does not count: "Turn on" skips it when another place can.
fn combine(places: &[(Place, Result<Status, String>)]) -> AiView {
    let mut view = AiView::default();
    let mut waiting = Vec::new();
    let mut usage = Vec::new();
    let mut problems = Vec::new();
    let many = places.len() > 1;
    for (place, status) in places {
        let status = match status {
            Ok(status) => *status,
            Err(error) => {
                problems.push(labelled(place, error, many));
                Status {
                    found: place.found(),
                    ..Status::default()
                }
            }
        };
        if !status.found {
            continue;
        }
        view.found = true;
        let unavailable = place.runnable().err().map(|error| error.to_string());
        let runnable = unavailable.is_none();
        view.shell_ok |= runnable;
        view.places.push(PlaceView {
            name: place.label(),
            wsl: place.wsl.is_some(),
            unavailable,
            waiting: status.waiting,
            usage: status.usage,
        });
        if runnable || status.waiting != Setup::Off {
            waiting.push(status.waiting);
        }
        if runnable || status.usage != Setup::Off {
            usage.push(status.usage);
        }
    }
    view.waiting = combined(&waiting);
    view.usage = combined(&usage);
    view.problem = (!problems.is_empty()).then(|| problems.join(". "));
    view
}

/// `text` about `place`, with the place's name when there are several.
fn labelled(place: &Place, text: &str, many: bool) -> String {
    match many {
        true => format!("{}: {text}", place.label()),
        false => text.to_string(),
    }
}

type TurnOn = fn(&Place, &Path) -> Result<bool, SettingsError>;

/// What writing Pulso's entry into several places did.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    /// At least one place has the entry now.
    worked: bool,
    /// The settings changed (`Ok`), or why some place could not be written.
    result: Result<bool, String>,
}

/// Writes Pulso's entry for `exe` with `change` at every place where Claude Code was found.
/// A place whose Claude Code cannot run Pulso's commands is skipped when another one can;
/// alone, it says why.
fn write_places(places: &[Place], exe: &Path, change: TurnOn) -> Written {
    let found: Vec<&Place> = places.iter().filter(|place| place.found()).collect();
    if found.is_empty() {
        return Written {
            worked: false,
            result: Err("Claude Code's folder was not found".to_string()),
        };
    }
    let any_runnable = found.iter().any(|place| place.runnable().is_ok());
    let many = found.len() > 1;
    let (mut worked, mut changed, mut problems) = (false, false, Vec::new());
    for place in found {
        if any_runnable && place.runnable().is_err() {
            continue;
        }
        match change(place, exe) {
            Ok(written) => {
                worked = true;
                changed |= written;
            }
            Err(error) => problems.push(labelled(place, &error.to_string(), many)),
        }
    }
    let result = match problems.is_empty() {
        true => Ok(changed),
        false => Err(problems.join(". ")),
    };
    Written { worked, result }
}

/// Writes Pulso's entry with `change` on this PC and in the running WSL distributions; true
/// when at least one place has it now.
fn write_entry(core: &AppCore, what: &str, change: TurnOn) -> bool {
    let written = match entry_program(installed_program()) {
        Err(problem) => Written {
            worked: false,
            result: Err(problem),
        },
        Ok(exe) => {
            let (places, left_out) =
                pulso_install::claude_places(&core.paths.data_dir, WslPick::Running);
            for why in left_out {
                log::info!("{why}");
            }
            write_places(&places, &exe, change)
        }
    };
    finish(core, what, written.result);
    written.worked
}

/// Removes Pulso's entry with `change` wherever Pulso wrote it: this PC, and the WSL
/// distributions Pulso wrote into (one that is not running is started for this).
fn remove_entry(
    core: &AppCore,
    what: &str,
    change: fn(&Path, &Path) -> Result<bool, SettingsError>,
) {
    let (places, mut problems) =
        pulso_install::claude_places(&core.paths.data_dir, WslPick::Written);
    let many = places.len() > 1;
    let mut changed = false;
    for place in &places {
        match change(&place.dir, &place.data) {
            Ok(written) => changed |= written,
            Err(error) => problems.push(labelled(place, &error.to_string(), many)),
        }
    }
    let result = match problems.is_empty() {
        true => Ok(changed),
        false => Err(problems.join(". ")),
    };
    finish(core, what, result);
}

/// "Allow and turn on" (or "Update") the waiting status: writes Pulso's hook, then turns
/// Pulso's own switch on.
pub fn waiting_on(core: &AppCore) {
    if write_entry(core, "the hook on", claude::turn_on_waiting_at) {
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
    if write_entry(core, "the status line on", claude::turn_on_usage_at) {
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

/// "Turn on" Codex's sessions: from now on Pulso reads the task events in Codex's logs.
pub fn codex_sessions_on(core: &AppCore) {
    core.update_config(|config| config.ai_codex_sessions = true);
    core.ai.switches.set_codex_sessions(true);
    log::info!("Codex sessions: turned on");
}

/// "Turn off" Codex's sessions: Pulso stops reading them and drops what it read.
pub fn codex_sessions_off(core: &AppCore) {
    core.update_config(|config| config.ai_codex_sessions = false);
    core.ai.switches.set_codex_sessions(false);
    log::info!("Codex sessions: turned off");
}

/// Only Pulso's own configuration changes.
pub fn set_kiro(core: &AppCore, enabled: bool) {
    core.update_config(|config| config.ai_kiro = enabled);
    core.ai.switches.set_kiro(enabled);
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
        assert_eq!(entry_program(Ok(Some(exe.clone()))), Ok(exe));
        assert_eq!(entry_program(Ok(None)), Err(NOT_INSTALLED.to_string()));
        let unknown = entry_program(Err("no folder".to_string())).unwrap_err();
        assert!(unknown.contains("no folder"), "{unknown}");
    }

    use pulso_core::ai::shell::Shell;
    use pulso_core::ai::wsl;

    fn scratch(name: &str) -> PathBuf {
        let unique = format!("pulso-app-ai-setup-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// This PC (with or without Git Bash) and a WSL distribution, each with a Claude Code
    /// folder under `root`.
    fn two_places(root: &Path, git_bash: bool) -> (Place, Place) {
        let shell = match git_bash {
            true => Shell::GitBash(root.join("bash.exe")),
            false => Shell::NoGitBash,
        };
        let windows = root.join("windows").join(".claude");
        let linux = root.join("Ubuntu").join("home").join("ana").join(".claude");
        std::fs::create_dir_all(&windows).unwrap();
        std::fs::create_dir_all(&linux).unwrap();
        let data = root.join("data");
        let native = Place::native(&windows, &data, shell);
        let ubuntu = Place::wsl("Ubuntu", &linux, &data, wsl::Conf::default());
        (native, ubuntu)
    }

    fn status(waiting: Setup, usage: Setup) -> Result<Status, String> {
        Ok(Status {
            found: true,
            waiting,
            usage,
        })
    }

    #[test]
    fn the_places_combine_into_one_state() {
        let root = scratch("combine");
        let (native, ubuntu) = two_places(&root, true);
        let both_on = combine(&[
            (native.clone(), status(Setup::On, Setup::Off)),
            (ubuntu.clone(), status(Setup::On, Setup::Off)),
        ]);
        assert!(both_on.found && both_on.shell_ok);
        assert_eq!((both_on.waiting, both_on.usage), (Setup::On, Setup::Off));
        let names: Vec<&str> = both_on.places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names[1], "Ubuntu (WSL)");
        assert!(!both_on.places[0].wsl && both_on.places[1].wsl);

        // On in one place and off in another: "Update" writes it everywhere.
        let mixed = combine(&[
            (native.clone(), status(Setup::On, Setup::Off)),
            (ubuntu.clone(), status(Setup::Off, Setup::Off)),
        ]);
        assert_eq!(mixed.waiting, Setup::Outdated);

        // A place that cannot be read says why, with its name.
        let unreadable = combine(&[
            (native, status(Setup::Off, Setup::Off)),
            (ubuntu.clone(), Err("not valid JSON".to_string())),
        ]);
        assert_eq!(
            unreadable.problem.as_deref(),
            Some("Ubuntu (WSL): not valid JSON")
        );
        assert!(unreadable.found);

        // Nothing found.
        let gone = Place::native(&root.join("missing"), &root, Shell::Posix);
        let none = combine(&[(gone, Ok(Status::default()))]);
        assert!(!none.found && none.places.is_empty());
        assert_eq!(none.waiting, Setup::Off);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_without_git_bash_does_not_hold_wsl_back() {
        let root = scratch("no-git-bash");
        let (native, ubuntu) = two_places(&root, false);
        let view = combine(&[
            (native.clone(), status(Setup::Off, Setup::Off)),
            (ubuntu.clone(), status(Setup::On, Setup::On)),
        ]);
        assert!(view.shell_ok);
        assert_eq!((view.waiting, view.usage), (Setup::On, Setup::On));
        assert_eq!(view.places.len(), 2);

        // Pulso's old entries in Windows still count.
        let old = combine(&[
            (native.clone(), status(Setup::Outdated, Setup::Off)),
            (ubuntu.clone(), status(Setup::On, Setup::Off)),
        ]);
        assert_eq!(old.waiting, Setup::Outdated);

        // Only Windows without Git Bash: nothing can run Pulso's commands.
        let alone = combine(&[(native.clone(), status(Setup::Off, Setup::Off))]);
        assert!(alone.found && !alone.shell_ok);

        // "Turn on" writes the distribution and skips Windows.
        fn wsl_only(place: &Place, _exe: &Path) -> Result<bool, SettingsError> {
            assert!(place.wsl.is_some(), "Windows without Git Bash was written");
            Ok(true)
        }
        let places = [native.clone(), ubuntu];
        let exe = Path::new(r"C:\Pulso\pulso.exe");
        let written = write_places(&places, exe, wsl_only);
        assert_eq!(
            written,
            Written {
                worked: true,
                result: Ok(true)
            }
        );

        // Windows alone says why it cannot.
        fn refuse(place: &Place, _exe: &Path) -> Result<bool, SettingsError> {
            place.runnable().map(|()| true)
        }
        let written = write_places(&places[..1], exe, refuse);
        assert!(!written.worked);
        assert!(written.result.unwrap_err().contains("Git Bash"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disabled_interop_is_reported_even_when_windows_can_run_pulso() {
        let root = scratch("interop");
        let (native, ubuntu) = two_places(&root, true);
        let disabled = Place::wsl(
            "Ubuntu",
            &ubuntu.dir,
            &native.data,
            wsl::Conf {
                interop: false,
                ..wsl::Conf::default()
            },
        );
        let view = combine(&[
            (native, status(Setup::On, Setup::On)),
            (disabled.clone(), status(Setup::On, Setup::Off)),
        ]);
        assert!(view.shell_ok);
        assert_eq!(view.usage, Setup::On);
        assert!(view.places[0].unavailable.is_none());
        let reason = view.places[1].unavailable.as_deref().unwrap();
        assert!(reason.contains("interop") && !reason.contains("Git Bash"));
        let alone = combine(&[(disabled, status(Setup::Off, Setup::Off))]);
        assert!(alone.found && !alone.shell_ok);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_place_that_fails_is_named_and_the_others_are_written() {
        let root = scratch("partly");
        let (native, ubuntu) = two_places(&root, true);
        fn busy_in_wsl(place: &Place, _exe: &Path) -> Result<bool, SettingsError> {
            match place.wsl {
                Some(_) => Err(SettingsError::Busy),
                None => Ok(false),
            }
        }
        let places = [native, ubuntu];
        let written = write_places(&places, Path::new("pulso.exe"), busy_in_wsl);
        assert!(written.worked);
        let problem = written.result.unwrap_err();
        assert!(problem.starts_with("Ubuntu (WSL): "), "{problem}");

        let nowhere = [Place::native(&root.join("missing"), &root, Shell::Posix)];
        let written = write_places(&nowhere, Path::new("pulso.exe"), busy_in_wsl);
        assert!(!written.worked);
        assert!(written.result.unwrap_err().contains("not found"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_test_program_would_not_be_written() {
        // The test binary runs from the build folder, like a copy in Downloads would. It has
        // no program to compare entries with either, so it calls none of them outdated.
        assert_eq!(installed_program(), Ok(None));
        assert_eq!(
            entry_program(installed_program()),
            Err(NOT_INSTALLED.to_string())
        );
    }
}

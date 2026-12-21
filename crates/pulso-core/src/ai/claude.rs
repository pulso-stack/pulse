//! Pulso's entries in Claude Code's user settings (`~/.claude/settings.json`, or
//! `$CLAUDE_CONFIG_DIR/settings.json`).
//!
//! Rules, the same for every feature that needs an entry there:
//!
//! - The file is changed only when the user asks for it in the Pulso window ("Turn on"), and
//!   only where Claude Code runs Pulso's commands with bash ([`super::shell`]).
//! - Pulso adds its own matcher groups next to the user's; it never edits, moves or removes an
//!   entry it did not write. An entry is Pulso's when its command runs a program named `pulso`
//!   or `pulso.exe` with Pulso's flag (`--ai-hook`).
//! - The hook command always ends with exit code 0 and prints no error, also when the program is
//!   gone or is an older Pulso that does not know the flag ([`hook_command`]).
//! - "Turn off" (and the uninstaller) removes only those entries, and the lists and the `hooks`
//!   object that Pulso itself created and that become empty because of it. Lists the user had
//!   before, even empty ones, stay.
//! - Nothing else changes: unknown keys, values and key order are kept, and the file keeps its
//!   indentation, line ends and byte order mark ([`super::json`]); only the line layout of
//!   short arrays may change. Pulso first checks that it can write the unchanged file back
//!   exactly (apart from white space); a file with duplicate keys, or numbers and escapes that
//!   JSON allows in several spellings (`1e3`, `\u00e9`, `\/`), is left alone and the window
//!   says why, like a file that is not valid JSON or has an unexpected shape.
//! - The new text is written to a temporary file beside the real one and renamed over it. A
//!   symbolic link is followed, so a settings file kept elsewhere stays where it is; a link to
//!   a missing file is refused. Just before the rename the file is read again; if Claude Code
//!   changed it meanwhile, Pulso starts over from the new content.
//! - Backups in Pulso's data folder: the very first original (`claude-settings.orig.json`,
//!   never overwritten) and the text before Pulso's latest change
//!   (`claude-settings.backup.json`). They are full copies.

use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::json::{self, Json, Style};
use super::shell::Shell;
use super::wsl;
use crate::atomic;

/// Name of the settings file inside Claude Code's folder.
pub const SETTINGS_FILE: &str = "settings.json";

/// The text before Pulso's latest change (in Pulso's data folder).
pub const BACKUP_FILE: &str = "claude-settings.backup.json";

/// The text before Pulso's first change, never overwritten (in Pulso's data folder).
pub const ORIGINAL_FILE: &str = "claude-settings.orig.json";

/// The lists and objects Pulso created in the settings (in Pulso's data folder), so that
/// "Turn off" removes those and keeps the user's own empty ones.
pub const CREATED_FILE: &str = "claude-settings.created.json";

/// Largest settings file Pulso reads or edits.
pub const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

/// The flag of the hook command (`pulso --ai-hook`).
pub const HOOK_FLAG: &str = "--ai-hook";

/// Seconds Claude Code waits for the hook before it gives up (the hook needs milliseconds).
pub const HOOK_TIMEOUT_SECS: u64 = 10;

/// Notification types the hook is started for; the hook checks the type again.
pub const NOTIFICATION_MATCHER: &str = "permission_prompt|idle_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input|elicitation_complete|elicitation_response";

/// The events Pulso's hook listens to, with the matcher of each group. Claude Code versions
/// that do not know an event (`Interrupt` needs 2.1.335) skip that entry and keep the rest.
pub const HOOK_EVENTS: [(&str, Option<&str>); 8] = [
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Notification", Some(NOTIFICATION_MATCHER)),
    ("PostToolUse", None),
    ("PostToolUseFailure", None),
    ("Stop", None),
    ("Interrupt", None),
    ("SessionEnd", None),
];

/// Number of attempts when the file changes under Pulso's feet.
const ATTEMPTS: usize = 3;

/// Why the settings were not read or changed.
#[derive(Debug)]
pub enum SettingsError {
    /// The file could not be read.
    Read(io::Error),
    /// The file is larger than `MAX_SETTINGS_BYTES`.
    TooLarge,
    /// The file is not valid JSON (or not UTF-8).
    Parse(String),
    /// The JSON does not have the expected shape; the text says where.
    Shape(String),
    /// Writing the file back would change more than Pulso's entries; the text says why.
    Fidelity(String),
    /// The settings file is a symbolic link to a file that does not exist.
    DanglingLink,
    /// The new file could not be written.
    Write(io::Error),
    /// The file kept changing while Pulso tried to save it.
    Busy,
    /// Pulso's own path cannot be put into a shell command safely.
    Program(String),
    /// Windows without Git Bash: Claude Code would run Pulso's commands with PowerShell.
    NoGitBash,
    /// A WSL distribution whose `/etc/wsl.conf` turns interop off: Claude Code there could not
    /// start `pulso.exe`.
    NoInterop,
    /// The user's status line command would break inside Pulso's wrapper; the text says why.
    CannotWrap(&'static str),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let left = "so Pulso left it unchanged";
        match self {
            Self::Read(error) => write!(f, "Claude Code's settings could not be read ({error})"),
            Self::TooLarge => write!(f, "Claude Code's settings file is larger than 4 MB, {left}"),
            Self::Parse(error) => write!(
                f,
                "Claude Code's settings file is not valid JSON ({error}), {left}"
            ),
            Self::Shape(what) => write!(
                f,
                "Claude Code's settings file has an unexpected shape ({what}), {left}"
            ),
            Self::Fidelity(what) => write!(
                f,
                "Claude Code's settings file cannot be written back exactly as it is ({what}), {left}"
            ),
            Self::DanglingLink => write!(
                f,
                "Claude Code's settings file is a link to a file that does not exist, {left}"
            ),
            Self::Write(error) => write!(f, "Claude Code's settings could not be saved ({error})"),
            Self::Busy => write!(f, "Claude Code's settings kept changing; try again"),
            Self::Program(what) => write!(
                f,
                "Pulso's location cannot be used in a Claude Code command ({what})"
            ),
            Self::CannotWrap(why) => write!(
                f,
                "{why}, so Pulso cannot run it after its own status line; change it or remove it, then try again"
            ),
            Self::NoGitBash => write!(
                f,
                "Pulso did not find Git Bash, so Claude Code would not run Pulso's commands with Git Bash, the only shell they are written for. Install Git for Windows, then try again. If Git Bash is in an unusual place, set CLAUDE_CODE_GIT_BASH_PATH in your Windows user environment variables and restart Pulso: a value set only in a terminal profile is not visible to Pulso"
            ),
            Self::NoInterop => write!(
                f,
                "this WSL distribution cannot start Windows programs ([interop] enabled=false in /etc/wsl.conf), so Claude Code there could not start Pulso. Turn interop on, then try again"
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

/// Claude Code's folder: `$CLAUDE_CONFIG_DIR` when set to an absolute path, else `.claude` in
/// the user's home folder. `None` when neither is known.
pub fn config_dir() -> Option<PathBuf> {
    let custom = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    if let Some(dir) = custom.filter(|dir| dir.is_absolute()) {
        return Some(dir);
    }
    let home_variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = PathBuf::from(std::env::var_os(home_variable)?);
    home.is_absolute().then(|| home.join(".claude"))
}

/// The program part of a command that runs `exe`, for bash (Git Bash on Windows): double
/// quotes when the path has a space or any other character outside `A-Z a-z 0-9 _ . / : -`.
/// A path with a character that double quotes do not neutralize (`"`, `$`, a backquote, `!`,
/// a backslash, a control character) is refused.
///
/// On Windows a backslash separates folders and is written as `/`, which Git Bash accepts.
/// Elsewhere a backslash is an ordinary character of a file name: turning it into `/` would
/// name another file, so such a path is refused.
pub fn program_text(exe: &Path) -> Result<String, SettingsError> {
    program_text_for(exe, cfg!(windows))
}

/// [`program_text`] for the path rules of Windows (`windows_paths`) or of the other systems.
fn program_text_for(exe: &Path, windows_paths: bool) -> Result<String, SettingsError> {
    let raw = exe.to_string_lossy();
    let text = match windows_paths {
        true => raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('\\', "/"),
        false => raw.into_owned(),
    };
    let unsafe_char = text
        .chars()
        .find(|c| matches!(c, '"' | '$' | '`' | '!' | '\\') || c.is_control());
    if let Some(found) = unsafe_char {
        return Err(SettingsError::Program(format!(
            "the path contains {found:?}"
        )));
    }
    if text.is_empty() {
        return Err(SettingsError::Program("the path is empty".to_string()));
    }
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '-'));
    Ok(match plain {
        true => text,
        false => format!("\"{text}\""),
    })
}

/// How Claude Code at a [`Place`] runs Pulso's commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    /// On this computer: bash, on Windows Git Bash when it is there ([`super::shell`]).
    Native(Shell),
    /// In a WSL distribution: bash in Linux, which starts `pulso.exe` through WSL's interop.
    Wsl(wsl::Conf),
}

/// One place where Claude Code keeps its user settings: this computer, or a WSL distribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The distribution's name; `None` for this computer.
    pub wsl: Option<String>,
    /// Claude Code's folder, as Pulso reaches it (`\\wsl$\<name>\home\<user>\.claude`).
    pub dir: PathBuf,
    /// Pulso's folder for the backups and records of this place.
    pub data: PathBuf,
    /// How Claude Code there runs Pulso's commands.
    pub runner: Runner,
}

impl Place {
    /// This computer's own Claude Code folder `dir`, with Pulso's data folder `data`.
    pub fn native(dir: &Path, data: &Path, shell: Shell) -> Self {
        Self {
            wsl: None,
            dir: dir.to_path_buf(),
            data: data.to_path_buf(),
            runner: Runner::Native(shell),
        }
    }

    /// The WSL distribution `name`, whose Claude Code folder is `dir` (see [`wsl::locate`]).
    /// Its backups and records go to `wsl\<name>` in Pulso's data folder `data`.
    pub fn wsl(name: &str, dir: &Path, data: &Path, conf: wsl::Conf) -> Self {
        Self {
            wsl: Some(name.to_string()),
            dir: dir.to_path_buf(),
            data: wsl::data_dir(data, name),
            runner: Runner::Wsl(conf),
        }
    }

    /// The name shown to the user: the distribution's name with "(WSL)", else this system's.
    pub fn label(&self) -> String {
        match &self.wsl {
            Some(name) => format!("{name} (WSL)"),
            None if cfg!(windows) => "Windows".to_string(),
            None => "this Mac".to_string(),
        }
    }

    /// Claude Code's folder exists here.
    pub fn found(&self) -> bool {
        self.dir.is_dir()
    }

    /// Why Claude Code here cannot run Pulso's commands, if it cannot.
    pub fn runnable(&self) -> Result<(), SettingsError> {
        match &self.runner {
            Runner::Native(shell) if !shell.is_supported() => Err(SettingsError::NoGitBash),
            Runner::Wsl(conf) if !conf.interop => Err(SettingsError::NoInterop),
            _ => Ok(()),
        }
    }

    /// The program part of Pulso's commands here (see [`program_text`]): in a distribution,
    /// the Linux path of `exe`.
    pub fn program(&self, exe: &Path) -> Result<String, SettingsError> {
        match &self.runner {
            Runner::Native(_) => program_text(exe),
            Runner::Wsl(conf) => {
                let path = wsl::linux_path(exe, &conf.mount_root).ok_or_else(|| {
                    SettingsError::Program("it is not on a drive letter".to_string())
                })?;
                program_text_for(Path::new(&path), false)
            }
        }
    }

    /// The settings file.
    pub fn settings(&self) -> PathBuf {
        self.dir.join(SETTINGS_FILE)
    }
}

/// The places to look at: this computer's Claude Code folder `native` (when known), then each
/// distribution of `distros` found under `wsl_root` ([`wsl::UNC_ROOT`]). The caller picks the
/// distributions (the running ones, or the ones Pulso wrote into): opening one starts it. A
/// distribution that cannot be located is left out, with a sentence that says why.
pub fn places(
    native: Option<&Path>,
    shell: Shell,
    data: &Path,
    distros: &[wsl::Distro],
    wsl_root: &Path,
) -> (Vec<Place>, Vec<String>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    if let Some(dir) = native {
        found.push(Place::native(dir, data, shell));
    }
    for distro in distros {
        match wsl::locate(wsl_root, distro) {
            Ok((dir, conf)) => found.push(Place::wsl(&distro.name, &dir, data, conf)),
            Err(why) => problems.push(format!(
                "Pulso could not look at Claude Code in {} (WSL): {why}",
                distro.name
            )),
        }
    }
    (found, problems)
}

/// What follows the flag in the hook command. The entry stays in the settings when the program
/// behind it is deleted, or replaced by an older Pulso that does not know the flag and ends with
/// exit code 2, which tells Claude Code to block the prompt. With this ending neither can stop or
/// disturb a session: its exit code is always 0 and it prints nothing (what some hooks print
/// becomes text for the model).
const HOOK_GUARD: &str = ">/dev/null 2>&1 || true";

/// The hook command for `exe`: `<program> --ai-hook >/dev/null 2>&1 || true`.
pub fn hook_command(exe: &Path) -> Result<String, SettingsError> {
    Ok(hook_command_for(&program_text(exe)?))
}

/// The hook command for the program part `program` (see [`program_text`]).
pub fn hook_command_for(program: &str) -> String {
    format!("{program} {HOOK_FLAG} {HOOK_GUARD}")
}

/// Splits a command into its first word (quotes removed) and the rest.
fn first_word(command: &str) -> (&str, &str) {
    let command = command.trim_start();
    for quote in ['"', '\''] {
        if let Some(rest) = command.strip_prefix(quote) {
            return match rest.find(quote) {
                Some(end) => (&rest[..end], &rest[end + 1..]),
                None => (rest, ""),
            };
        }
    }
    match command.find(char::is_whitespace) {
        Some(end) => (&command[..end], &command[end..]),
        None => (command, ""),
    }
}

/// A path for comparison: no verbatim prefix, forward slashes, lower case.
fn normalized_path(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    path.replace('\\', "/").to_lowercase()
}

/// This Pulso's own exe, normalized (`None` when it cannot be known).
fn own_exe() -> Option<&'static str> {
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let own = OWN.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        Some(normalized_path(&exe.to_string_lossy()))
    });
    own.as_deref()
}

/// True when `program` (a command's first word, quotes removed) is Pulso: a program named
/// `pulso` or `pulso.exe` in any folder, or this very exe whatever its name (a renamed copy).
fn is_pulso_program(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.to_ascii_lowercase();
    let named = name == "pulso" || name == "pulso.exe";
    named || own_exe().is_some_and(|own| own == normalized_path(program))
}

/// True when `command` runs Pulso (see [`is_pulso_program`]) with `flag` as its first argument.
/// A leading `{ ` (a bash group, as in the status line wrapper) is skipped.
pub fn is_pulso_command(command: &str, flag: &str) -> bool {
    let command = command.trim_start();
    let command = match command.strip_prefix("{ ") {
        Some(rest) => rest,
        None => command,
    };
    let (program, rest) = first_word(command);
    is_pulso_program(program) && rest.split_whitespace().next() == Some(flag)
}

fn is_pulso_handler(handler: &Json, flag: &str) -> bool {
    let command = handler.get("command").and_then(Json::as_str);
    command.is_some_and(|command| is_pulso_command(command, flag))
}

/// The matcher group Pulso adds for one event.
fn pulso_group(command: &str, matcher: Option<&str>) -> Json {
    let handler = Json::Object(vec![
        ("type".to_string(), Json::string("command")),
        ("command".to_string(), Json::string(command)),
        (
            "timeout".to_string(),
            Json::Number(HOOK_TIMEOUT_SECS.into()),
        ),
    ]);
    let mut entries = Vec::new();
    if let Some(matcher) = matcher {
        entries.push(("matcher".to_string(), Json::string(matcher)));
    }
    entries.push(("hooks".to_string(), Json::Array(vec![handler])));
    Json::Object(entries)
}

/// Removes Pulso's handlers from the matcher groups of one event, and the groups that become
/// empty because of it. True when something was removed.
fn remove_from_groups(groups: &mut Vec<Json>, flag: &str) -> bool {
    let mut removed = false;
    let mut emptied = Vec::new();
    for (index, group) in groups.iter_mut().enumerate() {
        let Some(handlers) = group.get_mut("hooks").and_then(Json::as_array_mut) else {
            continue;
        };
        let before = handlers.len();
        handlers.retain(|handler| !is_pulso_handler(handler, flag));
        if handlers.len() != before {
            removed = true;
            if handlers.is_empty() {
                emptied.push(index);
            }
        }
    }
    let mut index = 0;
    groups.retain(|_| {
        let keep = !emptied.contains(&index);
        index += 1;
        keep
    });
    removed
}

fn shape(what: impl Into<String>) -> SettingsError {
    SettingsError::Shape(what.into())
}

/// What [`add_hooks`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// The document changed.
    pub changed: bool,
    /// The containers Pulso created: `hooks` and `hooks.<Event>`.
    pub created: Vec<String>,
}

/// Adds Pulso's hook groups for `command` to `doc`. Groups already there with exactly this
/// command are kept as they are (so turning on twice changes nothing); Pulso handlers with
/// another command or an older set of events are replaced.
pub fn add_hooks(doc: &mut Json, command: &str) -> Result<Added, SettingsError> {
    if doc.as_object().is_none() {
        return Err(shape("the file does not hold one JSON object"));
    }
    let mut added = Added::default();
    match doc.get("hooks") {
        None => {
            doc.set("hooks", Json::object());
            added.created.push("hooks".to_string());
        }
        Some(Json::Object(_)) => {}
        Some(_) => return Err(shape("\"hooks\" is not an object")),
    }
    let Some(hooks) = doc.get_mut("hooks") else {
        return Err(shape("\"hooks\" is not an object"));
    };
    // Check every list first, so an error leaves nothing half done.
    for (event, _) in HOOK_EVENTS {
        if hooks
            .get(event)
            .is_some_and(|groups| groups.as_array().is_none())
        {
            return Err(shape(format!("\"hooks.{event}\" is not a list")));
        }
    }
    for (event, matcher) in HOOK_EVENTS {
        let wanted = pulso_group(command, matcher);
        if hooks.get(event).is_none() {
            hooks.set(event, Json::Array(Vec::new()));
            added.created.push(format!("hooks.{event}"));
        }
        let Some(groups) = hooks.get_mut(event).and_then(Json::as_array_mut) else {
            continue;
        };
        let ours = groups.iter().filter(|group| group_has_pulso(group)).count();
        if ours == 1 && groups.contains(&wanted) {
            continue;
        }
        remove_from_groups(groups, HOOK_FLAG);
        groups.push(wanted);
        added.changed = true;
    }
    // Pulso entries under events Pulso no longer uses (an older version) go too.
    if let Some(events) = hooks.as_object_mut() {
        for (event, groups) in events.iter_mut() {
            let current = HOOK_EVENTS.iter().any(|(name, _)| name == event);
            if let (false, Some(list)) = (current, groups.as_array_mut()) {
                added.changed |= remove_from_groups(list, HOOK_FLAG);
            }
        }
    }
    Ok(added)
}

fn group_has_pulso(group: &Json) -> bool {
    let handlers = group.get("hooks").and_then(Json::as_array);
    handlers.is_some_and(|handlers| handlers.iter().any(|h| is_pulso_handler(h, HOOK_FLAG)))
}

/// Removes every Pulso hook handler from `doc`, with the groups that become empty because of
/// it. An event list or the `hooks` object that becomes empty is removed only when Pulso
/// created it (`created`, from [`add_hooks`]); without that record (`None`) it is removed
/// whenever Pulso's removal emptied it. True when `doc` changed.
pub fn remove_hooks(doc: &mut Json, created: Option<&[String]>) -> bool {
    let made_by_pulso = |path: &str| created.is_none_or(|list| list.iter().any(|p| p == path));
    let Some(events) = doc.get_mut("hooks").and_then(Json::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    let mut emptied: Vec<String> = Vec::new();
    for (event, groups) in events.iter_mut() {
        let Some(list) = groups.as_array_mut() else {
            continue;
        };
        if remove_from_groups(list, HOOK_FLAG) {
            changed = true;
            if list.is_empty() && made_by_pulso(&format!("hooks.{event}")) {
                emptied.push(event.clone());
            }
        }
    }
    events.retain(|(event, groups)| {
        let empty = groups.as_array().is_some_and(Vec::is_empty);
        !(empty && emptied.contains(event))
    });
    if changed && events.is_empty() && made_by_pulso("hooks") {
        doc.remove("hooks");
    }
    changed
}

/// How far Pulso's entries in the settings are set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Setup {
    /// No Pulso entry.
    #[default]
    Off,
    /// Exactly the entries this Pulso would write.
    On,
    /// Pulso entries from an older version, or running another copy of Pulso (moved, deleted):
    /// "Turn on" again updates them.
    Outdated,
}

fn pulso_handler_count(doc: &Json) -> usize {
    let Some(events) = doc.get("hooks").and_then(Json::as_object) else {
        return 0;
    };
    let groups = events.iter().filter_map(|(_, groups)| groups.as_array());
    let handlers = groups
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(Json::as_array))
        .flatten();
    handlers
        .into_iter()
        .filter(|handler| is_pulso_handler(handler, HOOK_FLAG))
        .count()
}

/// True when `doc` holds at least one Pulso hook handler.
pub fn has_hooks(doc: &Json) -> bool {
    pulso_handler_count(doc) > 0
}

/// Pulso's hook entries compared with what `command` would need.
pub fn hooks_setup(doc: &Json, command: &str) -> Setup {
    let count = pulso_handler_count(doc);
    if count == 0 {
        return Setup::Off;
    }
    let hooks = doc.get("hooks");
    let complete = HOOK_EVENTS.iter().all(|(event, matcher)| {
        let groups = hooks
            .and_then(|hooks| hooks.get(event))
            .and_then(Json::as_array);
        groups.is_some_and(|groups| groups.contains(&pulso_group(command, *matcher)))
    });
    match complete && count == HOOK_EVENTS.len() {
        true => Setup::On,
        false => Setup::Outdated,
    }
}

/// Reads the settings file: `None` when it does not exist.
fn read_text(path: &Path) -> Result<Option<String>, SettingsError> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SettingsError::Read(error)),
    };
    let mut bytes = Vec::new();
    let mut limited = file.take(MAX_SETTINGS_BYTES + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(SettingsError::Read)?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(_) => Err(SettingsError::Parse("not UTF-8".to_string())),
    }
}

fn parse(text: &str) -> Result<Json, SettingsError> {
    let doc = json::parse_file(text).map_err(|error| SettingsError::Parse(error.to_string()))?;
    match doc.as_object() {
        Some(_) => Ok(doc),
        None => Err(shape("the file does not hold one JSON object")),
    }
}

/// Reads and parses the settings file; a missing file reads as an empty object.
pub fn load(path: &Path) -> Result<Json, SettingsError> {
    match read_text(path)? {
        Some(text) => parse(&text),
        None => Ok(Json::object()),
    }
}

/// `text` without the white space between JSON tokens.
fn compact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in text.chars() {
        if in_string {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
        } else if !matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{feff}') {
            in_string = c == '"';
            out.push(c);
        }
    }
    out
}

fn duplicate_key(value: &Json) -> Option<&str> {
    match value {
        Json::Object(entries) => {
            for (index, (key, _)) in entries.iter().enumerate() {
                if entries[..index].iter().any(|(other, _)| other == key) {
                    return Some(key);
                }
            }
            entries.iter().find_map(|(_, value)| duplicate_key(value))
        }
        Json::Array(items) => items.iter().find_map(duplicate_key),
        _ => None,
    }
}

/// Checks that writing `doc` (parsed from `text`) back gives `text` again, apart from white
/// space, so that Pulso's change is the only change.
pub fn check_fidelity(text: &str, doc: &Json) -> Result<(), SettingsError> {
    if let Some(key) = duplicate_key(doc) {
        return Err(SettingsError::Fidelity(format!(
            "the key \"{key}\" appears twice in one object"
        )));
    }
    let again =
        serde_json::to_string(doc).map_err(|error| SettingsError::Parse(error.to_string()))?;
    if compact(text) != again {
        return Err(SettingsError::Fidelity(
            "a number or a character is written in a form Pulso would change, such as 1e3 or \\u00e9".to_string(),
        ));
    }
    Ok(())
}

/// The file to write: the target of a symbolic link, else `path` itself. A link to a missing
/// file is refused: replacing it with a regular file would cut the user's link.
fn write_target(path: &Path) -> Result<PathBuf, SettingsError> {
    let is_link = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    match is_link {
        true => fs::canonicalize(path).map_err(|_| SettingsError::DanglingLink),
        false => Ok(path.to_path_buf()),
    }
}

/// Marker in Pulso's data folder: the settings file did not exist before Pulso's first change
/// (so there is no `claude-settings.orig.json` to keep).
pub const ORIGINAL_ABSENT_FILE: &str = "claude-settings.orig.absent";

/// Permissions of the copies Pulso keeps of the user's settings (the first original, the latest
/// backup, the saved status line). They are full copies and may hold tokens, so on Unix they
/// are readable and writable by the owner only, whatever the mode of the settings file and of
/// the folder. `None` on Windows, where a file takes the access list of the user's data folder.
fn private() -> Option<fs::Permissions> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Gives a copy written by an older Pulso the permissions of [`private`]. A missing file is
/// fine, and a link is left alone (changing it would change the file it points to).
fn make_private(path: &Path) {
    let plain_file = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file());
    if let (true, Some(permissions)) = (plain_file, private()) {
        let _ = fs::set_permissions(path, permissions);
    }
}

/// Writes `bytes` to `path` only if `path` does not exist yet, without ever leaving half a
/// file: a temporary file is written and flushed, then linked to `path`, which fails if
/// `path` appeared meanwhile. Where hard links are not available the temporary file is renamed.
fn write_once(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    let temporary = atomic::temporary_path(path);
    let written = atomic::write_new_file(&temporary, bytes, private().as_ref(), true);
    let placed = written.and_then(|()| match fs::hard_link(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(_) if !path.exists() => fs::rename(&temporary, path),
        Err(_) => Ok(()),
    });
    let _ = fs::remove_file(&temporary);
    placed
}

/// Keeps the text of the settings file before Pulso's change in `folder`: as the latest backup,
/// and as the first original if there is none yet. When the file did not exist (`None`), that
/// is recorded instead, so a later copy that already holds Pulso's entries is never taken for
/// the original.
fn keep_backups(folder: &Path, previous: Option<&str>) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    make_private(&folder.join(STATUSLINE_SAVED_FILE));
    let first_known =
        folder.join(ORIGINAL_FILE).exists() || folder.join(ORIGINAL_ABSENT_FILE).exists();
    match previous {
        Some(text) => {
            if !first_known {
                write_once(&folder.join(ORIGINAL_FILE), text.as_bytes())?;
            }
            make_private(&folder.join(ORIGINAL_FILE));
            atomic::write_atomically(
                &folder.join(BACKUP_FILE),
                text.as_bytes(),
                private().as_ref(),
            )
        }
        None if first_known => Ok(()),
        None => write_once(
            &folder.join(ORIGINAL_ABSENT_FILE),
            b"settings.json did not exist before Pulso's first change\n",
        ),
    }
}

/// Applies `change` to the settings file at `path` and saves it when `change` reports a
/// change. A missing file starts as `{}` and is created only if something is added. `backup`
/// is a folder where the previous text is kept. True when the file was written.
pub fn edit(
    path: &Path,
    backup: Option<&Path>,
    mut change: impl FnMut(&mut Json) -> Result<bool, SettingsError>,
) -> Result<bool, SettingsError> {
    let target = write_target(path)?;
    for _ in 0..ATTEMPTS {
        let original = read_text(&target)?;
        let (mut doc, style) = match &original {
            Some(text) => {
                let doc = parse(text)?;
                check_fidelity(text, &doc)?;
                (doc, Style::of(text))
            }
            None => (Json::object(), Style::default()),
        };
        if !change(&mut doc)? {
            return Ok(false);
        }
        let text = style
            .write(&doc)
            .map_err(|error| SettingsError::Parse(error.to_string()))?;
        if let Some(folder) = backup {
            keep_backups(folder, original.as_deref()).map_err(SettingsError::Write)?;
        }
        if read_text(&target)? != original {
            continue;
        }
        let permissions = fs::metadata(&target).ok().map(|meta| meta.permissions());
        atomic::write_atomically(&target, text.as_bytes(), permissions.as_ref())
            .map_err(SettingsError::Write)?;
        return Ok(true);
    }
    Err(SettingsError::Busy)
}

/// What the window shows about Claude Code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// Claude Code's folder exists on this PC.
    pub found: bool,
    /// Pulso's hook ("Show when Claude Code is waiting").
    pub waiting: Setup,
    /// Pulso's status line bridge ("Show Claude Code's usage limits").
    pub usage: Setup,
}

/// Reads the status from Claude Code's folder `dir`, comparing Pulso's entries with what `exe`
/// would write (without `exe`, any Pulso entry counts as on).
pub fn status(dir: &Path, exe: Option<&Path>) -> Result<Status, SettingsError> {
    let program = exe.and_then(|exe| program_text(exe).ok());
    status_for(dir, program.as_deref())
}

/// [`status`] at `place`, comparing with the program part Pulso would write there.
pub fn status_at(place: &Place, exe: Option<&Path>) -> Result<Status, SettingsError> {
    let program = exe.and_then(|exe| place.program(exe).ok());
    status_for(&place.dir, program.as_deref())
}

fn status_for(dir: &Path, program: Option<&str>) -> Result<Status, SettingsError> {
    if !dir.is_dir() {
        return Ok(Status::default());
    }
    let doc = load(&dir.join(SETTINGS_FILE))?;
    let waiting = match program {
        Some(program) => hooks_setup(&doc, &hook_command_for(program)),
        None if has_hooks(&doc) => Setup::On,
        None => Setup::Off,
    };
    Ok(Status {
        found: true,
        waiting,
        usage: statusline_setup(&doc, program),
    })
}

/// The record of the containers Pulso created, for one settings file.
#[derive(Debug, Serialize, serde::Deserialize)]
struct CreatedRecord {
    settings: String,
    created: Vec<String>,
}

/// The containers Pulso created in the settings file at `settings`; `None` without a record,
/// or when the record is about another file (`CLAUDE_CONFIG_DIR` changed).
fn read_created(data: &Path, settings: &Path) -> Option<Vec<String>> {
    let text = fs::read_to_string(data.join(CREATED_FILE)).ok()?;
    let record: CreatedRecord = serde_json::from_str(&text).ok()?;
    (record.settings == settings.to_string_lossy()).then_some(record.created)
}

fn save_created(data: &Path, settings: &Path, created: &[String]) -> io::Result<()> {
    let record = CreatedRecord {
        settings: settings.to_string_lossy().into_owned(),
        created: created.to_vec(),
    };
    let text = serde_json::to_vec(&record).map_err(io::Error::other)?;
    fs::create_dir_all(data)?;
    atomic::write_atomically(&data.join(CREATED_FILE), &text, None)
}

/// True when the container `path` (`hooks` or `hooks.<Event>`) holds a Pulso hook handler.
fn holds_pulso(doc: &Json, path: &str) -> bool {
    match path.strip_prefix("hooks.") {
        None => path == "hooks" && has_hooks(doc),
        Some(event) => {
            let groups = doc.get("hooks").and_then(|hooks| hooks.get(event));
            let groups = groups.and_then(Json::as_array);
            groups.is_some_and(|groups| groups.iter().any(group_has_pulso))
        }
    }
}

/// "Turn on": adds the hook that runs `exe --ai-hook`, or updates Pulso's entries. `data` is
/// Pulso's data folder (backups, the record of what Pulso created). True when the file changed.
/// Once the settings are written, a failure to save the record only costs the user's empty
/// containers at "Turn off" (they are removed as if Pulso had made them), so it is not an error.
pub fn turn_on_waiting(
    dir: &Path,
    exe: &Path,
    data: &Path,
    shell: &Shell,
) -> Result<bool, SettingsError> {
    turn_on_waiting_at(&Place::native(dir, data, shell.clone()), exe)
}

/// [`turn_on_waiting`] at `place`.
pub fn turn_on_waiting_at(place: &Place, exe: &Path) -> Result<bool, SettingsError> {
    place.runnable()?;
    let command = hook_command_for(&place.program(exe)?);
    let path = place.settings();
    let data = place.data.as_path();
    let earlier = read_created(data, &path).unwrap_or_default();
    let mut created = Vec::new();
    let changed = edit(&path, Some(data), |doc| {
        let added = add_hooks(doc, &command)?;
        // Recorded containers that no longer hold a Pulso entry are the user's now.
        let mut all: Vec<String> = earlier
            .iter()
            .filter(|container| holds_pulso(doc, container))
            .cloned()
            .collect();
        for container in added.created {
            if !all.contains(&container) {
                all.push(container);
            }
        }
        created = all;
        Ok(added.changed)
    })?;
    if changed && let Err(error) = save_created(data, &path, &created) {
        log::warn!("the record of Pulso's containers could not be saved: {error}");
    }
    Ok(changed)
}

/// "Turn off": removes Pulso's hook entries only. True when the file changed. A file without
/// any Pulso entry is not touched at all (and not checked further), so the uninstaller never
/// reports a settings file of someone who did not use this.
pub fn turn_off_waiting(dir: &Path, data: &Path) -> Result<bool, SettingsError> {
    let path = dir.join(SETTINGS_FILE);
    let unused = match read_text(&path)? {
        None => true,
        Some(text) if !text.contains(HOOK_FLAG) => true,
        Some(text) => !has_hooks(&parse(&text)?),
    };
    if unused {
        let _ = fs::remove_file(data.join(CREATED_FILE));
        return Ok(false);
    }
    let created = read_created(data, &path);
    let changed = edit(&path, Some(data), |doc| {
        Ok(remove_hooks(doc, created.as_deref()))
    })?;
    let _ = fs::remove_file(data.join(CREATED_FILE));
    Ok(changed)
}

/// Removes everything Pulso added to Claude Code's settings (the uninstaller). A missing
/// folder or file is not an error.
pub fn turn_off_all(dir: &Path, data: &Path) -> Result<bool, SettingsError> {
    if !dir.is_dir() {
        return Ok(false);
    }
    let waiting = turn_off_waiting(dir, data)?;
    let usage = turn_off_usage(dir, data)?;
    Ok(waiting || usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook";

    /// A settings file with the user's own hooks, unknown keys and a statusLine.
    const USER_SETTINGS: &str = r#"{
  "$schema": "https://json.schemastore.org/claude-code-settings.json",
  "model": "opus",
  "permissions": {
    "allow": [
      "Bash(npm run test:*)"
    ],
    "deny": []
  },
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          {
            "type": "command",
            "command": "npx prettier --write \"$CLAUDE_FILE_PATHS\""
          }
        ]
      }
    ],
    "Notification": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "notify-send Claude"
          }
        ]
      }
    ]
  },
  "statusLine": {
    "type": "command",
    "command": "bash ~/.claude/statusline.sh",
    "padding": 0
  },
  "futureSetting": {
    "nested": [
      1,
      2.5,
      null,
      true
    ]
  }
}
"#;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-claude-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn doc(text: &str) -> Json {
        json::parse_file(text).unwrap()
    }

    fn written(doc: &Json, like: &str) -> String {
        Style::of(like).write(doc).unwrap()
    }

    fn pulso_handlers(doc: &Json) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for (event, groups) in doc.get("hooks").and_then(Json::as_object).unwrap() {
            for group in groups.as_array().unwrap() {
                for handler in group.get("hooks").and_then(Json::as_array).unwrap() {
                    if is_pulso_handler(handler, HOOK_FLAG) {
                        let command = handler.get("command").and_then(Json::as_str).unwrap();
                        found.push((event.clone(), command.to_string()));
                    }
                }
            }
        }
        found
    }

    #[test]
    fn program_paths_are_made_shell_safe() {
        let windows = |path: &str| program_text_for(Path::new(path), true);
        assert_eq!(
            windows(r"C:\Users\me\AppData\Local\Programs\Pulso\pulso.exe").unwrap(),
            "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe"
        );
        assert_eq!(
            windows(r"C:\Users\Ana Maria\AppData\Local\Programs\Pulso\pulso.exe").unwrap(),
            "\"C:/Users/Ana Maria/AppData/Local/Programs/Pulso/pulso.exe\""
        );
        assert_eq!(
            windows(r"\\?\C:\Users\joão\pulso.exe").unwrap(),
            "\"C:/Users/joão/pulso.exe\""
        );
        let mac = "/Applications/Pulso.app/Contents/MacOS/pulso";
        for windows_paths in [true, false] {
            assert_eq!(
                program_text_for(Path::new(mac), windows_paths).unwrap(),
                mac
            );
            for bad in [
                "C:/a$b/pulso.exe",
                "C:/x\"y/pulso.exe",
                "C:/a`b/pulso.exe",
                "C:/a!b/pulso.exe",
                "C:/a\nb/pulso.exe",
                "",
            ] {
                let result = program_text_for(Path::new(bad), windows_paths);
                assert!(result.is_err(), "{bad:?} ({windows_paths})");
            }
        }
        assert!(windows(r"C:\Users\a$b\pulso.exe").is_err());
        let exe = Path::new("C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe");
        assert_eq!(
            hook_command(exe).unwrap(),
            "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook >/dev/null 2>&1 || true"
        );
    }

    #[test]
    fn an_entry_without_the_guard_is_updated_and_removed() {
        let exe = Path::new("C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe");
        let command = hook_command(exe).unwrap();
        assert!(is_pulso_command(&command, HOOK_FLAG));
        let mut settings = parse("{}").unwrap();
        // COMMAND is the form of earlier builds, without the guard.
        add_hooks(&mut settings, COMMAND).unwrap();
        assert_eq!(hooks_setup(&settings, &command), Setup::Outdated);
        assert!(add_hooks(&mut settings, &command).unwrap().changed);
        assert_eq!(hooks_setup(&settings, &command), Setup::On);
        assert!(remove_hooks(&mut settings, None));
        assert!(!has_hooks(&settings));
    }

    #[test]
    fn a_backslash_in_a_name_is_refused_where_it_is_no_separator() {
        // On macOS `/Users/me/odd\name/pulso` is one folder named `odd\name`: written with a
        // `/` it would be another file, and inside double quotes bash reads `\` as an escape.
        let odd = Path::new("/Users/me/odd\\name/Pulso.app/Contents/MacOS/pulso");
        let refused = program_text_for(odd, false).unwrap_err();
        assert!(refused.to_string().contains("'\\\\'"), "{refused}");
        // On Windows the same character separates folders.
        assert_eq!(
            program_text_for(Path::new(r"C:\Program Files\Pulso\pulso.exe"), true).unwrap(),
            "\"C:/Program Files/Pulso/pulso.exe\""
        );
        // The verbatim prefix is a Windows form only.
        assert!(program_text_for(Path::new(r"\\?\C:\pulso.exe"), false).is_err());
    }

    #[test]
    fn pulso_commands_are_recognised() {
        assert!(is_pulso_command(COMMAND, HOOK_FLAG));
        assert!(is_pulso_command(
            "\"C:/Users/Ana Maria/Pulso/pulso.exe\" --ai-hook",
            HOOK_FLAG
        ));
        assert!(is_pulso_command(
            r"C:\Old\Place\Pulso.EXE --ai-hook",
            HOOK_FLAG
        ));
        assert!(is_pulso_command(
            "/Applications/Pulso.app/Contents/MacOS/pulso --ai-hook",
            HOOK_FLAG
        ));
        assert!(is_pulso_command(
            "'/opt/my tools/pulso' --ai-hook",
            HOOK_FLAG
        ));
        assert!(!is_pulso_command("C:/Pulso/pulso.exe", HOOK_FLAG));
        assert!(!is_pulso_command(
            "C:/Pulso/pulso.exe --statusline",
            HOOK_FLAG
        ));
        assert!(!is_pulso_command(
            "C:/tools/notpulso.exe --ai-hook",
            HOOK_FLAG
        ));
        assert!(!is_pulso_command("echo pulso.exe --ai-hook", HOOK_FLAG));
        assert!(!is_pulso_command("bash -c 'pulso --ai-hook'", HOOK_FLAG));
        assert!(!is_pulso_command("", HOOK_FLAG));
        assert!(!is_pulso_command("\"unterminated", HOOK_FLAG));
    }

    #[test]
    fn turning_on_keeps_the_users_hooks_and_unknown_keys() {
        let mut settings = doc(USER_SETTINGS);
        assert!(add_hooks(&mut settings, COMMAND).unwrap().changed);
        let text = written(&settings, USER_SETTINGS);
        // Every line of the user's file is still there, in the same order.
        let mut lines = text.lines();
        for line in USER_SETTINGS.lines() {
            let line = line.trim_end_matches(',');
            assert!(
                lines.any(|other| other.trim_end_matches(',') == line),
                "lost: {line}"
            );
        }
        let keys: Vec<&str> = settings
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "$schema",
                "model",
                "permissions",
                "hooks",
                "statusLine",
                "futureSetting"
            ]
        );
        let events: Vec<&str> = settings
            .get("hooks")
            .unwrap()
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(
            events,
            [
                "PostToolUse",
                "Notification",
                "SessionStart",
                "UserPromptSubmit",
                "PostToolUseFailure",
                "Stop",
                "Interrupt",
                "SessionEnd"
            ]
        );
        // The user's groups come first; Pulso's group is added after them.
        let post = settings
            .get("hooks")
            .unwrap()
            .get("PostToolUse")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(post.len(), 2);
        assert_eq!(
            post[0].get("matcher").and_then(Json::as_str),
            Some("Edit|Write")
        );
        let notification = settings
            .get("hooks")
            .unwrap()
            .get("Notification")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(
            notification[1].get("matcher").and_then(Json::as_str),
            Some(NOTIFICATION_MATCHER)
        );
        assert_eq!(pulso_handlers(&settings).len(), HOOK_EVENTS.len());
        assert!(has_hooks(&settings));
        assert!(text.contains("\"timeout\": 10"));
    }

    #[test]
    fn turning_on_twice_changes_nothing() {
        let mut settings = doc(USER_SETTINGS);
        assert!(add_hooks(&mut settings, COMMAND).unwrap().changed);
        let once = settings.clone();
        assert!(!add_hooks(&mut settings, COMMAND).unwrap().changed);
        assert_eq!(settings, once);
    }

    #[test]
    fn an_older_pulso_entry_is_replaced_not_doubled() {
        let mut settings = doc(USER_SETTINGS);
        add_hooks(&mut settings, "D:/Old/pulso.exe --ai-hook").unwrap();
        assert!(add_hooks(&mut settings, COMMAND).unwrap().changed);
        let handlers = pulso_handlers(&settings);
        assert_eq!(handlers.len(), HOOK_EVENTS.len());
        assert!(handlers.iter().all(|(_, command)| command == COMMAND));
    }

    #[test]
    fn turning_off_gives_back_the_original_file() {
        for original in [
            USER_SETTINGS,
            "{}\n",
            "{\n  \"model\": \"sonnet\"\n}\n",
            "{\r\n    \"model\": \"opus\",\r\n    \"env\": {\r\n        \"A\": \"1\"\r\n    }\r\n}",
            "\u{feff}{\n\t\"a\": 1\n}\n",
        ] {
            let mut settings = doc(original);
            assert!(add_hooks(&mut settings, COMMAND).unwrap().changed);
            assert!(remove_hooks(&mut settings, None));
            assert_eq!(written(&settings, original), original, "{original:?}");
            assert!(
                !remove_hooks(&mut settings, None),
                "a second turn-off changes nothing"
            );
        }
    }

    #[test]
    fn turning_off_removes_only_pulso_handlers() {
        // A user group that also holds a Pulso handler (edited by hand) keeps its own handler.
        let mixed = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"},{"type":"command","command":"pulso --ai-hook"}]}],"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"guard.sh"}]}]}}"#;
        let mut settings = doc(mixed);
        assert!(has_hooks(&settings));
        assert!(remove_hooks(&mut settings, None));
        assert!(!has_hooks(&settings));
        let expected = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}],"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"guard.sh"}]}]}}"#;
        assert_eq!(serde_json::to_string(&settings).unwrap(), expected);
        // Lists the user left empty stay.
        let empty = r#"{"hooks":{"Stop":[],"SessionEnd":[{"hooks":[{"type":"command","command":"pulso.exe --ai-hook"}]}]}}"#;
        let mut settings = doc(empty);
        assert!(remove_hooks(&mut settings, None));
        assert_eq!(
            serde_json::to_string(&settings).unwrap(),
            r#"{"hooks":{"Stop":[]}}"#
        );
    }

    #[test]
    fn unexpected_shapes_are_refused_without_a_change() {
        for text in [
            r#"{"hooks":[]}"#,
            r#"{"hooks":"none"}"#,
            r#"{"hooks":{"Stop":{}}}"#,
            r#"{"hooks":{"SessionEnd":"x"}}"#,
        ] {
            let mut settings = doc(text);
            let before = settings.clone();
            assert!(
                matches!(
                    add_hooks(&mut settings, COMMAND),
                    Err(SettingsError::Shape(_))
                ),
                "{text}"
            );
            assert_eq!(settings, before, "{text}");
        }
        let mut array = doc("[]");
        assert!(add_hooks(&mut array, COMMAND).is_err());
        assert!(!remove_hooks(&mut array, None));
        // Strange shapes the hook does not need are left alone by turn-off.
        let mut odd = doc(r#"{"hooks":{"Stop":"x","SessionEnd":[{"matcher":"x"},7]}}"#);
        assert!(!remove_hooks(&mut odd, None));
        assert!(!has_hooks(&odd));
    }

    #[cfg(unix)]
    #[test]
    fn the_copies_of_the_settings_are_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = scratch_dir("private");
        let claude = dir.join(".claude");
        fs::create_dir_all(&claude).unwrap();
        let path = claude.join(SETTINGS_FILE);
        let settings =
            r#"{"env":{"TOKEN":"secret"},"statusLine":{"type":"command","command":"my-line"}}"#;
        fs::write(&path, settings).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let data = dir.join("data");
        fs::create_dir_all(&data).unwrap();
        let exe = Path::new("/Applications/Pulso.app/Contents/MacOS/pulso");

        assert!(turn_on_waiting(&claude, exe, &data, &Shell::Posix).unwrap());
        assert_eq!(mode(&data.join(ORIGINAL_FILE)), 0o600);
        assert_eq!(mode(&data.join(BACKUP_FILE)), 0o600);
        // The settings file itself keeps the mode its owner gave it.
        assert_eq!(mode(&path), 0o644);

        // A copy written by an older Pulso with a wider mode is narrowed at the next change.
        fs::set_permissions(data.join(ORIGINAL_FILE), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(turn_on_usage(&claude, exe, &data, &Shell::Posix).unwrap());
        assert_eq!(mode(&data.join(ORIGINAL_FILE)), 0o600);
        assert_eq!(mode(&data.join(STATUSLINE_SAVED_FILE)), 0o600);
        // So is a saved status line, as soon as the settings change again.
        fs::set_permissions(
            data.join(STATUSLINE_SAVED_FILE),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(turn_off_waiting(&claude, &data).unwrap());
        assert_eq!(mode(&data.join(STATUSLINE_SAVED_FILE)), 0o600);
        assert_eq!(mode(&data.join(ORIGINAL_FILE)), 0o600);
        assert_eq!(mode(&data.join(BACKUP_FILE)), 0o600);
        assert_eq!(mode(&data.join(STATUSLINE_SAVED_FILE)), 0o600);
        assert_eq!(
            fs::read_to_string(data.join(ORIGINAL_FILE)).unwrap(),
            settings
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_is_edited_atomically_with_a_backup() {
        let dir = scratch_dir("file");
        let claude = dir.join(".claude");
        fs::create_dir_all(&claude).unwrap();
        let path = claude.join(SETTINGS_FILE);
        fs::write(&path, USER_SETTINGS).unwrap();
        let data = dir.join("data");
        let exe = Path::new("C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe");

        assert_eq!(
            status(&claude, None).unwrap(),
            Status {
                found: true,
                waiting: Setup::Off,
                usage: Setup::Off
            }
        );
        assert!(turn_on_waiting(&claude, exe, &data, &Shell::Posix).unwrap());
        assert_eq!(
            status(&claude, None).unwrap(),
            Status {
                found: true,
                waiting: Setup::On,
                usage: Setup::Off
            }
        );
        assert_eq!(
            fs::read_to_string(data.join(BACKUP_FILE)).unwrap(),
            USER_SETTINGS
        );
        assert!(
            !turn_on_waiting(&claude, exe, &data, &Shell::Posix).unwrap(),
            "already on"
        );
        assert!(turn_off_waiting(&claude, &data).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), USER_SETTINGS);
        assert!(!turn_off_waiting(&claude, &data).unwrap(), "already off");
        let names: Vec<String> = fs::read_dir(&claude)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [SETTINGS_FILE], "no temporary file is left");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_created_on_turn_on_only() {
        let dir = scratch_dir("missing");
        let data = dir.join("data");
        let exe = Path::new("/opt/pulso/pulso");
        assert!(!turn_off_waiting(&dir, &data).unwrap());
        assert!(!dir.join(SETTINGS_FILE).exists());
        assert!(!data.exists(), "no backup of a file that did not exist");
        assert!(turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(has_hooks(&load(&dir.join(SETTINGS_FILE)).unwrap()));
        assert!(turn_off_waiting(&dir, &data).unwrap());
        assert_eq!(fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(), "{}\n");
        let gone = dir.join("no-claude-here");
        assert_eq!(status(&gone, None).unwrap(), Status::default());
        assert!(!turn_off_all(&gone, &data).unwrap());
        assert!(!gone.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_reported_and_left_alone() {
        let dir = scratch_dir("broken");
        let data = dir.join("data");
        let exe = Path::new("/opt/pulso/pulso");
        let path = dir.join(SETTINGS_FILE);
        for (text, json_error) in [
            ("{ \"model\": \"opus\", }", true),
            ("// my settings\n{}", true),
            ("[1, 2]", false),
        ] {
            fs::write(&path, text).unwrap();
            let result = turn_on_waiting(&dir, exe, &data, &Shell::Posix);
            match json_error {
                true => assert!(matches!(result, Err(SettingsError::Parse(_))), "{text}"),
                false => assert!(matches!(result, Err(SettingsError::Shape(_))), "{text}"),
            }
            assert!(status(&dir, None).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        fs::write(&path, [0xff, 0xfe, b'{', b'}']).unwrap();
        assert!(matches!(
            turn_on_waiting(&dir, exe, &data, &Shell::Posix),
            Err(SettingsError::Parse(_))
        ));
        let large = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_SETTINGS_BYTES as usize));
        fs::write(&path, &large).unwrap();
        assert!(matches!(
            turn_on_waiting(&dir, exe, &data, &Shell::Posix),
            Err(SettingsError::TooLarge)
        ));
        assert!(!data.join(BACKUP_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_change_made_meanwhile_is_not_overwritten() {
        let dir = scratch_dir("race");
        let path = dir.join(SETTINGS_FILE);
        fs::write(&path, "{\"model\": \"opus\"}").unwrap();
        let mut calls = 0;
        let result = edit(&path, None, |doc| {
            calls += 1;
            if calls == 1 {
                // Claude Code saves the file while Pulso is working on it.
                fs::write(&path, "{\"model\": \"sonnet\"}").unwrap();
            }
            add_hooks(doc, COMMAND).map(|added| added.changed)
        });
        assert!(result.unwrap());
        assert_eq!(calls, 2, "the edit started over from the new content");
        let saved = load(&path).unwrap();
        assert_eq!(saved.get("model").and_then(Json::as_str), Some("sonnet"));
        assert!(has_hooks(&saved));
        let mut always = 0;
        let busy = edit(&path, None, |doc| {
            always += 1;
            fs::write(&path, format!("{{\"n\": {always}}}")).unwrap();
            add_hooks(doc, "pulso --ai-hook").map(|added| added.changed)
        });
        assert!(matches!(busy, Err(SettingsError::Busy)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_settings_file_stays_a_link() {
        let dir = scratch_dir("link");
        let real = dir.join("dotfiles-settings.json");
        fs::write(&real, "{}\n").unwrap();
        let link = dir.join(SETTINGS_FILE);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(
            turn_on_waiting(
                &dir,
                Path::new("/opt/pulso/pulso"),
                &dir.join("data"),
                &Shell::Posix
            )
            .unwrap()
        );
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(has_hooks(&load(&real).unwrap()));
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod setup_tests {
    use super::*;

    const COMMAND: &str = "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook";

    fn doc(text: &str) -> Json {
        json::parse_file(text).unwrap()
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-claude-setup-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_users_empty_containers_stay_after_on_and_off() {
        for original in [
            "{\n  \"hooks\": {}\n}\n",
            "{\n  \"hooks\": {\n    \"Stop\": [],\n    \"SessionEnd\": []\n  }\n}\n",
        ] {
            let mut settings = doc(original);
            let added = add_hooks(&mut settings, COMMAND).unwrap();
            assert!(added.changed);
            assert!(!added.created.contains(&"hooks".to_string()));
            let had_stop = original.contains("\"Stop\"");
            assert_eq!(added.created.contains(&"hooks.Stop".to_string()), !had_stop);
            assert!(remove_hooks(&mut settings, Some(&added.created)));
            assert_eq!(Style::of(original).write(&settings).unwrap(), original);
        }
        let mut fresh = doc("{}");
        let added = add_hooks(&mut fresh, COMMAND).unwrap();
        assert_eq!(added.created.len(), HOOK_EVENTS.len() + 1);
        assert!(remove_hooks(&mut fresh, Some(&added.created)));
        assert_eq!(fresh, doc("{}"));
    }

    #[test]
    fn the_setup_is_on_off_or_outdated() {
        let mut settings = doc("{}");
        assert_eq!(hooks_setup(&settings, COMMAND), Setup::Off);
        add_hooks(&mut settings, COMMAND).unwrap();
        assert_eq!(hooks_setup(&settings, COMMAND), Setup::On);
        // Another copy of Pulso (moved or deleted): repair needed.
        assert_eq!(
            hooks_setup(&settings, "D:/Moved/pulso.exe --ai-hook"),
            Setup::Outdated
        );
        // An older version without the newer events.
        let mut older = settings.clone();
        if let Some(hooks) = older.get_mut("hooks") {
            hooks.remove("Interrupt");
            hooks.remove("PostToolUseFailure");
        }
        assert_eq!(hooks_setup(&older, COMMAND), Setup::Outdated);
        let updated = add_hooks(&mut older, COMMAND).unwrap();
        assert!(updated.changed);
        assert_eq!(hooks_setup(&older, COMMAND), Setup::On);
        // A Pulso entry under an event Pulso no longer uses is removed by the update.
        let mut extra = settings.clone();
        if let Some(hooks) = extra.get_mut("hooks") {
            let group = r#"[{"hooks":[{"type":"command","command":"pulso --ai-hook"}]}]"#;
            hooks.set("PreCompact", doc(group));
        }
        assert_eq!(hooks_setup(&extra, COMMAND), Setup::Outdated);
        assert!(add_hooks(&mut extra, COMMAND).unwrap().changed);
        assert_eq!(hooks_setup(&extra, COMMAND), Setup::On);
    }

    #[test]
    fn files_that_cannot_be_written_back_exactly_are_refused() {
        let dir = scratch_dir("fidelity");
        let path = dir.join(SETTINGS_FILE);
        let exe = Path::new("/opt/pulso/pulso");
        for text in [
            "{\"cleanupPeriodDays\": 1e3}",
            "{\"big\": 123456789012345678901234567890}",
            r#"{"name": "caf\u00e9"}"#,
            r#"{"url": "https:\/\/example.com"}"#,
            "{\"model\": \"opus\", \"model\": \"sonnet\"}",
            "{\"env\": {\"A\": \"1\", \"A\": \"2\"}}",
            "{\"ratio\": 1.50}",
        ] {
            fs::write(&path, text).unwrap();
            let result = turn_on_waiting(&dir, exe, &dir.join("data"), &Shell::Posix);
            assert!(
                matches!(result, Err(SettingsError::Fidelity(_))),
                "{text}: {result:?}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        // White space and layout differences are fine.
        let spaced = "{ \"model\" :\"opus\",\r\n\t\"list\": [1,2.5, \"a b\"] }";
        fs::write(&path, spaced).unwrap();
        assert!(turn_on_waiting(&dir, exe, &dir.join("data"), &Shell::Posix).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_original_and_the_latest_backup_are_kept() {
        let dir = scratch_dir("backups");
        let data = dir.join("data");
        let path = dir.join(SETTINGS_FILE);
        let exe = Path::new("/opt/pulso/pulso");
        fs::write(&path, "{\"model\": \"opus\"}\n").unwrap();
        assert!(turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap());
        let after_on = fs::read_to_string(&path).unwrap();
        assert!(turn_off_waiting(&dir, &data).unwrap());
        assert_eq!(
            fs::read_to_string(data.join(ORIGINAL_FILE)).unwrap(),
            "{\"model\": \"opus\"}\n"
        );
        assert_eq!(
            fs::read_to_string(data.join(BACKUP_FILE)).unwrap(),
            after_on
        );
        assert!(!data.join(CREATED_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_git_bash_nothing_is_written() {
        let dir = scratch_dir("no-git-bash");
        let path = dir.join(SETTINGS_FILE);
        fs::write(&path, "{}").unwrap();
        let result = turn_on_waiting(&dir, Path::new("C:/P/pulso.exe"), &dir, &Shell::NoGitBash);
        assert!(matches!(result, Err(SettingsError::NoGitBash)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
        assert!(
            SettingsError::NoGitBash
                .to_string()
                .contains("Git for Windows")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_compares_with_this_exe() {
        let dir = scratch_dir("status");
        let exe = Path::new("/opt/pulso/pulso");
        fs::write(dir.join(SETTINGS_FILE), "{}").unwrap();
        turn_on_waiting(&dir, exe, &dir.join("data"), &Shell::Posix).unwrap();
        let on = status(&dir, Some(exe)).unwrap();
        assert_eq!(on.waiting, Setup::On);
        let moved = status(&dir, Some(Path::new("/new/place/pulso"))).unwrap();
        assert_eq!(moved.waiting, Setup::Outdated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_wrapper_group_is_recognised() {
        assert!(is_pulso_command(
            "{ /opt/pulso --ai-hook || cat; }",
            HOOK_FLAG
        ));
        assert!(!is_pulso_command("{pulso --ai-hook", HOOK_FLAG));
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_is_refused() {
        let dir = scratch_dir("dangling");
        let link = dir.join(SETTINGS_FILE);
        std::os::unix::fs::symlink(dir.join("gone.json"), &link).unwrap();
        let result = turn_on_waiting(
            &dir,
            Path::new("/opt/pulso/pulso"),
            &dir.join("d"),
            &Shell::Posix,
        );
        assert!(matches!(result, Err(SettingsError::DanglingLink)));
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn turn_off_leaves_files_without_pulso_entries_alone() {
        let dir = scratch_dir("unused");
        let path = dir.join(SETTINGS_FILE);
        for text in [
            "{\"cleanupPeriodDays\": 1e3}",
            "{\"a\": 1, \"a\": 2}",
            "{\"hooks\": {\"Stop\": []}}",
        ] {
            fs::write(&path, text).unwrap();
            assert!(
                !turn_off_waiting(&dir, &dir.join("data")).unwrap(),
                "{text}"
            );
            assert!(!turn_off_all(&dir, &dir.join("data")).unwrap(), "{text}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        // Not JSON at all, but no Pulso flag in it either.
        fs::write(&path, "{ broken").unwrap();
        assert!(!turn_off_all(&dir, &dir.join("data")).unwrap());
        // With Pulso's flag in a broken file, Pulso cannot tell: it says so.
        fs::write(&path, "{ \"x\": \"pulso --ai-hook\", }").unwrap();
        assert!(turn_off_all(&dir, &dir.join("data")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_original_is_recorded_as_absent() {
        let dir = scratch_dir("absent");
        let data = dir.join("data");
        let exe = Path::new("/opt/pulso/pulso");
        assert!(turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(data.join(ORIGINAL_ABSENT_FILE).is_file());
        assert!(turn_off_waiting(&dir, &data).unwrap());
        assert!(turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(
            !data.join(ORIGINAL_FILE).exists(),
            "a later file that held Pulso's entries is not the original"
        );
        let names: Vec<String> = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|name| !name.contains(".tmp-")),
            "{names:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_record_belongs_to_one_settings_file() {
        let dir = scratch_dir("record");
        let data = dir.join("data");
        let exe = Path::new("/opt/pulso/pulso");
        let other = dir.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join(SETTINGS_FILE), "{\n  \"hooks\": {}\n}\n").unwrap();
        turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap();
        // The record names the file it is about: for another file (CLAUDE_CONFIG_DIR changed)
        // it is ignored.
        assert!(read_created(&data, &other.join(SETTINGS_FILE)).is_none());
        assert!(read_created(&data, &dir.join(SETTINGS_FILE)).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}

// -------------------------------------------------------------------------------------------
// The status line bridge (issue #19)
// -------------------------------------------------------------------------------------------

/// The flag of the status line bridge (`pulso --statusline`).
pub const STATUSLINE_FLAG: &str = "--statusline";

/// The bridge prints its input instead of its own line (it wraps the user's command).
pub const PASS_THROUGH_FLAG: &str = "--pass-through";

/// The user's own `statusLine`, kept in Pulso's data folder while Pulso's bridge wraps it.
pub const STATUSLINE_SAVED_FILE: &str = "claude-statusline.previous.json";

/// What comes between Pulso's program and the user's command in the wrapper.
const WRAP_MIDDLE: &str = " --statusline --pass-through || cat; } | (\n";

/// The `statusLine` command for Pulso's `program` (see [`program_text`]): `<program>
/// --statusline` alone, or, wrapping the user's `previous` command,
///
/// ```text
/// { <program> --statusline --pass-through || cat; } | (
/// <previous>
/// )
/// ```
///
/// The bridge hands its input on through the pipe, and if `pulso` is missing `cat` does, so
/// the user's line never goes blank. The closing parenthesis has a line of its own, so a
/// trailing `#` comment, `\` or heredoc in the user's command cannot swallow it.
pub fn statusline_command(program: &str, previous: Option<&str>) -> String {
    match previous {
        None => format!("{program} {STATUSLINE_FLAG}"),
        Some(previous) => format!("{{ {program}{WRAP_MIDDLE}{previous}\n)"),
    }
}

/// The user's command inside a Pulso status line wrapper, if `command` is exactly one.
pub fn wrapped_command(command: &str) -> Option<&str> {
    // Exactly `{ `, one program word (quoted or not), the middle, the command, `\n)`.
    let body = command.strip_prefix("{ ")?;
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    let (program, rest) = first_word(body);
    if !is_pulso_program(program) {
        return None;
    }
    rest.strip_prefix(WRAP_MIDDLE)?.strip_suffix("\n)")
}

/// Why the user's status line command cannot be wrapped, if it cannot. Pulso starts no process,
/// so it does not ask bash to parse the command (`bash -n`); it refuses by text what would break
/// inside the wrapper: a command that ends with `|`, `&&` or `||` (it would swallow the closing
/// parenthesis) or holds a heredoc (`<<`, whose end marker the wrapper could not follow). A
/// trailing `\` is fine: the closing parenthesis has a line of its own.
pub fn wrap_problem(command: &str) -> Option<&'static str> {
    let end = command.trim_end();
    if end.ends_with('|') || end.ends_with("&&") {
        return Some("your status line command ends with |, && or ||");
    }
    let heredoc = command.match_indices("<<").any(|(at, _)| {
        let after = &command[at + 2..];
        let before = &command[..at];
        !after.starts_with('<') && !before.ends_with('<')
    });
    heredoc.then_some("your status line command holds a heredoc (<<)")
}

/// True for exactly `<pulso program> --statusline`, nothing more.
fn is_plain_statusline(command: &str) -> bool {
    let (_, rest) = first_word(command);
    !command.trim_start().starts_with('{')
        && is_pulso_command(command, STATUSLINE_FLAG)
        && rest.trim() == STATUSLINE_FLAG
}

fn statusline_text(value: &Json) -> Option<&str> {
    value.get("command").and_then(Json::as_str)
}

fn is_pulso_statusline(value: &Json) -> bool {
    statusline_text(value).is_some_and(|command| is_pulso_command(command, STATUSLINE_FLAG))
}

/// True when `doc`'s `statusLine` runs Pulso's bridge.
pub fn has_statusline(doc: &Json) -> bool {
    doc.get("statusLine").is_some_and(is_pulso_statusline)
}

/// Pulso's status line compared with what `program` would write (without `program`, any Pulso
/// status line counts as on). A wrapper edited by hand counts as outdated.
pub fn statusline_setup(doc: &Json, program: Option<&str>) -> Setup {
    let Some(command) = doc
        .get("statusLine")
        .filter(|line| is_pulso_statusline(line))
        .and_then(statusline_text)
    else {
        return Setup::Off;
    };
    let Some(program) = program else {
        return Setup::On;
    };
    let wanted = match (wrapped_command(command), is_plain_statusline(command)) {
        (Some(inner), _) => statusline_command(program, Some(inner)),
        (None, true) => statusline_command(program, None),
        (None, false) => return Setup::Outdated,
    };
    match wanted == command {
        true => Setup::On,
        false => Setup::Outdated,
    }
}

fn edited_by_hand() -> SettingsError {
    shape("Pulso's status line command was changed by hand; put it back or remove it first")
}

/// Makes `doc`'s `statusLine` Pulso's bridge for `program`. A status line the user already
/// has is wrapped, not replaced: its command runs after Pulso's in the same pipe and its other
/// settings (`padding`, ...) stay. Returns whether `doc` changed and, when Pulso takes over a
/// status line, the user's previous value (`Json::Null` when there was none) to keep. A Pulso
/// command that is neither Pulso's wrapper nor exactly `<program> --statusline` (edited by
/// hand) is refused: Pulso never rewrites what it cannot read back.
pub fn add_statusline(
    doc: &mut Json,
    program: &str,
) -> Result<(bool, Option<Json>), SettingsError> {
    if doc.as_object().is_none() {
        return Err(shape("the file does not hold one JSON object"));
    }
    let Some(current) = doc.get("statusLine").cloned() else {
        let line = Json::Object(vec![
            ("type".to_string(), Json::string("command")),
            (
                "command".to_string(),
                Json::string(&statusline_command(program, None)),
            ),
        ]);
        doc.set("statusLine", line);
        return Ok((true, Some(Json::Null)));
    };
    let Some(command) = statusline_text(&current) else {
        return Err(shape("\"statusLine\" has no command"));
    };
    if current.get("type").and_then(Json::as_str) != Some("command") {
        return Err(shape("\"statusLine\" is not of type command"));
    }
    let mut line = current.clone();
    if is_pulso_statusline(&current) {
        let wanted = match (wrapped_command(command), is_plain_statusline(command)) {
            (Some(inner), _) => statusline_command(program, Some(inner)),
            (None, true) => statusline_command(program, None),
            (None, false) => return Err(edited_by_hand()),
        };
        if wanted == command {
            return Ok((false, None));
        }
        line.set("command", Json::string(&wanted));
        doc.set("statusLine", line);
        return Ok((true, None));
    }
    if let Some(why) = wrap_problem(command) {
        return Err(SettingsError::CannotWrap(why));
    }
    let wrapped = statusline_command(program, Some(command));
    line.set("command", Json::string(&wrapped));
    doc.set("statusLine", line);
    Ok((true, Some(current)))
}

/// What [`remove_statusline`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    /// The status line is not Pulso's: nothing changed.
    NotPulso,
    /// The user's command was taken out of Pulso's wrapper; the rest of the current
    /// `statusLine` (padding, ... the user changed meanwhile) stays.
    Unwrapped,
    /// Pulso's own status line was removed (there was none before).
    RemovedPlain,
    /// The saved copy of the user's status line was put back.
    RestoredSaved,
}

/// Puts the user's status line back. Pulso's wrapper is unwrapped in place. Pulso's plain
/// command is removed, or replaced by `saved` (what [`add_statusline`] returned) when that is an
/// object. A Pulso command edited by hand is replaced by `saved` when that is an object, and
/// refused otherwise. A status line that is not Pulso's is left alone.
pub fn remove_statusline(doc: &mut Json, saved: Option<&Json>) -> Result<Removed, SettingsError> {
    let Some(current) = doc
        .get("statusLine")
        .filter(|line| is_pulso_statusline(line))
    else {
        return Ok(Removed::NotPulso);
    };
    let command = statusline_text(current).unwrap_or_default().to_string();
    let saved_object = saved.filter(|saved| saved.as_object().is_some()).cloned();
    if let Some(inner) = wrapped_command(&command) {
        let mut line = current.clone();
        line.set("command", Json::string(inner));
        doc.set("statusLine", line);
        return Ok(Removed::Unwrapped);
    }
    match (is_plain_statusline(&command), saved_object) {
        (_, Some(saved)) => {
            doc.set("statusLine", saved);
            Ok(Removed::RestoredSaved)
        }
        (true, None) => {
            doc.remove("statusLine");
            Ok(Removed::RemovedPlain)
        }
        (false, None) => Err(edited_by_hand()),
    }
}

fn saved_statusline(data: &Path) -> Option<Json> {
    let text = fs::read_to_string(data.join(STATUSLINE_SAVED_FILE)).ok()?;
    json::parse_file(&text).ok()
}

/// "Turn on" usage limits: makes `exe --statusline` Claude Code's status line, wrapping the
/// user's own. The user's previous status line is kept in `data` before the settings change.
pub fn turn_on_usage(
    dir: &Path,
    exe: &Path,
    data: &Path,
    shell: &Shell,
) -> Result<bool, SettingsError> {
    turn_on_usage_at(&Place::native(dir, data, shell.clone()), exe)
}

/// [`turn_on_usage`] at `place`.
pub fn turn_on_usage_at(place: &Place, exe: &Path) -> Result<bool, SettingsError> {
    place.runnable()?;
    let program = place.program(exe)?;
    let path = place.settings();
    let data = place.data.as_path();
    edit(&path, Some(data), |doc| {
        let (changed, previous) = add_statusline(doc, &program)?;
        if let Some(previous) = previous {
            let text = Style::default()
                .write(&previous)
                .map_err(|error| SettingsError::Parse(error.to_string()))?;
            let saved = fs::create_dir_all(data).and_then(|()| {
                let file = data.join(STATUSLINE_SAVED_FILE);
                atomic::write_atomically(&file, text.as_bytes(), private().as_ref())
            });
            saved.map_err(SettingsError::Write)?;
        }
        Ok(changed)
    })
}

/// "Turn off" usage limits: puts the user's status line back (or removes Pulso's). The saved
/// copy is deleted only once it was used, or when it said there was no status line before.
pub fn turn_off_usage(dir: &Path, data: &Path) -> Result<bool, SettingsError> {
    let saved = saved_statusline(data);
    let path = dir.join(SETTINGS_FILE);
    // A file without Pulso's status line is not touched at all (and not checked further).
    let unused = match read_text(&path)? {
        None => true,
        Some(text) if !text.contains(STATUSLINE_FLAG) => true,
        Some(text) => !has_statusline(&parse(&text)?),
    };
    if unused {
        return Ok(false);
    }
    let mut outcome = Removed::NotPulso;
    let changed = edit(&path, Some(data), |doc| {
        outcome = remove_statusline(doc, saved.as_ref())?;
        Ok(outcome != Removed::NotPulso)
    })?;
    let used = outcome == Removed::RestoredSaved;
    let was_none = outcome == Removed::RemovedPlain && saved == Some(Json::Null);
    if used || was_none {
        let _ = fs::remove_file(data.join(STATUSLINE_SAVED_FILE));
    }
    Ok(changed)
}

#[cfg(test)]
mod statusline_tests {
    use super::*;

    const PROGRAM: &str = "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe";

    const WITH_STATUSLINE: &str = r#"{
  "model": "opus",
  "statusLine": {
    "type": "command",
    "command": "bash ~/.claude/statusline.sh",
    "padding": 0
  },
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "say done"
          }
        ]
      }
    ]
  },
  "futureSetting": true
}
"#;

    fn doc(text: &str) -> Json {
        json::parse_file(text).unwrap()
    }

    fn written(doc: &Json, like: &str) -> String {
        Style::of(like).write(doc).unwrap()
    }

    fn command_of(doc: &Json) -> String {
        statusline_text(doc.get("statusLine").unwrap())
            .unwrap()
            .to_string()
    }

    fn set_command(doc: &mut Json, command: &str) {
        let mut line = doc.get("statusLine").unwrap().clone();
        line.set("command", Json::string(command));
        doc.set("statusLine", line);
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!(
            "pulso-core-ai-statusline-settings-{}-{name}",
            std::process::id()
        );
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn commands_wrap_and_unwrap() {
        assert_eq!(
            statusline_command(PROGRAM, None),
            format!("{PROGRAM} --statusline")
        );
        let wrapped = statusline_command(PROGRAM, Some("bash ~/.claude/statusline.sh"));
        assert_eq!(
            wrapped,
            format!(
                "{{ {PROGRAM} --statusline --pass-through || cat; }} | (\nbash ~/.claude/statusline.sh\n)"
            )
        );
        assert!(is_pulso_command(&wrapped, STATUSLINE_FLAG));
        assert_eq!(
            wrapped_command(&wrapped),
            Some("bash ~/.claude/statusline.sh")
        );
        for previous in [
            "npx ccstatusline # mine",
            "a | b && (c)",
            "echo x \\",
            "cat <<EOF\nhi\nEOF",
            "x\n",
        ] {
            let command = statusline_command(PROGRAM, Some(previous));
            assert_eq!(wrapped_command(&command), Some(previous), "{previous:?}");
        }
        assert_eq!(wrapped_command(&statusline_command(PROGRAM, None)), None);
        assert_eq!(
            wrapped_command("{ bash x.sh --statusline --pass-through || cat; } | (\ny\n)"),
            None
        );
        assert!(is_plain_statusline(&statusline_command(
            "\"C:/A B/pulso.exe\"",
            None
        )));
        assert!(!is_plain_statusline(&format!(
            "{PROGRAM} --statusline | tail -1"
        )));
    }

    #[test]
    fn a_missing_status_line_is_added_and_removed() {
        let original = "{\n  \"model\": \"opus\"\n}\n";
        let mut settings = doc(original);
        let (changed, previous) = add_statusline(&mut settings, PROGRAM).unwrap();
        assert!(changed);
        assert_eq!(previous, Some(Json::Null));
        assert_eq!(command_of(&settings), format!("{PROGRAM} --statusline"));
        assert_eq!(statusline_setup(&settings, Some(PROGRAM)), Setup::On);
        assert_eq!(
            add_statusline(&mut settings, PROGRAM).unwrap(),
            (false, None)
        );
        let removed = remove_statusline(&mut settings, Some(&Json::Null)).unwrap();
        assert_eq!(removed, Removed::RemovedPlain);
        assert_eq!(written(&settings, original), original);
        assert_eq!(
            remove_statusline(&mut settings, None).unwrap(),
            Removed::NotPulso
        );
    }

    #[test]
    fn the_users_status_line_is_wrapped_and_unwrapped_in_place() {
        let mut settings = doc(WITH_STATUSLINE);
        let (changed, previous) = add_statusline(&mut settings, PROGRAM).unwrap();
        assert!(changed);
        let previous = previous.unwrap();
        assert_eq!(
            statusline_text(&previous),
            Some("bash ~/.claude/statusline.sh")
        );
        assert_eq!(
            add_statusline(&mut settings, PROGRAM).unwrap(),
            (false, None),
            "idempotent"
        );
        assert_eq!(statusline_setup(&settings, Some(PROGRAM)), Setup::On);
        assert_eq!(
            statusline_setup(&settings, Some("D:/Moved/pulso.exe")),
            Setup::Outdated
        );
        // Hooks and status line are independent.
        add_hooks(&mut settings, &format!("{PROGRAM} --ai-hook")).unwrap();
        assert!(remove_hooks(&mut settings, None));
        assert!(has_statusline(&settings));
        // Turned off: the user's command comes back, in the current object.
        let mut off = settings.clone();
        assert_eq!(
            remove_statusline(&mut off, Some(&previous)).unwrap(),
            Removed::Unwrapped
        );
        assert_eq!(written(&off, WITH_STATUSLINE), WITH_STATUSLINE);
        // Settings the user changed while wrapped stay.
        let mut changed_padding = settings.clone();
        if let Some(line) = changed_padding.get_mut("statusLine") {
            line.set("padding", Json::Number(2.into()));
            line.set("refreshInterval", Json::Number(5.into()));
        }
        remove_statusline(&mut changed_padding, Some(&previous)).unwrap();
        let line = changed_padding.get("statusLine").unwrap();
        assert_eq!(line.get("padding"), Some(&Json::Number(2.into())));
        assert_eq!(line.get("refreshInterval"), Some(&Json::Number(5.into())));
        assert_eq!(statusline_text(line), Some("bash ~/.claude/statusline.sh"));
    }

    #[test]
    fn a_wrapper_edited_by_hand_is_never_rewritten() {
        let mut settings = doc(WITH_STATUSLINE);
        let (_, previous) = add_statusline(&mut settings, PROGRAM).unwrap();
        let previous = previous.unwrap();
        for edited in [
            format!("{} | tail -1", command_of(&settings)),
            format!("{} 2>/dev/null", command_of(&settings)),
            format!("{PROGRAM} --statusline | (bash ~/.claude/statusline.sh)"),
        ] {
            let mut hand = settings.clone();
            set_command(&mut hand, &edited);
            let before = hand.clone();
            assert!(matches!(
                add_statusline(&mut hand, PROGRAM),
                Err(SettingsError::Shape(_))
            ));
            assert_eq!(hand, before, "turn on leaves it alone");
            assert_eq!(statusline_setup(&hand, Some(PROGRAM)), Setup::Outdated);
            // Turn off without the saved copy: refused, nothing deleted.
            let result = remove_statusline(&mut hand, None);
            assert!(matches!(result, Err(SettingsError::Shape(_))));
            assert_eq!(hand, before);
            let result = remove_statusline(&mut hand, Some(&Json::Null));
            assert!(matches!(result, Err(SettingsError::Shape(_))));
            // With the saved copy: put back.
            assert_eq!(
                remove_statusline(&mut hand, Some(&previous)).unwrap(),
                Removed::RestoredSaved
            );
            assert_eq!(written(&hand, WITH_STATUSLINE), WITH_STATUSLINE);
        }
    }

    #[test]
    fn a_moved_pulso_keeps_the_wrapped_command() {
        let mut settings = doc(WITH_STATUSLINE);
        add_statusline(&mut settings, "D:/Old/pulso.exe").unwrap();
        let (changed, previous) = add_statusline(&mut settings, PROGRAM).unwrap();
        assert!(changed);
        assert_eq!(previous, None, "the user's original stays the saved one");
        let command = command_of(&settings);
        assert!(command.starts_with(&format!("{{ {PROGRAM}")));
        assert_eq!(
            wrapped_command(&command),
            Some("bash ~/.claude/statusline.sh")
        );
    }

    #[test]
    fn a_status_line_that_is_not_pulsos_is_never_touched() {
        let mut settings = doc(WITH_STATUSLINE);
        assert_eq!(
            remove_statusline(&mut settings, None).unwrap(),
            Removed::NotPulso
        );
        assert_eq!(written(&settings, WITH_STATUSLINE), WITH_STATUSLINE);
        for odd in [
            r#"{"statusLine":"bash x.sh"}"#,
            r#"{"statusLine":{"type":"command"}}"#,
            r#"{"statusLine":{"type":"static","command":"x"}}"#,
        ] {
            let mut settings = doc(odd);
            let before = settings.clone();
            let result = add_statusline(&mut settings, PROGRAM);
            assert!(matches!(result, Err(SettingsError::Shape(_))), "{odd}");
            assert_eq!(settings, before);
        }
    }

    #[test]
    fn turning_usage_on_and_off_restores_the_file() {
        let dir = scratch_dir("file");
        let data = dir.join("data");
        let path = dir.join(SETTINGS_FILE);
        fs::write(&path, WITH_STATUSLINE).unwrap();
        let exe = Path::new(PROGRAM);
        assert!(turn_on_usage(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(data.join(STATUSLINE_SAVED_FILE).is_file());
        assert_eq!(status(&dir, Some(exe)).unwrap().usage, Setup::On);
        assert!(!turn_on_usage(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(turn_on_waiting(&dir, exe, &data, &Shell::Posix).unwrap());
        assert!(turn_off_all(&dir, &data).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), WITH_STATUSLINE);
        assert!(
            data.join(STATUSLINE_SAVED_FILE).is_file(),
            "unwrapped in place: copy not used"
        );
        let off = status(&dir, Some(exe)).unwrap();
        assert_eq!((off.waiting, off.usage), (Setup::Off, Setup::Off));
        let refused = turn_on_usage(&dir, exe, &data, &Shell::NoGitBash);
        assert!(matches!(refused, Err(SettingsError::NoGitBash)));
        assert_eq!(fs::read_to_string(&path).unwrap(), WITH_STATUSLINE);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_saved_copy_is_deleted_only_once_used_or_empty() {
        let dir = scratch_dir("saved");
        let data = dir.join("data");
        let path = dir.join(SETTINGS_FILE);
        let exe = Path::new(PROGRAM);
        // No status line before: the saved copy says so and goes with the turn-off.
        fs::write(&path, "{}\n").unwrap();
        turn_on_usage(&dir, exe, &data, &Shell::Posix).unwrap();
        assert!(turn_off_usage(&dir, &data).unwrap());
        assert!(!data.join(STATUSLINE_SAVED_FILE).exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}\n");
        // A wrapper edited by hand is restored from the copy, which is then deleted.
        fs::write(&path, WITH_STATUSLINE).unwrap();
        turn_on_usage(&dir, exe, &data, &Shell::Posix).unwrap();
        let mut settings = load(&path).unwrap();
        let edited = format!("{} | tail -1", command_of(&settings));
        set_command(&mut settings, &edited);
        fs::write(&path, Style::of(WITH_STATUSLINE).write(&settings).unwrap()).unwrap();
        assert!(turn_off_usage(&dir, &data).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), WITH_STATUSLINE);
        assert!(!data.join(STATUSLINE_SAVED_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_one_pulso_program_word_unwraps() {
        let wrapped = statusline_command(PROGRAM, Some("x"));
        assert_eq!(wrapped_command(&wrapped), Some("x"));
        let quoted = statusline_command("\"C:/A B/pulso.exe\"", Some("x"));
        assert_eq!(wrapped_command(&quoted), Some("x"));
        let prefixed = wrapped.replacen("{ ", "{ nice ", 1);
        assert_eq!(wrapped_command(&prefixed), None);
        let spaced = wrapped.replacen("{ ", "{  ", 1);
        assert_eq!(wrapped_command(&spaced), None);
        let doubled = wrapped.replacen(" --statusline", "  --statusline", 1);
        assert_eq!(wrapped_command(&doubled), None);
    }

    #[test]
    fn commands_that_break_inside_the_wrapper_are_not_wrapped() {
        for bad in ["ccstatusline |", "a &&", "a || ", "cat <<EOF\nhi\nEOF"] {
            assert!(wrap_problem(bad).is_some(), "{bad:?}");
            let text = format!(
                r#"{{"statusLine":{{"type":"command","command":{}}}}}"#,
                serde_json::to_string(bad).unwrap()
            );
            let mut settings = doc(&text);
            let before = settings.clone();
            let result = add_statusline(&mut settings, PROGRAM);
            assert!(
                matches!(result, Err(SettingsError::CannotWrap(_))),
                "{bad:?}"
            );
            assert_eq!(settings, before);
        }
        for fine in ["echo x \\", "cat <<< \"$x\"", "a | b", "ccstatusline"] {
            assert_eq!(wrap_problem(fine), None, "{fine:?}");
        }
    }

    #[test]
    fn this_exe_is_pulso_under_any_name() {
        let exe = std::env::current_exe().unwrap();
        let Ok(program) = program_text(&exe) else {
            return;
        };
        let command = format!("{program} --statusline");
        assert!(is_pulso_command(&command, STATUSLINE_FLAG));
        assert!(is_pulso_command(&format!("{program} --ai-hook"), HOOK_FLAG));
        assert!(!is_pulso_command("/opt/tools/other --ai-hook", HOOK_FLAG));
        // A renamed copy recognises its own status line instead of wrapping it again.
        let text = format!(
            r#"{{"statusLine":{{"type":"command","command":{}}}}}"#,
            serde_json::to_string(&command).unwrap()
        );
        let mut settings = doc(&text);
        assert_eq!(
            add_statusline(&mut settings, &program).unwrap(),
            (false, None)
        );
        let mut hooks = doc("{}");
        add_hooks(&mut hooks, &format!("{program} --ai-hook")).unwrap();
        assert!(has_hooks(&hooks));
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-claude-place-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ubuntu(dir: &Path, data: &Path, conf: wsl::Conf) -> Place {
        Place::wsl("Ubuntu", dir, data, conf)
    }

    #[test]
    fn a_distribution_names_pulso_by_its_linux_path() {
        let exe = Path::new(r"C:\Users\Ana Maria\AppData\Local\Programs\Pulso\pulso.exe");
        let place = ubuntu(Path::new("x"), Path::new("data"), wsl::Conf::default());
        let program = place.program(exe).unwrap();
        assert_eq!(
            program,
            "\"/mnt/c/Users/Ana Maria/AppData/Local/Programs/Pulso/pulso.exe\""
        );
        assert_eq!(
            hook_command_for(&program),
            format!("{program} --ai-hook >/dev/null 2>&1 || true")
        );
        assert!(is_pulso_command(&hook_command_for(&program), HOOK_FLAG));
        let moved = wsl::Conf {
            mount_root: "/".to_string(),
            interop: true,
        };
        let plain = Path::new(r"D:\Pulso\pulso.exe");
        let place = ubuntu(Path::new("x"), Path::new("data"), moved);
        assert_eq!(place.program(plain).unwrap(), "/d/Pulso/pulso.exe");
        let share = Path::new(r"\\server\share\pulso.exe");
        assert!(matches!(
            place.program(share),
            Err(SettingsError::Program(_))
        ));
        assert_eq!(place.label(), "Ubuntu (WSL)");
        assert_eq!(place.data, Path::new("data").join("wsl").join("Ubuntu"));
    }

    #[test]
    fn interop_off_or_no_git_bash_cannot_run_pulso() {
        let off = wsl::Conf {
            interop: false,
            ..wsl::Conf::default()
        };
        let place = ubuntu(Path::new("x"), Path::new("data"), off);
        assert!(matches!(place.runnable(), Err(SettingsError::NoInterop)));
        let native = Place::native(Path::new("x"), Path::new("data"), Shell::NoGitBash);
        assert!(matches!(native.runnable(), Err(SettingsError::NoGitBash)));
        assert!(
            Place::native(Path::new("x"), Path::new("d"), Shell::Posix)
                .runnable()
                .is_ok()
        );
    }

    #[test]
    fn entries_go_into_the_distribution_and_its_own_data_folder() {
        let root = scratch_dir("entries");
        let etc = root.join("wsl").join("Ubuntu").join("etc");
        fs::create_dir_all(&etc).unwrap();
        fs::write(
            etc.join("passwd"),
            "root:x:0:0:root:/root:/bin/bash\nana:x:1000:1000::/home/ana:/bin/bash\n",
        )
        .unwrap();
        let claude = root
            .join("wsl")
            .join("Ubuntu")
            .join("home")
            .join("ana")
            .join(".claude");
        fs::create_dir_all(&claude).unwrap();
        let original = "{\n  \"model\": \"opus\"\n}\n";
        fs::write(claude.join(SETTINGS_FILE), original).unwrap();
        let distros = [
            wsl::Distro {
                name: "Ubuntu".to_string(),
                default_uid: 1000,
            },
            wsl::Distro {
                name: "docker-desktop-data".to_string(),
                default_uid: 0,
            },
        ];
        let data = root.join("data");
        let (found, problems) = places(None, Shell::Posix, &data, &distros, &root.join("wsl"));
        assert_eq!(found.len(), 1);
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].contains("docker-desktop-data (WSL)"),
            "{}",
            problems[0]
        );
        let place = &found[0];
        assert!(place.found());
        assert_eq!(place.dir, claude);

        let exe = Path::new(r"C:\Pulso\pulso.exe");
        assert!(turn_on_waiting_at(place, exe).unwrap());
        let status = status_at(place, Some(exe)).unwrap();
        assert_eq!(status.waiting, Setup::On);
        let text = fs::read_to_string(place.settings()).unwrap();
        assert!(text.contains("/mnt/c/Pulso/pulso.exe --ai-hook"), "{text}");
        assert!(
            data.join("wsl")
                .join("Ubuntu")
                .join(ORIGINAL_FILE)
                .is_file()
        );
        assert!(
            !data.join(ORIGINAL_FILE).exists(),
            "this PC's backups are apart"
        );
        assert!(wsl::was_written(&data, "Ubuntu"));
        assert!(turn_off_waiting(&place.dir, &place.data).unwrap());
        assert_eq!(fs::read_to_string(place.settings()).unwrap(), original);

        let with_native = places(
            Some(&root),
            Shell::Posix,
            &data,
            &distros[..1],
            &root.join("wsl"),
        );
        assert_eq!(with_native.0.len(), 2);
        assert!(with_native.0[0].wsl.is_none());
        let _ = fs::remove_dir_all(&root);
    }
}

//! Pulso's entries in Claude Code's user settings (`~/.claude/settings.json`, or
//! `$CLAUDE_CONFIG_DIR/settings.json`).
//!
//! Rules, the same for every feature that needs an entry there:
//!
//! - The file is changed only when the user asks for it in the Pulso window ("Turn on").
//! - Pulso adds its own matcher groups next to the user's; it never edits, moves or removes an
//!   entry it did not write. An entry is Pulso's when its command runs a program named `pulso`
//!   or `pulso.exe` with Pulso's flag (`--ai-hook`).
//! - "Turn off" (and the uninstaller) removes only those entries, and the lists and the `hooks`
//!   object that become empty because of it.
//! - Everything else is kept: unknown keys, key order, indentation, line ends, the byte order
//!   mark ([`super::json`]). A file that is not valid JSON or has an unexpected shape is left
//!   unchanged and the window says why.
//! - The new text is written to a temporary file beside the real one and renamed over it (a
//!   symbolic link is followed, so a settings file kept elsewhere stays where it is). Just
//!   before that the file is read again; if Claude Code changed it meanwhile, Pulso starts over
//!   from the new content. The previous text is kept as a backup in Pulso's data folder.

use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use super::json::{self, Json, Style};
use crate::atomic;

/// Name of the settings file inside Claude Code's folder.
pub const SETTINGS_FILE: &str = "settings.json";

/// Name of the backup of the settings file (in Pulso's data folder).
pub const BACKUP_FILE: &str = "claude-settings.backup.json";

/// Largest settings file Pulso reads or edits.
pub const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

/// The flag of the hook command (`pulso --ai-hook`).
pub const HOOK_FLAG: &str = "--ai-hook";

/// Seconds Claude Code waits for the hook before it gives up (the hook needs milliseconds).
pub const HOOK_TIMEOUT_SECS: u64 = 10;

/// Notification types the hook is started for; the hook checks the type again.
pub const NOTIFICATION_MATCHER: &str =
    "permission_prompt|idle_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input";

/// The events Pulso's hook listens to, with the matcher of each group.
pub const HOOK_EVENTS: [(&str, Option<&str>); 6] = [
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Notification", Some(NOTIFICATION_MATCHER)),
    ("PostToolUse", None),
    ("Stop", None),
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
    /// The new file could not be written.
    Write(io::Error),
    /// The file kept changing while Pulso tried to save it.
    Busy,
    /// Pulso's own path cannot be put into a shell command safely.
    Program(String),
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
            Self::Write(error) => write!(f, "Claude Code's settings could not be saved ({error})"),
            Self::Busy => write!(f, "Claude Code's settings kept changing; try again"),
            Self::Program(what) => write!(
                f,
                "Pulso's location cannot be used in a Claude Code command ({what})"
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

/// The program part of a command that runs `exe`, for Git Bash (what Claude Code uses on
/// Windows) and POSIX shells: forward slashes, double quotes when the path has a space or any
/// other character outside `A-Z a-z 0-9 _ . / : -`. A path with a character that double
/// quotes do not neutralize (`"`, `$`, a backquote, `!`, a backslash left after conversion,
/// a control character) is refused.
pub fn program_text(exe: &Path) -> Result<String, SettingsError> {
    let raw = exe.to_string_lossy();
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let text = raw.replace('\\', "/");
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

/// The hook command for `exe`: `<program> --ai-hook`.
pub fn hook_command(exe: &Path) -> Result<String, SettingsError> {
    Ok(format!("{} {HOOK_FLAG}", program_text(exe)?))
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

/// True when `command` runs a program named `pulso` or `pulso.exe` (any folder, any case)
/// whose first argument is `flag`.
pub fn is_pulso_command(command: &str, flag: &str) -> bool {
    let (program, rest) = first_word(command);
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.to_ascii_lowercase();
    let is_pulso = name == "pulso" || name == "pulso.exe";
    is_pulso && rest.split_whitespace().next() == Some(flag)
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

/// Adds Pulso's hook groups for `command` to `doc`. Groups already there with exactly this
/// command are kept as they are (so turning on twice changes nothing); Pulso handlers with
/// another command (an older install) are replaced. True when `doc` changed.
pub fn add_hooks(doc: &mut Json, command: &str) -> Result<bool, SettingsError> {
    if doc.as_object().is_none() {
        return Err(shape("the file does not hold one JSON object"));
    }
    match doc.get("hooks") {
        None => doc.set("hooks", Json::object()),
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
    let mut changed = false;
    for (event, matcher) in HOOK_EVENTS {
        let wanted = pulso_group(command, matcher);
        if hooks.get(event).is_none() {
            hooks.set(event, Json::Array(Vec::new()));
        }
        let Some(groups) = hooks.get_mut(event).and_then(Json::as_array_mut) else {
            continue;
        };
        if groups.contains(&wanted) {
            continue;
        }
        remove_from_groups(groups, HOOK_FLAG);
        groups.push(wanted);
        changed = true;
    }
    Ok(changed)
}

/// Removes every Pulso hook handler from `doc`, with the groups, event lists and `hooks`
/// object that become empty because of it. True when `doc` changed.
pub fn remove_hooks(doc: &mut Json) -> bool {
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
            if list.is_empty() {
                emptied.push(event.clone());
            }
        }
    }
    events.retain(|(event, groups)| {
        let empty = groups.as_array().is_some_and(Vec::is_empty);
        !(empty && emptied.contains(event))
    });
    if changed && events.is_empty() {
        doc.remove("hooks");
    }
    changed
}

/// True when `doc` holds at least one Pulso hook handler.
pub fn has_hooks(doc: &Json) -> bool {
    let Some(events) = doc.get("hooks").and_then(Json::as_object) else {
        return false;
    };
    let groups = events.iter().filter_map(|(_, groups)| groups.as_array());
    let handlers = groups
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(Json::as_array))
        .flatten();
    handlers
        .into_iter()
        .any(|handler| is_pulso_handler(handler, HOOK_FLAG))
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

/// The file to write: the target of a symbolic link, else `path` itself.
fn write_target(path: &Path) -> PathBuf {
    let is_link = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    match is_link {
        true => fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        false => path.to_path_buf(),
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
    let target = write_target(path);
    for _ in 0..ATTEMPTS {
        let original = read_text(&target)?;
        let (mut doc, style) = match &original {
            Some(text) => (parse(text)?, Style::of(text)),
            None => (Json::object(), Style::default()),
        };
        if !change(&mut doc)? {
            return Ok(false);
        }
        let text = style
            .write(&doc)
            .map_err(|error| SettingsError::Parse(error.to_string()))?;
        if let (Some(folder), Some(previous)) = (backup, &original) {
            let saved = fs::create_dir_all(folder).and_then(|()| {
                atomic::write_atomically(&folder.join(BACKUP_FILE), previous.as_bytes(), None)
            });
            saved.map_err(SettingsError::Write)?;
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
    /// Pulso's hook is in the settings ("Show when Claude Code is waiting" is on).
    pub waiting: bool,
}

/// Reads the status from Claude Code's folder `dir`.
pub fn status(dir: &Path) -> Result<Status, SettingsError> {
    if !dir.is_dir() {
        return Ok(Status::default());
    }
    let doc = load(&dir.join(SETTINGS_FILE))?;
    Ok(Status {
        found: true,
        waiting: has_hooks(&doc),
    })
}

/// "Turn on": adds the hook that runs `exe --ai-hook`. True when the file changed.
pub fn turn_on_waiting(dir: &Path, exe: &Path, backup: &Path) -> Result<bool, SettingsError> {
    let command = hook_command(exe)?;
    let path = dir.join(SETTINGS_FILE);
    edit(&path, Some(backup), |doc| add_hooks(doc, &command))
}

/// "Turn off": removes Pulso's hook entries only. True when the file changed.
pub fn turn_off_waiting(dir: &Path, backup: &Path) -> Result<bool, SettingsError> {
    let path = dir.join(SETTINGS_FILE);
    edit(&path, Some(backup), |doc| Ok(remove_hooks(doc)))
}

/// Removes everything Pulso added to Claude Code's settings (the uninstaller). A missing
/// folder or file is not an error.
pub fn turn_off_all(dir: &Path, backup: &Path) -> Result<bool, SettingsError> {
    if !dir.is_dir() {
        return Ok(false);
    }
    turn_off_waiting(dir, backup)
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
        let plain = Path::new(r"C:\Users\me\AppData\Local\Programs\Pulso\pulso.exe");
        assert_eq!(
            program_text(plain).unwrap(),
            "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe"
        );
        let spaced = Path::new(r"C:\Users\Ana Maria\AppData\Local\Programs\Pulso\pulso.exe");
        assert_eq!(
            program_text(spaced).unwrap(),
            "\"C:/Users/Ana Maria/AppData/Local/Programs/Pulso/pulso.exe\""
        );
        let verbatim = Path::new(r"\\?\C:\Users\joão\pulso.exe");
        assert_eq!(
            program_text(verbatim).unwrap(),
            "\"C:/Users/joão/pulso.exe\""
        );
        let mac = Path::new("/Applications/Pulso.app/Contents/MacOS/pulso");
        assert_eq!(
            program_text(mac).unwrap(),
            "/Applications/Pulso.app/Contents/MacOS/pulso"
        );
        for bad in [
            r"C:\Users\a$b\pulso.exe",
            "C:/x\"y/pulso.exe",
            "C:/a`b/pulso.exe",
            "C:/a!b/pulso.exe",
            "C:/a\nb/pulso.exe",
            "",
        ] {
            assert!(program_text(Path::new(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(
            hook_command(plain).unwrap(),
            "C:/Users/me/AppData/Local/Programs/Pulso/pulso.exe --ai-hook"
        );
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
        assert!(add_hooks(&mut settings, COMMAND).unwrap());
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
                "Stop",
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
        assert!(add_hooks(&mut settings, COMMAND).unwrap());
        let once = settings.clone();
        assert!(!add_hooks(&mut settings, COMMAND).unwrap());
        assert_eq!(settings, once);
    }

    #[test]
    fn an_older_pulso_entry_is_replaced_not_doubled() {
        let mut settings = doc(USER_SETTINGS);
        add_hooks(&mut settings, "D:/Old/pulso.exe --ai-hook").unwrap();
        assert!(add_hooks(&mut settings, COMMAND).unwrap());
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
            assert!(add_hooks(&mut settings, COMMAND).unwrap());
            assert!(remove_hooks(&mut settings));
            assert_eq!(written(&settings, original), original, "{original:?}");
            assert!(
                !remove_hooks(&mut settings),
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
        assert!(remove_hooks(&mut settings));
        assert!(!has_hooks(&settings));
        let expected = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}],"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"guard.sh"}]}]}}"#;
        assert_eq!(serde_json::to_string(&settings).unwrap(), expected);
        // Lists the user left empty stay.
        let empty = r#"{"hooks":{"Stop":[],"SessionEnd":[{"hooks":[{"type":"command","command":"pulso.exe --ai-hook"}]}]}}"#;
        let mut settings = doc(empty);
        assert!(remove_hooks(&mut settings));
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
        assert!(!remove_hooks(&mut array));
        // Strange shapes the hook does not need are left alone by turn-off.
        let mut odd = doc(r#"{"hooks":{"Stop":"x","SessionEnd":[{"matcher":"x"},7]}}"#);
        assert!(!remove_hooks(&mut odd));
        assert!(!has_hooks(&odd));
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
            status(&claude).unwrap(),
            Status {
                found: true,
                waiting: false
            }
        );
        assert!(turn_on_waiting(&claude, exe, &data).unwrap());
        assert_eq!(
            status(&claude).unwrap(),
            Status {
                found: true,
                waiting: true
            }
        );
        assert_eq!(
            fs::read_to_string(data.join(BACKUP_FILE)).unwrap(),
            USER_SETTINGS
        );
        assert!(!turn_on_waiting(&claude, exe, &data).unwrap(), "already on");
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
        assert!(turn_on_waiting(&dir, exe, &data).unwrap());
        assert!(has_hooks(&load(&dir.join(SETTINGS_FILE)).unwrap()));
        assert!(turn_off_waiting(&dir, &data).unwrap());
        assert_eq!(fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(), "{}\n");
        let gone = dir.join("no-claude-here");
        assert_eq!(status(&gone).unwrap(), Status::default());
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
            let result = turn_on_waiting(&dir, exe, &data);
            match json_error {
                true => assert!(matches!(result, Err(SettingsError::Parse(_))), "{text}"),
                false => assert!(matches!(result, Err(SettingsError::Shape(_))), "{text}"),
            }
            assert!(status(&dir).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        fs::write(&path, [0xff, 0xfe, b'{', b'}']).unwrap();
        assert!(matches!(
            turn_on_waiting(&dir, exe, &data),
            Err(SettingsError::Parse(_))
        ));
        let large = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_SETTINGS_BYTES as usize));
        fs::write(&path, &large).unwrap();
        assert!(matches!(
            turn_on_waiting(&dir, exe, &data),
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
            add_hooks(doc, COMMAND)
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
            add_hooks(doc, "pulso --ai-hook")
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
        assert!(turn_on_waiting(&dir, Path::new("/opt/pulso/pulso"), &dir.join("data")).unwrap());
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

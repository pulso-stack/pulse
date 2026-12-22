//! Claude Code inside WSL: a Linux distribution on this Windows PC has its own
//! `~/.claude/settings.json`, and Claude Code started there reads that file, not the Windows one.
//!
//! Pulso reaches a distribution's files through `\\wsl$\<name>` and writes the same entries
//! there as on Windows ([`super::claude`]), with `pulso.exe` named by its Linux path
//! (`/mnt/c/...`). Claude Code in the distribution runs the entries with bash, which starts the
//! Windows program through WSL's interop; the program sees the Windows environment, so it
//! records to the same AI folder as on Windows.
//!
//! - The window and "Turn on" look only at running distributions: opening a distribution's
//!   files starts it, and Pulso must not start a Linux system because its window is open.
//!   `pulso_install` reads which ones exist and their default user from the registry, and
//!   which ones run from `wsl.exe --list --running --quiet` ([`parse_list`]). "Turn off" and
//!   the uninstaller open the distributions Pulso wrote into ([`was_written`]), running or not.
//! - The folder is `.claude` in the home folder of the distribution's default user, read from
//!   its `/etc/passwd`. A `CLAUDE_CONFIG_DIR` set inside the distribution is not visible from
//!   Windows and is not followed.
//! - `/etc/wsl.conf` may move the Windows drives (`[automount] root`) or turn interop off
//!   (`[interop] enabled = false`): Pulso uses that root, and with interop off writes nothing,
//!   because Claude Code there could not start Pulso.
//! - The backups and records of a distribution are kept apart, in `wsl\<name>` inside Pulso's
//!   data folder ([`data_dir`]).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Where Windows shows the files of the running distributions.
pub const UNC_ROOT: &str = r"\\wsl$";

/// Folder inside Pulso's data folder for the backups and records of each distribution.
pub const DATA_FOLDER: &str = "wsl";

/// Longest file Pulso reads from a distribution (`/etc/passwd`, `/etc/wsl.conf`).
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Longest distribution name accepted.
const MAX_NAME_LEN: usize = 64;

/// Mount root of the Windows drives when `/etc/wsl.conf` does not set one.
pub const DEFAULT_MOUNT_ROOT: &str = "/mnt/";

/// A distribution registered for this Windows user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distro {
    /// Its name, as `wsl.exe` shows it.
    pub name: String,
    /// The user that `wsl` starts as (0 is root).
    pub default_uid: u32,
}

/// A single path component for both the WSL share and the local backup folder. Windows
/// normalizes trailing dots and treats device names specially even with an extension.
pub fn is_valid_name(name: &str) -> bool {
    let chars_ok = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    chars_ok && !name.is_empty() && name.len() <= MAX_NAME_LEN && safe_component(name)
}

fn safe_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.ends_with(['.', ' '])
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
}

/// The names in the output of `wsl.exe --list --quiet`: UTF-16 (older `wsl.exe`) or UTF-8 (with
/// `WSL_UTF8=1`), one per line. Lines that are not a valid name (a message such as "There are
/// no running distributions.") are skipped.
pub fn parse_list(output: &[u8]) -> Vec<String> {
    let utf16 = output.len() >= 2 && output.iter().skip(1).step_by(2).any(|byte| *byte == 0);
    let text = match utf16 {
        true => {
            let (pairs, _) = output.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            String::from_utf16_lossy(&units)
        }
        false => String::from_utf8_lossy(output).into_owned(),
    };
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        let name = line.trim().trim_start_matches('\u{feff}').trim();
        if is_valid_name(name) && !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// The folders of an absolute Linux path, or `None` when it is relative or holds `.`, `..` or
/// a character that Windows cannot show in a file name (`\ : * ? " < > |`, control characters).
pub fn linux_components(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    let mut parts = Vec::new();
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        let bad_char = part
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'));
        if bad_char || !safe_component(part) {
            return None;
        }
        parts.push(part);
    }
    Some(parts)
}

/// The home folder of `uid` in the text of `/etc/passwd`, when it is a safe absolute path.
pub fn home_of(passwd: &str, uid: u32) -> Option<&str> {
    find_home(passwd, |_, id| id == uid)
}

fn find_home(passwd: &str, matches: impl Fn(&str, u32) -> bool) -> Option<&str> {
    let home = passwd.lines().find_map(|line| {
        let mut fields = line.splitn(7, ':');
        let name = fields.next()?;
        let uid = fields.nth(1)?.trim().parse().ok()?;
        let home = fields.nth(2)?;
        fields.next()?;
        matches(name, uid).then_some(home)
    })?;
    linux_components(home).map(|_| home)
}

/// What Pulso needs from a distribution's `/etc/wsl.conf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conf {
    /// Where the Windows drives are mounted, ending with `/` (`/mnt/` by default).
    pub mount_root: String,
    /// Windows programs can be started from the distribution (on by default).
    pub interop: bool,
}

impl Default for Conf {
    fn default() -> Self {
        Self {
            mount_root: DEFAULT_MOUNT_ROOT.to_string(),
            interop: true,
        }
    }
}

/// Reads `[automount] root` and `[interop] enabled` from the text of `/etc/wsl.conf` (an INI
/// file: `#` and `;` start a comment, a value may be quoted). A value Pulso cannot use keeps
/// the default.
pub fn parse_conf(text: &str) -> Conf {
    distribution_settings(text).0
}

/// An imported distribution may select its default user in wsl.conf instead of the registry.
fn distribution_settings(text: &str) -> (Conf, Option<&str>) {
    let mut conf = Conf::default();
    let mut user = None;
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.split(']').next())
        {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.split(['#', ';']).next().unwrap_or("").trim();
        let value = value.trim_matches(|c| c == '"' || c == '\'').trim();
        match (section.as_str(), key.as_str()) {
            ("user", "default") if !value.is_empty() => user = Some(value),
            ("automount", "root") => {
                if linux_components(value).is_some() {
                    let trimmed = value.trim_end_matches('/');
                    conf.mount_root = format!("{trimmed}/");
                }
            }
            ("interop", "enabled") => match value.to_ascii_lowercase().as_str() {
                "true" => conf.interop = true,
                "false" => conf.interop = false,
                _ => {}
            },
            _ => {}
        }
    }
    (conf, user)
}

/// The Linux path of the Windows file `exe` (`C:\Users\me\pulso.exe` becomes
/// `/mnt/c/Users/me/pulso.exe`), or `None` when `exe` is not on a drive letter.
pub fn linux_path(exe: &Path, mount_root: &str) -> Option<String> {
    let raw = exe.to_string_lossy();
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut chars = raw.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str().strip_prefix(':')?;
    if !rest.starts_with(['\\', '/']) {
        return None;
    }
    let rest = rest.replace('\\', "/");
    let root = mount_root.trim_end_matches('/');
    Some(format!("{root}/{}{rest}", drive.to_ascii_lowercase()))
}

/// Pulso's folder for the backups and records of the distribution `name`.
pub fn data_dir(data: &Path, name: &str) -> PathBuf {
    data.join(DATA_FOLDER).join(name)
}

/// True when Pulso wrote into the distribution's settings before (its folder in Pulso's data
/// folder exists).
pub fn was_written(data: &Path, name: &str) -> bool {
    data_dir(data, name).is_dir()
}

/// Reads a small text file of a distribution; `None` when it is missing, too large or not UTF-8.
fn read_small(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Where Claude Code keeps its settings in `distro`, seen from Windows under `root` (normally
/// [`UNC_ROOT`]): `.claude` in the default user's home folder, and the distribution's
/// `/etc/wsl.conf`. Opening these files starts a distribution that is not running.
pub fn locate(root: &Path, distro: &Distro) -> Result<(PathBuf, Conf), String> {
    user_home(root, distro).map(|(dir, conf)| (dir.join(".claude"), conf))
}

/// The default user's home and drive configuration in this distribution.
pub fn user_home(root: &Path, distro: &Distro) -> Result<(PathBuf, Conf), String> {
    if !is_valid_name(&distro.name) {
        return Err("the distribution's name cannot be used as a folder name".to_string());
    }
    let base = root.join(&distro.name);
    let passwd = read_small(&base.join("etc").join("passwd"))
        .ok_or_else(|| "its /etc/passwd could not be read".to_string())?;
    let text = read_small(&base.join("etc").join("wsl.conf")).unwrap_or_default();
    let (conf, user) = distribution_settings(&text);
    let home = match user {
        Some(user) => find_home(&passwd, |name, _| name == user)
            .ok_or_else(|| "the default user in /etc/wsl.conf was not found".to_string())?,
        None => home_of(&passwd, distro.default_uid).ok_or_else(|| {
            format!(
                "the home folder of its default user (uid {}) was not found",
                distro.default_uid
            )
        })?,
    };
    let mut dir = base;
    for part in linux_components(home).unwrap_or_default() {
        dir.push(part);
    }
    Ok((dir, conf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_single_safe_path_components() {
        for good in [
            "Ubuntu",
            "Ubuntu-24.04",
            "Debian",
            "my_distro.2",
            "kali-linux",
        ] {
            assert!(is_valid_name(good), "{good}");
        }
        let long = "a".repeat(MAX_NAME_LEN + 1);
        for bad in [
            "",
            ".",
            "..",
            "Ubuntu.",
            "NUL",
            "com1.data",
            "a/b",
            r"a\b",
            "a b",
            "Ubuntu:1",
            "dé",
            long.as_str(),
        ] {
            assert!(!is_valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_list_is_read_in_utf16_and_utf8() {
        let text = "Ubuntu\r\nDebian\r\n";
        let utf16: Vec<u8> = "\u{feff}Ubuntu\r\nDebian\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse_list(&utf16), ["Ubuntu", "Debian"]);
        assert_eq!(parse_list(text.as_bytes()), ["Ubuntu", "Debian"]);
        assert_eq!(parse_list(b"Ubuntu\nUbuntu\n"), ["Ubuntu"]);
        assert!(parse_list(b"There are no running distributions.\r\n").is_empty());
        assert!(parse_list(b"").is_empty());
    }

    #[test]
    fn the_home_comes_from_the_default_users_line() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                      daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\n\
                      ana:x:1000:1000:Ana,,,:/home/ana:/bin/bash\n";
        assert_eq!(home_of(passwd, 1000), Some("/home/ana"));
        assert_eq!(home_of(passwd, 0), Some("/root"));
        assert_eq!(home_of(passwd, 1001), None);
        assert_eq!(home_of("bad:x:7:7::../etc:/bin/sh\n", 7), None);
        assert_eq!(home_of("rel:x:7:7::home/rel:/bin/sh\n", 7), None);
        assert_eq!(home_of("short:x:7\n", 7), None);
        assert_eq!(
            home_of("\n# comment\nbroken:x:7\nana:x:7:7::/home/ana:/bin/sh", 7),
            Some("/home/ana")
        );
    }

    #[test]
    fn linux_paths_are_split_safely() {
        assert_eq!(linux_components("/home/ana"), Some(vec!["home", "ana"]));
        assert_eq!(linux_components("//home//ana/"), Some(vec!["home", "ana"]));
        assert_eq!(linux_components("/"), Some(vec![]));
        for bad in [
            "home/ana",
            "/home/../etc",
            "/home/.. /etc",
            "/home/./ana",
            "/home/a:b",
            "/home/a\\b",
        ] {
            assert_eq!(linux_components(bad), None, "{bad}");
        }
    }

    #[test]
    fn wsl_conf_moves_the_drives_and_turns_interop_off() {
        assert_eq!(parse_conf(""), Conf::default());
        let conf = parse_conf(
            "# comment\n[boot]\nsystemd=true\n\n[automount]\nroot = /windows # drives\n\n[interop]\nenabled = False\nappendWindowsPath=false\n",
        );
        assert_eq!(conf.mount_root, "/windows/");
        assert!(!conf.interop);
        let quoted = parse_conf("[Automount]\nRoot=\"/\"\n[interop]\nenabled=true\n");
        assert_eq!(quoted.mount_root, "/");
        assert!(quoted.interop);
        // Values that cannot be used keep the default; keys of other sections do not count.
        let odd =
            parse_conf("[automount]\nroot=relative/path\n[interop]\nenabled=maybe\n[x]\nroot=/y\n");
        assert_eq!(odd, Conf::default());
        let other = parse_conf("[network]\nenabled=false\n");
        assert!(other.interop);
    }

    #[test]
    fn windows_paths_become_linux_paths() {
        let exe = Path::new(r"C:\Users\Ana Maria\AppData\Local\Programs\Pulso\pulso.exe");
        assert_eq!(
            linux_path(exe, "/mnt/").as_deref(),
            Some("/mnt/c/Users/Ana Maria/AppData/Local/Programs/Pulso/pulso.exe")
        );
        assert_eq!(
            linux_path(Path::new(r"\\?\D:\Pulso\pulso.exe"), "/").as_deref(),
            Some("/d/Pulso/pulso.exe")
        );
        assert_eq!(
            linux_path(Path::new("E:/x/pulso.exe"), "/windows/").as_deref(),
            Some("/windows/e/x/pulso.exe")
        );
        for bad in [
            r"\\server\share\pulso.exe",
            "pulso.exe",
            "C:pulso.exe",
            "/usr/bin/pulso",
        ] {
            assert_eq!(linux_path(Path::new(bad), "/mnt/"), None, "{bad}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-wsl-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_distribution_is_located_by_its_files() {
        let root = scratch("locate");
        let etc = root.join("Ubuntu").join("etc");
        fs::create_dir_all(&etc).unwrap();
        fs::write(
            etc.join("passwd"),
            "root:x:0:0:root:/root:/bin/bash\nana:x:1000:1000::/home/ana:/bin/bash\n",
        )
        .unwrap();
        let ubuntu = Distro {
            name: "Ubuntu".to_string(),
            default_uid: 1000,
        };
        let (dir, conf) = locate(&root, &ubuntu).unwrap();
        let expected = root.join("Ubuntu").join("home").join("ana").join(".claude");
        assert_eq!(dir, expected);
        assert_eq!(conf, Conf::default());

        fs::write(etc.join("wsl.conf"), "[interop]\nenabled=false\n").unwrap();
        let root_user = Distro {
            default_uid: 0,
            ..ubuntu.clone()
        };
        let (dir, conf) = locate(&root, &root_user).unwrap();
        assert_eq!(dir, root.join("Ubuntu").join("root").join(".claude"));
        assert!(!conf.interop);

        let nobody = Distro {
            default_uid: 4242,
            ..ubuntu.clone()
        };
        assert!(locate(&root, &nobody).unwrap_err().contains("uid 4242"));
        fs::write(etc.join("wsl.conf"), "[user]\ndefault=ana\n").unwrap();
        assert_eq!(locate(&root, &root_user).unwrap().0, expected);
        fs::write(etc.join("wsl.conf"), "[user]\ndefault=unknown\n").unwrap();
        assert!(locate(&root, &root_user).is_err());
        let missing = Distro {
            name: "Debian".to_string(),
            default_uid: 1000,
        };
        assert!(locate(&root, &missing).unwrap_err().contains("/etc/passwd"));
        let unsafe_name = Distro {
            name: "..".to_string(),
            default_uid: 0,
        };
        assert!(locate(&root, &unsafe_name).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_distributions_data_folder_marks_that_pulso_wrote_there() {
        let data = scratch("data");
        assert!(!was_written(&data, "Ubuntu"));
        fs::create_dir_all(data_dir(&data, "Ubuntu")).unwrap();
        assert!(was_written(&data, "Ubuntu"));
        assert_eq!(data_dir(&data, "Ubuntu"), data.join("wsl").join("Ubuntu"));
        let _ = fs::remove_dir_all(&data);
    }
}

//! Which shell runs Pulso's Claude Code entries.
//!
//! Claude Code runs hook commands and the status line command with bash: on Windows with Git
//! Bash (from Git for Windows), and with PowerShell when Git Bash is not installed. Pulso
//! supports bash only. Under Git Bash a GUI-subsystem `pulso.exe` gets the piped standard input
//! and is waited for like any program, and every command form Pulso writes (a quoted path, the
//! `{ ...; } | (...)` wrapper of the status line) is plain POSIX shell. Under PowerShell a
//! quoted path followed by arguments is a parse error, PowerShell does not wait for a
//! GUI-subsystem program whose output it does not capture, and its pipes re-encode text, so
//! instead of writing entries that may silently fail Pulso refuses to turn them on and says
//! why. Pulso does not write the hooks' `shell` field: with Git Bash installed, bash is Claude
//! Code's default anyway, and versions that predate the field might reject the entry. Exec-form
//! hooks (`args`) are not used either: a version that ignores `args` would start `pulso.exe`
//! with no flag, which opens the app.
//!
//! Claude Code finds Git Bash through `CLAUDE_CODE_GIT_BASH_PATH` (a file named `bash.exe`,
//! `sh.exe`, `bash` or `sh`), or from the Git for Windows installation; [`find_git_bash`] looks
//! in the same places.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The shell situation on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shell {
    /// macOS or Linux: Claude Code uses bash or the user's POSIX shell.
    Posix,
    /// Windows with Git Bash at this path.
    GitBash(PathBuf),
    /// Windows without Git Bash: Claude Code would use PowerShell.
    NoGitBash,
}

impl Shell {
    /// True when Pulso's entries can run.
    pub fn is_supported(&self) -> bool {
        !matches!(self, Self::NoGitBash)
    }
}

/// The shell situation of this computer, from the process environment.
pub fn detect() -> Shell {
    if !cfg!(windows) {
        return Shell::Posix;
    }
    match find_git_bash(&|name| std::env::var_os(name)) {
        Some(bash) => Shell::GitBash(bash),
        None => Shell::NoGitBash,
    }
}

fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// Git Bash of a Git for Windows installation whose root is `root`.
fn bash_of_root(root: &Path) -> Option<PathBuf> {
    let bash = root.join("bin").join("bash.exe");
    is_file(&bash).then_some(bash)
}

/// Finds Git Bash with `var` as the environment: `CLAUDE_CODE_GIT_BASH_PATH`, then the Git for
/// Windows installation of a `git.exe` on `PATH` (`<root>\cmd`, `<root>\bin` or
/// `<root>\mingw64\bin`), then the usual install folders. A `bash.exe` found on `PATH` alone is
/// not used: on Windows it is often WSL's, which Claude Code does not use.
pub fn find_git_bash(var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(path) = var("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let name = name.to_ascii_lowercase();
        let named = matches!(name.as_str(), "bash.exe" | "sh.exe" | "bash" | "sh");
        if named && is_file(&path) {
            return Some(path);
        }
    }
    if let Some(path) = var("PATH") {
        for dir in std::env::split_paths(&path) {
            if !is_file(&dir.join("git.exe")) {
                continue;
            }
            let roots = [dir.parent(), dir.parent().and_then(Path::parent)];
            if let Some(bash) = roots.into_iter().flatten().find_map(bash_of_root) {
                return Some(bash);
            }
        }
    }
    let program_folders = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"];
    let installed = program_folders
        .iter()
        .filter_map(|name| var(name).map(|dir| PathBuf::from(dir).join("Git")));
    let per_user = var("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs").join("Git"));
    installed
        .chain(per_user)
        .find_map(|root| bash_of_root(&root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-ai-shell-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    fn find(vars: &[(&str, OsString)]) -> Option<PathBuf> {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        find_git_bash(&|name| map.get(name).cloned())
    }

    #[test]
    fn the_variable_of_claude_code_wins() {
        let dir = scratch_dir("variable");
        let bash = dir.join("custom").join("bash.exe");
        touch(&bash);
        let found = find(&[("CLAUDE_CODE_GIT_BASH_PATH", bash.clone().into_os_string())]);
        assert_eq!(found, Some(bash));
        let missing = dir.join("nothing.exe").into_os_string();
        assert_eq!(find(&[("CLAUDE_CODE_GIT_BASH_PATH", missing)]), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_on_the_path_leads_to_its_bash() {
        let dir = scratch_dir("path");
        let root = dir.join("Git");
        let git = root.join("cmd/git.exe");
        touch(&git);
        touch(&root.join("bin").join("bash.exe"));
        let wsl = dir.join("System32");
        touch(&wsl.join("bash.exe"));
        let path = std::env::join_paths([wsl.as_path(), git.parent().unwrap()]).unwrap();
        assert_eq!(
            find(&[("PATH", path)]),
            Some(root.join("bin").join("bash.exe"))
        );
        let mingw = dir.join("Portable");
        touch(&mingw.join("mingw64").join("bin").join("git.exe"));
        touch(&mingw.join("bin").join("bash.exe"));
        let path = std::env::join_paths([mingw.join("mingw64").join("bin")]).unwrap();
        assert_eq!(
            find(&[("PATH", path)]),
            Some(mingw.join("bin").join("bash.exe"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_usual_folders_are_tried_and_wsl_bash_is_not_git_bash() {
        let dir = scratch_dir("folders");
        assert_eq!(
            find(&[("ProgramFiles", dir.clone().into_os_string())]),
            None
        );
        let wsl = dir.join("System32");
        touch(&wsl.join("bash.exe"));
        assert_eq!(find(&[("PATH", wsl.into_os_string())]), None);
        let local = dir.join("Local");
        touch(
            &local
                .join("Programs")
                .join("Git")
                .join("bin")
                .join("bash.exe"),
        );
        let found = find(&[
            ("ProgramFiles", dir.clone().into_os_string()),
            ("LOCALAPPDATA", local.clone().into_os_string()),
        ]);
        assert_eq!(
            found,
            Some(
                local
                    .join("Programs")
                    .join("Git")
                    .join("bin")
                    .join("bash.exe")
            )
        );
        touch(&dir.join("Git").join("bin").join("bash.exe"));
        let found = find(&[("ProgramFiles", dir.clone().into_os_string())]);
        assert_eq!(found, Some(dir.join("Git").join("bin").join("bash.exe")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_windows_without_git_bash_is_unsupported() {
        assert!(Shell::Posix.is_supported());
        assert!(Shell::GitBash(PathBuf::from("bash.exe")).is_supported());
        assert!(!Shell::NoGitBash.is_supported());
        if !cfg!(windows) {
            assert_eq!(detect(), Shell::Posix);
        }
    }
}

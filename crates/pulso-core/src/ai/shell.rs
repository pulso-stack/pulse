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
//! `sh.exe`, `bash` or `sh`), or in Git for Windows' install folders and beside the first
//! `git.exe` on `PATH`; [`find_git_bash`] follows the same rules. Pulso sees only its own
//! environment: a `CLAUDE_CODE_GIT_BASH_PATH` set in a terminal profile does not reach it.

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

/// Finds Git Bash with `var` as the environment, by the same rules as Claude Code:
/// `CLAUDE_CODE_GIT_BASH_PATH` (a file named `bash.exe`, `sh.exe`, `bash` or `sh`), then
/// `Git\bin\bash.exe` under `%ProgramFiles%` and `%ProgramFiles(x86)%`, then, for the first
/// `git.exe` on `PATH` only, `<git.exe>\..\..\bin\bash.exe`. A `bash.exe` found on `PATH` is
/// not used: on Windows it is often WSL's.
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
    for folder in ["ProgramFiles", "ProgramFiles(x86)"] {
        let installed = var(folder).map(|dir| PathBuf::from(dir).join("Git"));
        if let Some(bash) = installed.and_then(|root| bash_of_root(&root)) {
            return Some(bash);
        }
    }
    let path = var("PATH")?;
    let git_dir = std::env::split_paths(&path).find(|dir| is_file(&dir.join("git.exe")))?;
    git_dir.parent().and_then(bash_of_root)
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
        touch(&dir.join("Git/bin/bash.exe"));
        let found = find(&[
            ("CLAUDE_CODE_GIT_BASH_PATH", bash.clone().into_os_string()),
            ("ProgramFiles", dir.clone().into_os_string()),
        ]);
        assert_eq!(found, Some(bash));
        let other = dir.join("custom").join("zsh.exe");
        touch(&other);
        assert_eq!(
            find(&[("CLAUDE_CODE_GIT_BASH_PATH", other.into_os_string())]),
            None
        );
        let missing = dir.join("nothing.exe").into_os_string();
        assert_eq!(find(&[("CLAUDE_CODE_GIT_BASH_PATH", missing)]), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn program_files_come_before_the_path() {
        let dir = scratch_dir("folders");
        let x86 = dir.join("x86");
        touch(&x86.join("Git/bin/bash.exe"));
        let portable = dir.join("Portable");
        touch(&portable.join("cmd/git.exe"));
        touch(&portable.join("bin/bash.exe"));
        let path = portable.join("cmd/").into_os_string();
        let found = find(&[
            ("ProgramFiles", dir.join("none").into_os_string()),
            ("ProgramFiles(x86)", x86.clone().into_os_string()),
            ("PATH", path),
        ]);
        assert_eq!(found, Some(x86.join("Git").join("bin").join("bash.exe")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_first_git_on_the_path_counts() {
        let dir = scratch_dir("path");
        let root = dir.join("Git");
        touch(&root.join("cmd/git.exe"));
        touch(&root.join("bin/bash.exe"));
        let wsl = dir.join("System32");
        touch(&wsl.join("bash.exe"));
        let path = std::env::join_paths([wsl.as_path(), &root.join("cmd/")]).unwrap();
        assert_eq!(
            find(&[("PATH", path)]),
            Some(root.join("bin").join("bash.exe"))
        );
        // A first git without a bash beside it ends the search: later ones are not tried.
        let lonely = dir.join("Lonely");
        touch(&lonely.join("cmd/git.exe"));
        let path = std::env::join_paths([&lonely.join("cmd/"), &root.join("cmd/")]).unwrap();
        assert_eq!(find(&[("PATH", path)]), None);
        // No grandparent root (a git.exe in mingw64\bin is not followed up two levels).
        let mingw = dir.join("Mingw");
        touch(&mingw.join("mingw64/bin/git.exe"));
        touch(&mingw.join("bin/bash.exe"));
        let path = mingw.join("mingw64").join("bin").into_os_string();
        assert_eq!(find(&[("PATH", path)]), None);
        // WSL's bash alone is not Git Bash, and a per-user guess is not made.
        assert_eq!(find(&[("PATH", wsl.into_os_string())]), None);
        let local = dir.join("Local");
        touch(&local.join("Programs/Git/bin/bash.exe"));
        assert_eq!(find(&[("LOCALAPPDATA", local.into_os_string())]), None);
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

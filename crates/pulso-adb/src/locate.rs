//! Finds an adb binary that is already on this PC (plan 5.1, steps 2 to 5).
//!
//! Order: Pulso's own copy, v0's copy, then the usual places of other installations. A copy
//! Pulso did not download itself is used only when it passes the checks of its OS;
//! otherwise it is ignored and the search goes on. Step 1 (a server that is already
//! running) is decided in `server.rs`, step 6 (download) in `fetch.rs`.
//!
//! v0's copy is never started from a folder outside Pulso's platform-tools directory
//! (Windows): [`locate`] copies it into that directory first, see `adopt_v0`.
//!
//! Nothing is executed here: the version of a foreign copy is read from the
//! `source.properties` file that every platform-tools folder carries.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::extract;
use crate::fetch::{self, SignerCheck, SignerVerdict};
use crate::pin::{self, HostOs};

/// Oldest platform-tools version accepted from another installation.
pub const MIN_VERSION: (u32, u32, u32) = (35, 0, 0);

/// Largest `source.properties` that is read.
const MAX_PROPERTIES_SIZE: u64 = 16 * 1024;

/// Most WinGet package folders looked at.
const MAX_WINGET_DIRS: usize = 8;

/// Where a copy of adb comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Downloaded by this Pulso and verified against the pin.
    Pulso,
    /// Left by the PowerShell / Perl version of Pulso.
    V0,
    /// Another installation (PATH, WinGet, Android SDK, Homebrew, a folder the user chose).
    External,
}

/// An adb binary that exists on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Canonical path of the binary.
    pub adb: PathBuf,
    /// Where it comes from.
    pub origin: Origin,
}

/// The parts of the environment the search reads, so tests can supply their own.
#[derive(Debug, Clone, Default)]
pub struct LocateEnv {
    /// Pulso's `platform-tools` directory (one subfolder per version).
    pub tools_root: PathBuf,
    /// "Use Android tools from a folder...": the folder the user picked.
    pub user_folder: Option<PathBuf>,
    /// `PATH`.
    pub path: Option<OsString>,
    /// `ANDROID_HOME`.
    pub android_home: Option<PathBuf>,
    /// `ANDROID_SDK_ROOT`.
    pub android_sdk_root: Option<PathBuf>,
    /// `LOCALAPPDATA` (Windows).
    pub local_app_data: Option<PathBuf>,
    /// The user's home directory (macOS).
    pub home: Option<PathBuf>,
}

fn env_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;
    if value.is_empty() {
        return None;
    }
    Some(PathBuf::from(value))
}

impl LocateEnv {
    /// Reads the environment of this process.
    pub fn from_process(tools_root: &Path, user_folder: Option<&Path>) -> Self {
        Self {
            tools_root: tools_root.to_path_buf(),
            user_folder: user_folder.map(Path::to_path_buf),
            path: std::env::var_os("PATH"),
            android_home: env_path("ANDROID_HOME"),
            android_sdk_root: env_path("ANDROID_SDK_ROOT"),
            local_app_data: env_path("LOCALAPPDATA"),
            home: env_path("HOME"),
        }
    }
}

fn is_winget_package(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with("Google.PlatformTools")
}

fn winget_dirs(local: &Path) -> Vec<PathBuf> {
    let winget = local.join("Microsoft").join("WinGet");
    let mut dirs = vec![winget.join("Links")];
    let Ok(entries) = fs::read_dir(winget.join("Packages")) else {
        return dirs;
    };
    let mut packages: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| is_winget_package(&entry.file_name()))
        .map(|entry| entry.path().join("platform-tools"))
        .take(MAX_WINGET_DIRS)
        .collect();
    packages.sort();
    dirs.append(&mut packages);
    dirs
}

/// Where the PowerShell / Perl version kept its copy.
fn v0_dir(env: &LocateEnv, os: HostOs) -> Option<PathBuf> {
    let base = match os {
        HostOs::Windows => env.local_app_data.as_ref()?.join("Programs"),
        HostOs::MacOs => {
            let library = env.home.as_ref()?.join("Library");
            library.join("Application Support")
        }
    };
    Some(base.join("Pulso").join("platform-tools"))
}

fn external_dirs(env: &LocateEnv, os: HostOs) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(folder) = &env.user_folder {
        dirs.push(folder.clone());
        dirs.push(folder.join("platform-tools"));
    }
    match os {
        HostOs::Windows => {
            if let Some(path) = &env.path {
                dirs.extend(std::env::split_paths(path));
            }
            if let Some(local) = &env.local_app_data {
                dirs.extend(winget_dirs(local));
            }
            let sdk_roots = [&env.android_home, &env.android_sdk_root];
            for root in sdk_roots.into_iter().flatten() {
                dirs.push(root.join("platform-tools"));
            }
            if let Some(local) = &env.local_app_data {
                dirs.push(local.join("Android").join("Sdk").join("platform-tools"));
            }
            dirs.push(PathBuf::from("C:\\platform-tools"));
        }
        HostOs::MacOs => {
            if let Some(home) = &env.home {
                let sdk = home.join("Library").join("Android").join("sdk");
                dirs.push(sdk.join("platform-tools"));
            }
            dirs.push(PathBuf::from("/opt/homebrew/bin"));
            dirs.push(PathBuf::from("/usr/local/bin"));
        }
    }
    dirs
}

/// The canonical path of the adb binary in `dir`, when `dir` is absolute and has one.
fn resolve(dir: &Path, exe: &str) -> Option<PathBuf> {
    if !dir.is_absolute() {
        return None;
    }
    let adb = fs::canonicalize(dir.join(exe)).ok()?;
    adb.is_file().then_some(adb)
}

/// Every adb binary found for `os`, in the order of plan 5.1; `version` is the pinned
/// platform-tools version (the name of Pulso's own subfolder).
pub fn candidates(env: &LocateEnv, os: HostOs, version: &str) -> Vec<Candidate> {
    let exe = os.adb_file_name();
    let mut dirs = vec![(env.tools_root.join(version), Origin::Pulso)];
    if let Some(dir) = v0_dir(env, os) {
        dirs.push((dir, Origin::V0));
    }
    let external = external_dirs(env, os);
    dirs.extend(external.into_iter().map(|dir| (dir, Origin::External)));

    let mut found: Vec<Candidate> = Vec::new();
    for (dir, origin) in dirs {
        if let Some(adb) = resolve(&dir, exe) {
            let known = found.iter().any(|c| c.adb == adb);
            if !known {
                found.push(Candidate { adb, origin });
            }
        }
    }
    found
}

fn revision_of(line: &str) -> Option<&str> {
    let (key, value) = line.split_once('=')?;
    (key.trim() == "Pkg.Revision").then_some(value.trim())
}

/// Reads the platform-tools version from the `source.properties` file in `dir`.
pub fn read_revision(dir: &Path) -> Option<(u32, u32, u32)> {
    let path = dir.join("source.properties");
    let size = fs::metadata(&path).ok()?.len();
    if size > MAX_PROPERTIES_SIZE {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let revision = text.lines().find_map(revision_of)?;
    pin::parse_version(revision)
}

/// Windows: adb.exe and both DLLs it loads from its own folder must carry a trusted
/// signature, and the folder must hold version 35.0.0 or newer.
fn windows_copy_ok(adb: &Path, signer: &dyn SignerCheck) -> bool {
    let dir = adb.parent().unwrap_or(adb);
    let files = [
        adb.to_path_buf(),
        dir.join("AdbWinApi.dll"),
        dir.join("AdbWinUsbApi.dll"),
    ];
    let trusted = files
        .iter()
        .all(|file| file.is_file() && signer.verdict(file) == SignerVerdict::Trusted);
    trusted && read_revision(dir).is_some_and(|revision| revision >= MIN_VERSION)
}

#[cfg(unix)]
fn owner_check(adb: &Path, home: Option<&Path>) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(adb).ok()?;
    let user = fs::metadata(home?).ok()?.uid();
    let owner_ok = meta.uid() == 0 || meta.uid() == user;
    let mode_ok = (meta.mode() & 0o022) == 0;
    Some(owner_ok && mode_ok)
}

#[cfg(not(unix))]
fn owner_check(_adb: &Path, _home: Option<&Path>) -> Option<bool> {
    None
}

/// macOS: the binary must belong to the user or to root and must not be writable by
/// anyone else; a readable version older than 35.0.0 is refused.
fn macos_copy_ok(adb: &Path, env: &LocateEnv) -> bool {
    let dir = adb.parent().unwrap_or(adb);
    let new_enough = read_revision(dir).is_none_or(|revision| revision >= MIN_VERSION);
    let owner_ok = owner_check(adb, env.home.as_deref()).unwrap_or(false);
    new_enough && owner_ok
}

/// Returns true when every file adb needs lies next to it (Windows: both `AdbWin*.dll`).
fn is_complete(adb: &Path, os: HostOs) -> bool {
    let dir = adb.parent().unwrap_or(adb);
    let mut names = extract::allowlist(os).iter().copied();
    names.all(|name| extract::is_optional(name) || dir.join(name).is_file())
}

/// Returns true when `candidate` may be used.
pub fn accept(
    candidate: &Candidate,
    os: HostOs,
    env: &LocateEnv,
    signer: &dyn SignerCheck,
) -> bool {
    let adb = candidate.adb.as_path();
    match candidate.origin {
        // Verified against the pin when it was downloaded; its signature is checked again
        // before every start. A copy that lost a file (an interrupted removal) is not
        // used: the search goes on and ends in a new download.
        Origin::Pulso => is_complete(adb, os),
        Origin::V0 | Origin::External => match os {
            HostOs::Windows => windows_copy_ok(adb, signer),
            HostOs::MacOs => macos_copy_ok(adb, env),
        },
    }
}

/// Returns true when `adb` lies in Pulso's platform-tools directory, where a server started
/// from it is recognised as Pulso's own (`ServerManager::is_ours`).
fn in_tools_root(env: &LocateEnv, adb: &Path) -> bool {
    let root = fs::canonicalize(&env.tools_root);
    root.is_ok_and(|root| adb.starts_with(root))
}

/// Copies the files adb needs from the folder `from` into the new folder `staging`.
fn copy_tools(from: &Path, staging: &Path, os: HostOs) -> io::Result<()> {
    fs::create_dir(staging)?;
    for name in extract::allowlist(os).iter().copied() {
        let source = from.join(name);
        if !source.is_file() {
            if extract::is_optional(name) {
                continue;
            }
            return Err(io::Error::new(io::ErrorKind::NotFound, name));
        }
        if fs::metadata(&source)?.len() > extract::MAX_ENTRY_SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, name));
        }
        fs::copy(&source, staging.join(name))?;
    }
    Ok(())
}

/// The check the copies in `staging` must pass before they become Pulso's own: the same
/// signatures as the originals (the files could have been swapped while they were copied).
fn staged_ok(staging: &Path, os: HostOs, signer: &dyn SignerCheck) -> bool {
    match os {
        HostOs::Windows => {
            let names = ["adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll"];
            let mut files = names.iter().map(|name| staging.join(name));
            files.all(|file| signer.verdict(&file) == SignerVerdict::Trusted)
        }
        HostOs::MacOs => true,
    }
}

/// Takes over v0's copy (plan 5.1 step 3: "re-verified, moved").
///
/// On Windows v0 kept its tools outside Pulso's platform-tools directory. A server started
/// from there would never be recognised as Pulso's own: it would not be stopped on Quit,
/// uninstall or upgrade, and it would keep v0's files locked. So a copy that passed
/// [`accept`] and has the pinned version is copied into a staging folder, checked again
/// there and moved to `<tools root>/<version>`; v0's folder itself is left for the
/// migration to remove. `None` when it is another version or anything fails: that copy is
/// then not used at all.
fn adopt_v0(
    v0: &Candidate,
    env: &LocateEnv,
    os: HostOs,
    version: &str,
    signer: &dyn SignerCheck,
) -> Option<Candidate> {
    let from = v0.adb.parent()?;
    let pinned = pin::parse_version(version)?;
    if read_revision(from) != Some(pinned) {
        return None;
    }
    let root = env.tools_root.as_path();
    let id = std::process::id();
    let staging = root.join(format!("staging-v0-{id}"));
    let old = root.join(format!("old-{id}"));
    let dir = root.join(version);

    let _ = fs::create_dir_all(root);
    let _ = fs::remove_dir_all(&staging);
    let moved = match copy_tools(from, &staging, os) {
        Ok(()) if staged_ok(&staging, os, signer) => fetch::replace_dir(&staging, &dir, &old),
        Ok(()) => Err(io::Error::other("the copy failed its checks")),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&staging);
    if let Err(error) = moved {
        log::warn!("the Android tools of the earlier Pulso were not taken over: {error}");
        return None;
    }
    let adb = resolve(&dir, os.adb_file_name())?;
    Some(Candidate {
        adb,
        origin: Origin::Pulso,
    })
}

/// The first acceptable adb binary, or `None` when the tools must be downloaded.
///
/// v0's copy is returned as it lies only when it is inside Pulso's platform-tools
/// directory (macOS); otherwise it is taken over first (`adopt_v0`) and the result is
/// Pulso's own copy. This is the only case in which the search writes anything.
pub fn locate(
    env: &LocateEnv,
    os: HostOs,
    version: &str,
    signer: &dyn SignerCheck,
) -> Option<Candidate> {
    for candidate in candidates(env, os, version) {
        if !accept(&candidate, os, env, signer) {
            continue;
        }
        let is_v0 = candidate.origin == Origin::V0;
        if !is_v0 || in_tools_root(env, &candidate.adb) {
            return Some(candidate);
        }
        if let Some(adopted) = adopt_v0(&candidate, env, os, version, signer) {
            return Some(adopted);
        }
    }
    None
}

/// Removes every version folder in `tools_root` except `keep`; returns how many were
/// removed. Call it only after the kept version answered `host:version`.
pub fn remove_other_versions(tools_root: &Path, keep: &str) -> usize {
    let Ok(entries) = fs::read_dir(tools_root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_old = name != keep && pin::parse_version(&name).is_some();
        if is_old && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::testkit::FakeSigner;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("pulso-locate-{}-{tag}-{id}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create");
        fs::canonicalize(&dir).expect("canonical")
    }

    /// Creates a platform-tools folder with the Windows files and the given revision.
    fn windows_tools(dir: &Path, revision: Option<&str>) {
        fs::create_dir_all(dir).expect("create");
        for name in ["adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll"] {
            fs::write(dir.join(name), b"MZ").expect("write");
        }
        if let Some(revision) = revision {
            let text = format!("Pkg.UserSrc=false\nPkg.Revision={revision}\n");
            fs::write(dir.join("source.properties"), text).expect("write");
        }
    }

    fn env_for(root: &Path) -> LocateEnv {
        LocateEnv {
            tools_root: root.join("pulso-tools"),
            ..LocateEnv::default()
        }
    }

    fn trusted() -> FakeSigner {
        FakeSigner::all(SignerVerdict::Trusted)
    }

    #[test]
    fn nothing_found_means_download() {
        let root = temp_dir("nothing");
        let env = env_for(&root);
        assert!(candidates(&env, HostOs::Windows, "37.0.3").len() <= 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pulso_copy_comes_first_and_needs_no_check() {
        let root = temp_dir("order");
        let mut env = env_for(&root);
        windows_tools(&env.tools_root.join("37.0.3"), None);
        let other = root.join("sdk").join("platform-tools");
        windows_tools(&other, Some("36.0.0"));
        env.android_home = Some(root.join("sdk"));

        let found = candidates(&env, HostOs::Windows, "37.0.3");
        assert!(found.len() >= 2);
        assert_eq!(found[0].origin, Origin::Pulso);
        assert!(found[0].adb.ends_with("pulso-tools/37.0.3/adb.exe"));
        assert!(found.iter().any(|c| c.adb.starts_with(&other)));

        let refuse_all = FakeSigner::all(SignerVerdict::Invalid);
        let chosen = locate(&env, HostOs::Windows, "37.0.3", &refuse_all).expect("found");
        assert_eq!(chosen.origin, Origin::Pulso);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn another_pinned_version_is_not_pulso_copy() {
        let root = temp_dir("pinned");
        let env = env_for(&root);
        windows_tools(&env.tools_root.join("36.0.0"), None);
        let found = candidates(&env, HostOs::Windows, "37.0.3");
        assert!(found.iter().all(|c| c.origin != Origin::Pulso));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn external_windows_copy_needs_signatures_and_version() {
        let root = temp_dir("external");
        let dir = root.join("picked");
        windows_tools(&dir, Some("36.0.0"));
        let adb = fs::canonicalize(dir.join("adb.exe")).expect("adb");

        assert!(windows_copy_ok(&adb, &trusted()));
        let unsigned_dll = trusted().with("AdbWinUsbApi.dll", SignerVerdict::Unsigned);
        assert!(!windows_copy_ok(&adb, &unsigned_dll));
        let bad_exe = trusted().with("adb.exe", SignerVerdict::Invalid);
        assert!(!windows_copy_ok(&adb, &bad_exe));

        fs::remove_file(dir.join("AdbWinApi.dll")).expect("remove");
        assert!(!windows_copy_ok(&adb, &trusted()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn external_windows_copy_needs_a_recent_version() {
        let root = temp_dir("version");
        for (revision, expected) in [
            (Some("35.0.0"), true),
            (Some("37.0.3"), true),
            (Some("34.0.5"), false),
            (Some("garbage"), false),
            (None, false),
        ] {
            let dir = root.join(format!("tools-{}", revision.unwrap_or("none")));
            windows_tools(&dir, revision);
            let ok = windows_copy_ok(&dir.join("adb.exe"), &trusted());
            assert_eq!(ok, expected, "{revision:?}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn user_folder_is_searched_before_path() {
        let root = temp_dir("user");
        let picked = root.join("picked");
        let on_path = root.join("onpath");
        windows_tools(&picked.join("platform-tools"), Some("36.0.0"));
        windows_tools(&on_path, Some("36.0.0"));
        let mut env = env_for(&root);
        env.user_folder = Some(picked.clone());
        env.path = Some(std::env::join_paths([&on_path]).expect("path"));

        let found = candidates(&env, HostOs::Windows, "37.0.3");
        let from_picked = found.iter().position(|c| c.adb.starts_with(&picked));
        let from_path = found.iter().position(|c| c.adb.starts_with(&on_path));
        assert!(from_picked.is_some());
        assert!(from_picked < from_path);
        assert!(found.iter().all(|c| c.origin == Origin::External));

        let chosen = locate(&env, HostOs::Windows, "37.0.3", &trusted()).expect("found");
        assert!(chosen.adb.starts_with(&picked));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unacceptable_copies_are_skipped() {
        let root = temp_dir("skip");
        let old = root.join("old");
        let good = root.join("good");
        windows_tools(&old, Some("30.0.0"));
        windows_tools(&good, Some("36.0.0"));
        let mut env = env_for(&root);
        env.path = Some(std::env::join_paths([&old, &good]).expect("path"));

        let chosen = locate(&env, HostOs::Windows, "37.0.3", &trusted()).expect("found");
        assert!(chosen.adb.starts_with(&good));
        let nobody = FakeSigner::all(SignerVerdict::Unsigned);
        assert_eq!(locate(&env, HostOs::Windows, "37.0.3", &nobody), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn v0_and_winget_folders_are_known() {
        let root = temp_dir("v0");
        let local = root.join("local");
        let programs = local.join("Programs");
        let v0 = programs.join("Pulso").join("platform-tools");
        windows_tools(&v0, Some("37.0.3"));
        let packages = local.join("Microsoft").join("WinGet").join("Packages");
        let package = packages.join("Google.PlatformTools_x");
        let winget = package.join("platform-tools");
        windows_tools(&winget, Some("37.0.3"));
        windows_tools(&packages.join("Other.Tool").join("platform-tools"), None);
        let mut env = env_for(&root);
        env.local_app_data = Some(local);

        let found = candidates(&env, HostOs::Windows, "37.0.3");
        let v0_found = found.iter().find(|c| c.origin == Origin::V0).expect("v0");
        assert!(v0_found.adb.starts_with(&v0));
        assert!(found.iter().any(|c| c.adb.starts_with(&winget)));
        let is_other = |c: &Candidate| c.adb.to_string_lossy().contains("Other.Tool");
        assert!(!found.iter().any(is_other));
        let _ = fs::remove_dir_all(&root);
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("the directory exists")
            .map(|entry| entry.expect("entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// v0's folder on Windows, outside Pulso's own, holding the given revision.
    fn v0_windows(root: &Path, revision: &str) -> (LocateEnv, PathBuf) {
        let local = root.join("local");
        let programs = local.join("Programs");
        let v0 = programs.join("Pulso").join("platform-tools");
        windows_tools(&v0, Some(revision));
        fs::write(v0.join("NOTICE.txt"), b"notice").expect("write");
        fs::write(v0.join("fastboot.exe"), b"MZ").expect("write");
        let mut env = env_for(root);
        env.local_app_data = Some(local);
        (env, v0)
    }

    #[test]
    fn an_incomplete_pulso_copy_is_not_used() {
        let root = temp_dir("incomplete");
        let env = env_for(&root);
        let dir = env.tools_root.join("37.0.3");
        windows_tools(&dir, None);
        let found = candidates(&env, HostOs::Windows, "37.0.3");
        let ours = found.first().expect("the copy is found");
        assert_eq!(ours.origin, Origin::Pulso);
        let nobody = FakeSigner::all(SignerVerdict::Unsigned);
        assert!(accept(ours, HostOs::Windows, &env, &nobody));

        // What an interrupted removal leaves behind: adb.exe without its DLLs.
        fs::remove_file(dir.join("AdbWinUsbApi.dll")).expect("remove");
        assert!(!accept(ours, HostOs::Windows, &env, &nobody));
        assert_eq!(locate(&env, HostOs::Windows, "37.0.3", &nobody), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn v0_copy_outside_pulso_folder_is_taken_over() {
        let root = temp_dir("adopt");
        let (env, v0) = v0_windows(&root, "37.0.3");
        assert!(!env.tools_root.exists());

        let chosen = locate(&env, HostOs::Windows, "37.0.3", &trusted()).expect("found");
        assert_eq!(chosen.origin, Origin::Pulso);
        assert!(chosen.adb.ends_with("pulso-tools/37.0.3/adb.exe"));
        assert!(!chosen.adb.starts_with(&v0));
        // Only the files adb needs were copied, and nothing else is left behind.
        assert_eq!(names_in(&env.tools_root), ["37.0.3"]);
        let expected = "AdbWinApi.dll AdbWinUsbApi.dll NOTICE.txt adb.exe";
        let dir = env.tools_root.join("37.0.3");
        assert_eq!(names_in(&dir).join(" "), expected);
        // v0's own folder is not touched.
        assert!(v0.join("adb.exe").is_file());
        assert!(v0.join("fastboot.exe").is_file());

        // The next search finds Pulso's copy first and copies nothing.
        let again = locate(&env, HostOs::Windows, "37.0.3", &trusted()).expect("found");
        assert_eq!(again, chosen);
        assert_eq!(names_in(&env.tools_root), ["37.0.3"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn v0_copy_of_another_version_is_never_started() {
        let root = temp_dir("v0old");
        let (env, v0) = v0_windows(&root, "36.0.0");
        // It passes the checks of a foreign copy, but it is not the pinned version.
        let found = candidates(&env, HostOs::Windows, "37.0.3");
        let candidate = found.iter().find(|c| c.origin == Origin::V0).expect("v0");
        assert!(accept(candidate, HostOs::Windows, &env, &trusted()));
        let taken = adopt_v0(candidate, &env, HostOs::Windows, "37.0.3", &trusted());
        assert_eq!(taken, None);

        let chosen = locate(&env, HostOs::Windows, "37.0.3", &trusted());
        assert!(chosen.is_none_or(|c| !c.adb.starts_with(&v0)));
        assert!(!env.tools_root.join("37.0.3").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_v0_copy_that_fails_its_checks_after_the_copy_is_dropped() {
        let root = temp_dir("v0bad");
        let (env, v0) = v0_windows(&root, "37.0.3");
        let candidate = Candidate {
            adb: v0.join("adb.exe"),
            origin: Origin::V0,
        };
        let bad_dll = trusted().with("AdbWinApi.dll", SignerVerdict::Invalid);
        let taken = adopt_v0(&candidate, &env, HostOs::Windows, "37.0.3", &bad_dll);
        assert_eq!(taken, None);
        assert!(names_in(&env.tools_root).is_empty());

        // A file that is missing in v0's folder: nothing is taken over either.
        fs::remove_file(v0.join("AdbWinUsbApi.dll")).expect("remove");
        let taken = adopt_v0(&candidate, &env, HostOs::Windows, "37.0.3", &trusted());
        assert_eq!(taken, None);
        assert!(names_in(&env.tools_root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn v0_copy_inside_pulso_folder_is_used_where_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("v0mac");
        let support = root.join("Library").join("Application Support");
        let tools = support.join("Pulso").join("platform-tools");
        fs::create_dir_all(&tools).expect("create");
        fs::write(tools.join("adb"), b"adb").expect("write");
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(tools.join("adb"), mode).expect("chmod");
        let mut env = env_for(&root);
        env.tools_root = tools.clone();
        // The owner of this directory is the user running the test.
        env.home = Some(root.clone());

        let chosen = locate(&env, HostOs::MacOs, "37.0.3", &trusted()).expect("found");
        assert_eq!(chosen.origin, Origin::V0);
        assert_eq!(chosen.adb, tools.join("adb"));
        assert_eq!(names_in(&tools), ["adb"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn relative_path_entries_are_ignored() {
        assert_eq!(resolve(Path::new("relative"), "adb.exe"), None);
        assert_eq!(resolve(Path::new(""), "adb.exe"), None);
    }

    #[cfg(unix)]
    #[test]
    fn macos_copy_needs_safe_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("mac");
        let adb = root.join("adb");
        fs::write(&adb, b"adb").expect("write");
        let mut env = env_for(&root);
        // The owner of this directory is the user running the test.
        env.home = Some(root.clone());

        fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(macos_copy_ok(&adb, &env));
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o775)).expect("chmod");
        assert!(!macos_copy_ok(&adb, &env));
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o757)).expect("chmod");
        assert!(!macos_copy_ok(&adb, &env));

        fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).expect("chmod");
        fs::write(root.join("source.properties"), "Pkg.Revision=30.0.0\n").expect("write");
        assert!(!macos_copy_ok(&adb, &env));
        env.home = None;
        assert!(!macos_copy_ok(&adb, &env));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn revisions() {
        assert_eq!(revision_of("Pkg.Revision=37.0.3"), Some("37.0.3"));
        assert_eq!(revision_of("Pkg.Revision = 37.0.3 "), Some("37.0.3"));
        assert_eq!(revision_of("Pkg.Desc=Android SDK Platform-Tools"), None);
        assert_eq!(revision_of("no equals sign"), None);
    }

    #[test]
    fn old_versions_are_removed_on_request() {
        let root = temp_dir("prune");
        for name in ["36.0.0", "37.0.3", "38.0.0", "not-a-version"] {
            fs::create_dir_all(root.join(name)).expect("create");
        }
        fs::write(root.join("phone-journal.json"), b"{}").expect("write");
        assert_eq!(remove_other_versions(&root, "37.0.3"), 2);
        assert!(root.join("37.0.3").exists());
        assert!(root.join("not-a-version").exists());
        assert!(root.join("phone-journal.json").exists());
        assert!(!root.join("36.0.0").exists());
        assert_eq!(remove_other_versions(&root.join("missing"), "37.0.3"), 0);
        let _ = fs::remove_dir_all(&root);
    }
}

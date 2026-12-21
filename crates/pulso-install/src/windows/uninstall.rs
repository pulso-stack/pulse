//! Two-stage uninstall (plan 4.7), because a running exe cannot delete its own file. Also the
//! one place of the Windows install layer that starts processes (the `policy` CI job allows
//! `std::process::Command` only in this file), so `install.rs` starts the installed copy
//! through [`start_detached`].
//!
//! Stage 1 (`--uninstall`, normally the installed copy started by "Installed apps"): asks
//! once, asks the running Pulso to quit (which puts the phone back), asks again when the phone
//! journal still holds a change, copies itself to `%TEMP%`, starts that copy with
//! `--uninstall-stage2` and exits. From inside the running app (Help > Uninstall) it first
//! hands over to a separate `pulso.exe --uninstall`, because quitting the app would end it.
//!
//! Stage 2 (`--uninstall-stage2`, the temp copy) takes NO path argument. It recomputes the
//! fixed install directory from the known folders, requires the installed exe (if still
//! there) to be byte-for-byte this exe (SHA-256), never goes through a link, and deletes the
//! fixed file names, the shortcut, the registry entries and Pulso's own settings, data
//! (journal, downloaded Android tools), log and WebView2 profile folders. Pulso's own hook
//! entries in Claude Code's settings, if the user turned them on, are removed first.
//!
//! The temp copy itself stays: spike S2 measured that Windows does not delete a running image
//! through an inherited delete-on-close handle, and every other trick (a delete command run
//! by a shell, a RunOnce value, renaming the image's data stream) is a malware pattern or
//! needs admin. It
//! is one file `%TEMP%\pulso-uninstall-<pid>-<nanos>.exe`, identical to the signed exe the
//! user already ran, never started again, removed by the next install or uninstall and by
//! Windows' own temp clean-up.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pulso_adb::journal::{self, Journal};

use super::{dialog, paths, quit, registry};
use crate::error::InstallError;
use crate::fsutil::{self, Entry};
use crate::quit_channel::QUIT_WAIT;
use crate::trace;

/// How long "Try again" lets a started Pulso find the phone before asking it to quit.
const RESTORE_WINDOW: Duration = Duration::from_secs(12);

/// Starts `exe` with `args`, not waiting for it, working directory `%TEMP%` (never the
/// install directory, which would keep the folder busy).
pub fn start_detached(exe: &Path, args: &[&str]) -> Result<(), InstallError> {
    Command::new(exe)
        .args(args)
        .current_dir(std::env::temp_dir())
        .spawn()
        .map(|_child| ())
        .map_err(|error| InstallError::Message(format!("cannot start {}: {error}", exe.display())))
}

/// Runs one stage.
pub fn run(stage: crate::UninstallStage, quiet: bool) -> Result<(), InstallError> {
    match stage {
        crate::UninstallStage::Start => stage1(quiet),
        crate::UninstallStage::Stage2 => stage2(quiet),
    }
}

// ---------------------------------------------------------------------------------------------
// Stage 1
// ---------------------------------------------------------------------------------------------

/// The installed exe when it is a plain file, else the running exe.
fn installed_or_current() -> Result<PathBuf, InstallError> {
    let installed = paths::installed_exe()?;
    if matches!(fsutil::entry(&installed), Ok(Entry::Plain)) {
        return Ok(installed);
    }
    paths::current_exe()
}

/// Phones whose journal entry still holds a change to undo.
fn pending_phones() -> Result<usize, InstallError> {
    let file = paths::app_paths()?.data_dir.join(journal::JOURNAL_FILE);
    let journal = Journal::load(&file, journal::unix_now());
    Ok(journal
        .serials()
        .iter()
        .filter(|serial| journal.get(serial).is_some_and(|entry| !entry.is_empty()))
        .count())
}

/// "Try again": start Pulso so it finds the phone, then ask it to quit, which puts the
/// phone's settings back.
fn try_restore() -> Result<(), InstallError> {
    let exe = installed_or_current()?;
    trace::line("uninstall: starting Pulso to put the phone back");
    start_detached(&exe, &["--autostart"])?;
    thread::sleep(RESTORE_WINDOW);
    quit::request_quit(QUIT_WAIT)?;
    Ok(())
}

fn stage1(quiet: bool) -> Result<(), InstallError> {
    if quit::listening_here() {
        // Help > Uninstall in the running app: quitting the app would end this thread, so a
        // separate process does the work (and asks this app to quit).
        let exe = installed_or_current()?;
        start_detached(&exe, &["--uninstall"])?;
        trace::line("uninstall: handed over from the running app");
        return Ok(());
    }
    if !quiet && !dialog::confirm_uninstall() {
        trace::line("uninstall: cancelled by the user");
        return Err(InstallError::Cancelled);
    }
    if !quit::request_quit(QUIT_WAIT)? {
        trace::line("uninstall: the running Pulso did not quit");
        if !quiet {
            dialog::error(
                "Pulso is still running and could not be closed. Quit it from its icon next to the clock, then try again.",
            );
        }
        return Err(InstallError::Refused("Pulso is still running".to_string()));
    }
    loop {
        let pending = pending_phones()?;
        if pending == 0 {
            break;
        }
        trace::line(&format!(
            "uninstall: pending phone restore for {pending} phone(s)"
        ));
        if quiet {
            trace::line("uninstall: quiet run, continuing without the phone");
            break;
        }
        match dialog::pending_phone_restore() {
            dialog::PhoneRestoreChoice::TryAgain => {}
            dialog::PhoneRestoreChoice::ContinueAnyway => {
                trace::line("uninstall: continue anyway");
                break;
            }
            dialog::PhoneRestoreChoice::Cancel => {
                // Nothing has been deleted yet.
                trace::line("uninstall: cancelled by the user");
                return Err(InstallError::Cancelled);
            }
        }
        if let Err(error) = try_restore() {
            log::warn!("uninstall: {error}");
        }
    }
    start_stage2(quiet)
}

fn temp_copy_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    std::env::temp_dir().join(format!(
        "{}{}-{nanos:x}.exe",
        paths::TEMP_COPY_PREFIX,
        std::process::id()
    ))
}

fn start_stage2(quiet: bool) -> Result<(), InstallError> {
    let me = paths::current_exe()?;
    let copy = temp_copy_path();
    if fsutil::entry(&copy)? != Entry::Missing {
        return Err(InstallError::Refused(format!(
            "{} already exists",
            copy.display()
        )));
    }
    std::fs::copy(&me, &copy).map_err(|error| {
        InstallError::Message(format!("cannot copy to {}: {error}", copy.display()))
    })?;
    let mut args = vec!["--uninstall-stage2"];
    if quiet {
        args.push("--quiet");
    }
    start_detached(&copy, &args)?;
    trace::line(&format!(
        "uninstall: stage 2 started from {}",
        copy.display()
    ));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Stage 2
// ---------------------------------------------------------------------------------------------

fn stage2(quiet: bool) -> Result<(), InstallError> {
    let result = stage2_inner();
    match &result {
        Ok(()) => trace::line("stage2: removed everything"),
        Err(error) => trace::line(&format!("stage2: {error}")),
    }
    if !quiet {
        match &result {
            Ok(()) => dialog::info("Pulso was removed."),
            Err(error) => dialog::error(&format!(
                "Pulso could not be removed completely.\n\n{error}"
            )),
        }
    }
    result
}

fn stage2_inner() -> Result<(), InstallError> {
    let me = paths::current_exe()?;
    let dir = paths::install_dir()?;
    let target = paths::installed_exe()?;
    if fsutil::same_file(&me, &target) {
        return Err(InstallError::Refused(
            "stage 2 must not run from the install directory".to_string(),
        ));
    }
    // A Pulso started in the meantime (or still exiting) lets go of its files first.
    if !quit::request_quit(QUIT_WAIT)? {
        trace::line("stage2: refused: Pulso is still running");
        return Err(InstallError::Refused("Pulso is still running".to_string()));
    }

    // 1. Nothing on the way may be a link: check everything before deleting anything.
    if let Some(link) = paths::uninstall_location_link()? {
        trace::line(&format!("stage2: refused: link at {link}"));
        return Err(InstallError::Refused(format!(
            "a link is in the way: {link}"
        )));
    }

    // 2. The installed exe must be this exe. (Missing is fine: a half-removed install is
    //    finished; the names removed below are fixed and ours.)
    if fsutil::entry(&target)? == Entry::Plain {
        let mine = fsutil::sha256_file(&me)?;
        let theirs = fsutil::sha256_file(&target)?;
        if mine != theirs {
            trace::line("stage2: refused: hash of the installed exe differs from mine");
            return Err(InstallError::Refused(
                "the installed Pulso is a different build".to_string(),
            ));
        }
    }

    // 3. Fixed file names only; then the directory, only if that left it empty.
    let mut problems: Vec<String> = Vec::new();
    for name in paths::INSTALLED_FILES {
        let path = dir.join(name);
        if let Err(error) = fsutil::delete_plain_file(&path) {
            problems.push(format!("{}: {error}", path.display()));
        }
    }
    if let Err(error) = remove_install_dir(&dir) {
        problems.push(format!("{}: {error}", dir.display()));
    }

    // 4. Shortcut and registry.
    let shortcut = paths::shortcut_path()?;
    if let Err(error) = fsutil::delete_plain_file(&shortcut) {
        problems.push(format!("{}: {error}", shortcut.display()));
    }
    problems.extend(registry::remove_all());

    // 5. Pulso's hook entries and status line in Claude Code's settings, if the user turned
    //    them on (only Pulso's; the user's status line is put back, the rest stays). A
    //    problem does not stop the uninstall; it is listed in the final message. WSL
    //    distributions Pulso wrote into are opened even when they are not running.
    let app = paths::app_paths()?;
    let (places, left_out) = crate::claude_places(&app.data_dir, crate::WslPick::Written);
    problems.extend(left_out);
    for place in places {
        match pulso_core::ai::claude::turn_off_all(&place.dir, &place.data) {
            Ok(changed) => trace::line(&format!(
                "stage2: Claude Code entries removed ({}): {changed}",
                place.label()
            )),
            Err(error) => problems.push(format!(
                "Pulso's entries in Claude Code's settings ({}): {error}",
                place.label()
            )),
        }
    }

    // 6. Settings, data (journal, downloaded Android tools, markers), logs and the app
    //    window's WebView2 profile.
    let webview = paths::webview_dir()?;
    for folder in [&app.log_dir, &app.data_dir, &app.config_dir, &webview] {
        if let Err(error) = fsutil::remove_tree(folder) {
            problems.push(error);
        }
    }

    sweep_stale_temp_copies(Some(&me));
    if problems.is_empty() {
        return Ok(());
    }
    for problem in &problems {
        trace::line(&format!("stage2: left behind: {problem}"));
    }
    Err(InstallError::Message(format!(
        "left behind: {}",
        problems.join("; ")
    )))
}

/// Removes the install directory if it is a plain, empty directory. `remove_dir` is not
/// recursive: anything that is not ours keeps the folder. Retries while a just-deleted file
/// is still listed (its last handle not yet closed).
fn remove_install_dir(dir: &Path) -> Result<(), String> {
    let deadline = Instant::now() + fsutil::DELETE_PATIENCE;
    loop {
        match fsutil::entry(dir) {
            Ok(Entry::Missing) => return Ok(()),
            Ok(Entry::Link) => return Err("became a link; not touched".to_string()),
            Ok(Entry::Plain) => {}
            Err(error) => return Err(error.to_string()),
        }
        let error = match std::fs::remove_dir(dir) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => error,
        };
        if let Some(name) = foreign_entry(dir) {
            return Err(format!("{error} (not ours, left in place: {name})"));
        }
        if Instant::now() >= deadline {
            return Err(error.to_string());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// First entry of `dir` whose name is not one of the installer's fixed file names.
fn foreign_entry(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|item| item.file_name())
        .find(|name| {
            !paths::INSTALLED_FILES
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        })
        .map(|name| name.to_string_lossy().into_owned())
}

/// Removes stage-2 copies left in `%TEMP%` by earlier uninstalls (fixed name pattern, plain
/// files only, errors ignored: a copy that is still running stays). `keep` is the running
/// stage 2 itself.
pub fn sweep_stale_temp_copies(keep: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for item in entries.flatten() {
        let name = item.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(paths::TEMP_COPY_PREFIX) && name.ends_with(".exe")) {
            continue;
        }
        let path = item.path();
        if keep.is_some_and(|keep| fsutil::same_file(keep, &path)) {
            continue;
        }
        if matches!(fsutil::entry(&path), Ok(Entry::Plain)) && std::fs::remove_file(&path).is_ok() {
            trace::line(&format!("removed the stale copy {}", path.display()));
        }
    }
}

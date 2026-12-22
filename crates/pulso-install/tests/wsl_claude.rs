//! Claude Code inside WSL, end to end (the App workflow's WSL job, `tests/wsl-windows.ps1`):
//! Pulso finds a running distribution through the registry and `wsl.exe`, writes its entries
//! into the distribution's settings through `\\wsl$`, Claude Code's bash in Linux starts the
//! real `pulso.exe` with them, and "Turn off" gives the file back byte for byte.
//!
//! Ignored by default: it needs a running distribution with a user, Pulso's switches on and a
//! release `pulso.exe`, which the script prepares (`PULSO_WSL_DISTRO`, `PULSO_WSL_USER`,
//! `PULSO_WSL_EXE`).
#![cfg(windows)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use pulso_core::ai::claude::{self, Place, Setup};
use pulso_core::ai::wsl;
use pulso_install::WslPick;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pulso-wsl-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `script` with bash in the distribution as `user`, `input` on standard input. The
/// script goes through a file, so no quoting crosses `wsl.exe`'s command line.
fn in_wsl(distro: &str, user: &str, script: &str, input: &str) -> (i32, String) {
    let dir = scratch("script");
    let file = dir.join("run.sh");
    fs::write(&file, script).unwrap();
    let linux = wsl::linux_path(&file, wsl::DEFAULT_MOUNT_ROOT).unwrap();
    let mut child = Command::new("wsl.exe")
        .args(["-d", distro, "-u", user, "--exec", "bash", &linux])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap_or(-1), text)
}

fn wsl_place(data: &Path, distro: &str) -> Place {
    let (places, problems) = pulso_install::claude_places(data, WslPick::Running);
    println!("places: {places:?}\nleft out: {problems:?}");
    places
        .into_iter()
        .find(|place| place.wsl.as_deref() == Some(distro))
        .expect("the running distribution is a place")
}

fn ai_dir() -> PathBuf {
    PathBuf::from(env("LOCALAPPDATA")).join("Pulso").join("ai")
}

#[test]
#[ignore = "needs a running WSL distribution prepared by tests/wsl-windows.ps1"]
fn kiro_session_in_wsl_is_visible_without_any_hook() {
    let distro = env("PULSO_WSL_DISTRO");
    let user = env("PULSO_WSL_USER");
    let script = r#"set -eu
dir="$HOME/.kiro/sessions/0123456789abcdef/sess_abcdef01-sample"
mkdir -p "$dir"
echo '{"id":"sess_abcdef01-sample"}' > "$dir/session.json"
stamp=$(date -u +%Y-%m-%dT%H:%M:%SZ)
cat > "$dir/messages.jsonl" <<EOF
{"timestamp":"$stamp","payload":{"type":"usage_summary","promptTurnSummaries":[{"unit":"credit","usage":0.75}]}}
{"timestamp":"$stamp","payload":{"type":"pending_interaction","interactionType":"tool_approval"}}
EOF
"#;
    let (code, output) = in_wsl(&distro, &user, script, "");
    assert_eq!(code, 0, "{output}");
    let homes = pulso_install::kiro_homes();
    let expected = PathBuf::from(format!(r"\\wsl$\{distro}\home\{user}\.kiro"));
    assert!(homes.contains(&expected));
    let results = pulso_core::ai::kiro::read(&[expected], pulso_core::ai::unix_now());
    let (session, credits) = &results[0];
    assert_eq!(session.session, "abcdef01");
    assert_eq!(session.state, pulso_core::model::AiState::Waiting);
    assert_eq!(*credits, Some(0.75));
}

#[test]
#[ignore = "needs a running WSL distribution prepared by tests/wsl-windows.ps1"]
fn claude_code_in_wsl_runs_the_windows_pulso() {
    let distro = env("PULSO_WSL_DISTRO");
    let user = env("PULSO_WSL_USER");
    let exe = PathBuf::from(env("PULSO_WSL_EXE"));
    let data = scratch("data");

    // 1. The registry names the distribution and its default user; wsl.exe says it runs.
    let registered = pulso_install::wsl_distros();
    println!("registered: {registered:?}");
    assert!(registered.iter().any(|known| known.name == distro));
    let running = pulso_install::wsl_running();
    println!("running: {running:?}");
    assert!(
        running.contains(&distro),
        "wsl.exe lists {distro} as running"
    );

    // 2. Claude Code's folder is found in the user's home, through \\wsl$.
    let place = wsl_place(&data, &distro);
    assert!(place.found(), "{} exists", place.dir.display());
    let expected = PathBuf::from(format!(r"\\wsl$\{distro}\home\{user}\.claude"));
    assert_eq!(place.dir, expected);
    let before = fs::read(place.settings()).unwrap();

    // 3. "Turn on" both entries, named by pulso.exe's Linux path.
    assert!(claude::turn_on_waiting_at(&place, &exe).unwrap());
    assert!(claude::turn_on_usage_at(&place, &exe).unwrap());
    let status = claude::status_at(&place, Some(&exe)).unwrap();
    assert_eq!((status.waiting, status.usage), (Setup::On, Setup::On));
    let text = fs::read_to_string(place.settings()).unwrap();
    println!("settings with Pulso's entries:\n{text}");
    let program = place.program(&exe).unwrap();
    assert!(program.starts_with("\"/mnt/"), "{program}");
    assert!(text.contains("--ai-hook") && text.contains("--statusline"));
    assert!(
        data.join("wsl").join(&distro).is_dir(),
        "backups kept apart"
    );
    let (_, owner) = in_wsl(
        &distro,
        &user,
        "stat -c '%U %a' ~/.claude/settings.json",
        "",
    );
    println!("owner and mode after the change: {owner}");
    assert!(owner.starts_with(&user), "{owner}");

    // 4. The hook command, run by Linux bash exactly as written, records the state on Windows.
    let session = "wsl-check";
    let state = ai_dir().join(format!("session-claude-{session}.json"));
    let _ = fs::remove_file(&state);
    let hook = claude::hook_command_for(&program);
    let event = format!(
        r#"{{"session_id":"{session}","hook_event_name":"Notification","notification_type":"permission_prompt","message":"x"}}"#
    );
    let (code, printed) = in_wsl(&distro, &user, &format!("{hook}\n"), &event);
    assert_eq!((code, printed.as_str()), (0, ""), "the hook ends quietly");
    let recorded = fs::read_to_string(&state).expect("the hook wrote the session's state");
    assert!(recorded.contains("\"waiting\""), "{recorded}");
    let _ = fs::remove_file(&state);

    // 5. The status line Pulso wrote (wrapping the user's `cat`) hands the input on and keeps
    //    the usage numbers.
    let doc = claude::load(&place.settings()).unwrap();
    let line = doc.get("statusLine").and_then(|line| line.get("command"));
    let line = line
        .and_then(|command| command.as_str())
        .unwrap()
        .to_string();
    let usage = ai_dir().join("usage-claude.json");
    let _ = fs::remove_file(&usage);
    let now = pulso_core::ai::unix_now();
    let input = format!(
        r#"{{"model":{{"display_name":"Opus"}},"rate_limits":{{"five_hour":{{"used_percentage":23,"resets_at":{}}},"seven_day":{{"used_percentage":41,"resets_at":{}}}}}}}"#,
        now + 3600,
        now + 86400
    );
    let (code, printed) = in_wsl(&distro, &user, &format!("{line}\n"), &input);
    assert_eq!(code, 0, "{printed}");
    assert_eq!(
        printed.trim(),
        input,
        "the user's status line got the same input"
    );
    assert!(usage.is_file(), "the bridge kept the usage numbers");
    let _ = fs::remove_file(&usage);

    // 6. "Turn off" both: the file is back byte for byte.
    assert!(claude::turn_off_waiting(&place.dir, &place.data).unwrap());
    assert!(claude::turn_off_usage(&place.dir, &place.data).unwrap());
    assert_eq!(fs::read(place.settings()).unwrap(), before);
}

#[test]
#[ignore = "needs a running WSL distribution prepared by tests/wsl-windows.ps1"]
fn a_linked_settings_file_stays_a_link() {
    let distro = env("PULSO_WSL_DISTRO");
    let user = env("PULSO_WSL_USER");
    let exe = PathBuf::from(env("PULSO_WSL_EXE"));
    let data = scratch("link-data");
    // Dotfile managers keep settings.json elsewhere and link it.
    let setup = "set -e\nmkdir -p ~/dotfiles\nmv ~/.claude/settings.json ~/dotfiles/claude.json\n\
                 ln -s ../dotfiles/claude.json ~/.claude/settings.json\n";
    let (code, printed) = in_wsl(&distro, &user, setup, "");
    assert_eq!(code, 0, "{printed}");
    let place = wsl_place(&data, &distro);
    let outcome = claude::turn_on_waiting_at(&place, &exe);
    println!("turning on with a linked settings file: {outcome:?}");
    let check = "test -L ~/.claude/settings.json && echo link; grep -c -- --ai-hook ~/dotfiles/claude.json || true\n";
    let (_, facts) = in_wsl(&distro, &user, check, "");
    println!("after: {facts}");
    let lines: Vec<&str> = facts.lines().collect();
    assert_eq!(
        lines.first(),
        Some(&"link"),
        "the link was replaced: {facts}"
    );
    let entries: u32 = lines
        .last()
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    match outcome {
        // Written into the linked file, through the link.
        Ok(_) => {
            assert!(entries > 0, "{facts}");
            claude::turn_off_waiting(&place.dir, &place.data).unwrap();
        }
        // Refused: nothing changed.
        Err(error) => assert_eq!(entries, 0, "{error}: {facts}"),
    }
    let restore =
        "set -e\nrm ~/.claude/settings.json\nmv ~/dotfiles/claude.json ~/.claude/settings.json\n";
    let (code, printed) = in_wsl(&distro, &user, restore, "");
    assert_eq!(code, 0, "{printed}");
}

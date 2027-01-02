//! `--ui-selftest <out.json> [--ui-state <key>] [--ui-hold <secs>]` (plan 3.2, 6.2 `ui-windows`).
//!
//! Opens the real window of the shipped binary, waits until the page rendered the expected
//! state, checks what it rendered, proves that a second webview is denied every command,
//! destroys every window and writes a JSON report. Exit code 0 only when every check holds.
//!
//! `--ui-state <key>` replaces the phone loop by [`ScriptedPhone`], which reports one state
//! of plan table 4.5 (with fake phones where the state needs them), so CI can render and
//! screenshot every state without a phone. The scripted states only change what is shown.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use pulso_adb::backend::{DeviceInfo, DeviceState};
use pulso_core::headless::{PhoneService, StopFlag};
use pulso_core::status::{AppStatus, StatusSender};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::app::AppCore;
use crate::commands::MAIN_WINDOW;
use crate::mode::SelftestOptions;
use crate::phone_loop::SharedDetails;
use crate::status::Shown;
use crate::window;

const PROBE_LABEL: &str = "probe";
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(20);
const RENDER_TIMEOUT: Duration = Duration::from_secs(45);
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Actions that must be reachable from the setup view in every state (plan 4.3): the
/// footer, the card switches, Advanced and Help. The buttons of the state itself are checked
/// on top.
pub const SETUP_ACTIONS: [&str; 32] = [
    "set_theme",
    "preview_on_pc",
    "quit",
    "show_on_phone",
    "skip_setup",
    "set_keep_awake",
    "set_keep_landscape",
    "set_autostart",
    "set_keep_phone",
    "set_card_clock",
    "set_card_ai",
    "set_card_cpu",
    "set_card_ram",
    "set_card_gpu",
    "set_card_net",
    "set_card_processes",
    "set_card_disks",
    "set_card_weather",
    "set_clock_shape",
    "set_ai_shape",
    "set_weather",
    "set_weather_photo",
    "open_weather_site",
    "use_automatic_phone",
    "look_for_tools",
    "use_tools_folder",
    "remove_tools",
    "use_another_port",
    "copy_report",
    "open_log_folder",
    "open_help",
    "code_signing_policy",
];

/// A scripted state.
#[derive(Debug, Clone)]
pub struct Scenario {
    /// The `--ui-state` key.
    pub key: &'static str,
    /// The state; `None` = Google's terms not accepted yet.
    pub status: Option<AppStatus>,
    /// How old the state is made (the 20 s escalations).
    pub age_secs: u64,
    /// Fake devices.
    pub devices: Vec<DeviceInfo>,
    /// The phone in use.
    pub serial: Option<String>,
    /// Serial of the candidate phone.
    pub candidate: Option<String>,
    /// Show the setup checklist (true) or the status view.
    pub setup_view: bool,
}

/// Every `--ui-state` key, in screenshot order.
pub const SCENARIOS: [&str; 30] = [
    "needs_consent",
    "starting",
    "tools_downloading",
    "tools_download_failed",
    "tools_mismatch",
    "tools_gone",
    "cannot_write",
    "tools_removed",
    "tools_unverified",
    "no_phone",
    "no_phone_late",
    "unauthorized",
    "unauthorized_late",
    "offline",
    "adb_server_conflict",
    "choose_phone",
    "chosen_phone_absent",
    "chosen_phone_absent_none",
    "page_not_opened",
    "page_not_polling",
    "phone_port_taken",
    "pc_ports_taken",
    "old_pulso_running",
    "unplugged_before_restore",
    "restore_failed",
    "collector_failing",
    "showing",
    "connected_page_closed",
    "pc_only",
    "status_view",
];

fn fake(serial: &str, model: &str) -> DeviceInfo {
    DeviceInfo {
        serial: serial.to_string(),
        state: DeviceState::Device,
        model: Some(model.to_string()),
    }
}

/// The scripted state for `key`.
pub fn scenario(key: &str) -> Option<Scenario> {
    let key = SCENARIOS.iter().copied().find(|known| *known == key)?;
    let mut scenario = Scenario {
        key,
        status: None,
        age_secs: 0,
        devices: Vec::new(),
        serial: None,
        candidate: None,
        setup_view: true,
    };
    let mi = fake("a1b2c3d4", "Mi MIX 2");
    let pixel = fake("2A091FDH200XYZ", "Pixel 7");
    let status = match key {
        "needs_consent" => return Some(scenario),
        "starting" => AppStatus::Starting,
        "tools_downloading" => AppStatus::ToolsDownloading { percent: 42 },
        "tools_download_failed" => AppStatus::ToolsDownloadFailed,
        "tools_mismatch" => AppStatus::ToolsMismatch,
        "tools_gone" => AppStatus::ToolsGone,
        "cannot_write" => AppStatus::CannotWrite,
        "tools_removed" => AppStatus::ToolsRemoved,
        "tools_unverified" => AppStatus::ToolsUnverified,
        "no_phone" | "no_phone_late" => AppStatus::NoPhone,
        "unauthorized" | "unauthorized_late" => AppStatus::Unauthorized,
        "offline" => AppStatus::Offline,
        "adb_server_conflict" => AppStatus::AdbServerConflict {
            owner: Some("studio64.exe".to_string()),
        },
        "choose_phone" => {
            scenario.devices = vec![mi.clone(), pixel.clone()];
            AppStatus::ChoosePhone
        }
        "chosen_phone_absent" => {
            scenario.devices = vec![pixel.clone()];
            scenario.candidate = Some(pixel.serial.clone());
            AppStatus::ChosenPhoneAbsent {
                candidate: pixel.model.clone(),
            }
        }
        "chosen_phone_absent_none" => AppStatus::ChosenPhoneAbsent { candidate: None },
        "page_not_opened" => AppStatus::PageNotOpened,
        "page_not_polling" => AppStatus::PageNotPolling,
        "phone_port_taken" => AppStatus::PhonePortTaken,
        "pc_ports_taken" => AppStatus::PcPortsTaken,
        "old_pulso_running" => AppStatus::OldPulsoRunning,
        "unplugged_before_restore" => AppStatus::UnpluggedBeforeRestore,
        "restore_failed" => AppStatus::RestoreFailed,
        "collector_failing" => AppStatus::CollectorFailing,
        "showing" | "status_view" => AppStatus::Showing,
        "connected_page_closed" => AppStatus::ConnectedPageClosed,
        _ => AppStatus::PcOnly,
    };
    if key.ends_with("_late") {
        scenario.age_secs = crate::status::ESCALATE_AFTER_SECS + 5;
    }
    let with_phone = matches!(
        status,
        AppStatus::Unauthorized
            | AppStatus::Offline
            | AppStatus::PageNotOpened
            | AppStatus::PageNotPolling
            | AppStatus::PhonePortTaken
            | AppStatus::RestoreFailed
            | AppStatus::Showing
            | AppStatus::ConnectedPageClosed
    );
    if with_phone {
        scenario.devices = vec![mi.clone()];
        scenario.serial = Some(mi.serial.clone());
    }
    scenario.setup_view = key != "status_view";
    scenario.status = Some(status);
    Some(scenario)
}

/// The phone loop of `--ui-state`: reports one state and waits.
pub struct ScriptedPhone {
    scenario: Scenario,
    details: SharedDetails,
}

impl ScriptedPhone {
    /// A scripted loop for `scenario`.
    pub fn new(scenario: Scenario, details: SharedDetails) -> Self {
        Self { scenario, details }
    }
}

impl PhoneService for ScriptedPhone {
    fn run(&mut self, _port: u16, status: &StatusSender, stop: &StopFlag) {
        if let Ok(mut details) = self.details.lock() {
            details.needs_consent = self.scenario.status.is_none();
            details.devices = self.scenario.devices.clone();
            details.serial = self.scenario.serial.clone();
            details.model = self.scenario.devices.first().and_then(|d| d.model.clone());
            details.candidate = self.scenario.candidate.clone();
        }
        if let Some(state) = &self.scenario.status {
            let _ = status.send(state.clone());
        }
        while !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Keeps the latest report of the main window.
pub fn record_rendered(core: &AppCore, info: Value) {
    if let Ok(mut rendered) = core.probe.rendered.lock() {
        *rendered = Some(info);
    }
}

fn wait_until<T>(timeout: Duration, mut poll: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = poll() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    let items = value.get(key).and_then(Value::as_array);
    let texts = items.into_iter().flatten().filter_map(Value::as_str);
    texts.map(str::to_string).collect()
}

fn side_file(out: &Path, suffix: &str) -> PathBuf {
    let mut name = out.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Starts the self-test on its own thread.
pub fn spawn(app: AppHandle, options: SelftestOptions, tray: String) {
    let spawned = thread::Builder::new()
        .name("pulso-selftest".to_string())
        .spawn(move || run(app, options, tray));
    if let Err(error) = spawned {
        log::error!("the self-test could not start: {error}");
    }
}

fn run(app: AppHandle, options: SelftestOptions, tray: String) {
    let started = Instant::now();
    let core: Arc<AppCore> = app.state::<Arc<AppCore>>().inner().clone();

    // 1. The scripted state is current (and aged when the scenario needs it).
    let scripted = match &core.scenario {
        Some(scenario) => {
            let expected = match &scenario.status {
                Some(status) => Shown::Core(status.clone()),
                None => Shown::NeedsConsent,
            };
            let reached = wait_until(SCRIPT_TIMEOUT, || {
                (core.shown().0 == expected).then_some(())
            });
            if reached.is_some() && scenario.age_secs > 0 {
                core.age_status(Duration::from_secs(scenario.age_secs));
            }
            reached.is_some()
        }
        None => true,
    };

    // 2. The window renders the current state.
    let window_error = window::show_now(&app).err();
    let rendered = match window_error {
        Some(_) => None,
        None => wait_until(RENDER_TIMEOUT, || {
            let expected = crate::ipc::ui_state(&core);
            let latest = core.probe.rendered.lock().ok()?.clone()?;
            let text = latest.get("statusText").and_then(Value::as_str)?;
            (text == expected.status.text).then_some((latest, expected))
        }),
    };
    let ready_ms = started.elapsed().as_millis() as u64;
    let _ = std::fs::write(side_file(&options.out, ".rendered"), b"");
    if options.hold_secs > 0 {
        thread::sleep(Duration::from_secs(options.hold_secs));
    }

    let main_url = app
        .get_webview_window(MAIN_WINDOW)
        .and_then(|window| window.url().ok());
    let bundled = main_url.as_ref().is_some_and(window::is_bundled_origin);
    let webview_version = tauri::webview_version().map_err(|error| error.to_string());

    // 2b. Sending the main window to the dashboard is blocked by the navigation guard (plan
    // 3.6 item 10). The guard runs before any request, so a port is used even when the
    // server is not up in this scenario.
    let navigation_blocked = match (&rendered, app.get_webview_window(MAIN_WINDOW)) {
        (Some(_), Some(main)) => {
            let port = core.port().unwrap_or(8080);
            let _ = main.eval(format!("window.location.href='http://localhost:{port}/'"));
            thread::sleep(Duration::from_millis(700));
            main.url()
                .ok()
                .as_ref()
                .is_some_and(window::is_bundled_origin)
        }
        _ => false,
    };

    // 3. A second webview with the same origin but another label is denied every command.
    let (probe_fragment, probe_error) = match rendered {
        Some(_) => probe(&app),
        None => (None, Some("main window not rendered".to_string())),
    };
    let foreign_calls = core.probe.foreign_calls.load(Ordering::SeqCst);
    let probe_denied = probe_fragment
        .as_deref()
        .is_some_and(|text| text.starts_with("denied"))
        && foreign_calls == 0;

    // 4. Every window is destroyed; the process stays alive with none.
    for (_, window) in app.webview_windows() {
        let _ = window.destroy();
    }
    let left = wait_until(Duration::from_secs(5), || {
        app.webview_windows().is_empty().then_some(0)
    })
    .unwrap_or_else(|| app.webview_windows().len());

    // 5. What the page rendered against what Rust expected.
    let (page, expected) = match &rendered {
        Some((page, expected)) => (page.clone(), Some(expected.clone())),
        None => (Value::Null, None),
    };
    let actions: BTreeSet<String> = strings(&page, "actions").into_iter().collect();
    let view = page.get("view").and_then(Value::as_str).unwrap_or("");
    let missing_setup: Vec<&str> = match view {
        "setup" => SETUP_ACTIONS
            .iter()
            .copied()
            .filter(|a| !actions.contains(*a))
            .collect(),
        _ => Vec::new(),
    };
    let missing_buttons: Vec<String> = expected
        .as_ref()
        .map(|state| {
            let buttons = state
                .status
                .buttons
                .iter()
                .map(|button| button.action.to_string());
            buttons.filter(|action| !actions.contains(action)).collect()
        })
        .unwrap_or_default();
    let rows = strings(&page, "rows");
    let rows_ok = rows == ["tools", "cable", "allow", "page"];
    let key_ok = match &expected {
        Some(state) => page.get("statusKey").and_then(Value::as_str) == Some(state.status.key),
        None => false,
    };
    let csp_inline = page
        .get("cspInlineBlocked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let csp_eval = page
        .get("cspEvalBlocked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dll_policy = crate::dll_policy();

    let flags = json!({
        "scripted_state_reached": scripted,
        "page_rendered_expected_text": rendered.is_some(),
        "status_key_matches": key_ok,
        "checklist_rows": rows_ok,
        "setup_actions_reachable": missing_setup.is_empty(),
        "state_buttons_present": missing_buttons.is_empty(),
        "tray_built": tray == "ok",
        "production_build": !tauri::is_dev(),
        "window_url_is_bundled_origin": bundled,
        "navigation_to_dashboard_blocked": navigation_blocked,
        "probe_window_denied": probe_denied,
        "csp_blocks_inline_script": csp_inline,
        "csp_blocks_eval": csp_eval,
        "all_windows_destroyed": left == 0,
        "dll_policy_not_failed": dll_policy != "failed",
    });
    let ok = flags
        .as_object()
        .is_some_and(|all| all.values().all(|flag| flag.as_bool() == Some(true)));
    let report = json!({
        "selftest_ok": ok,
        "flags": flags,
        "scenario": options.state,
        "expected": expected.as_ref().map(|state| json!({
            "key": state.status.key,
            "text": state.status.text,
            "tray": state.status.tray,
            "view": state.view,
        })),
        "page": page,
        "missing_setup_actions": missing_setup,
        "missing_state_buttons": missing_buttons,
        "window_url": main_url.map(|url| url.to_string()),
        "window_error": window_error,
        "webview_version": webview_version.as_ref().ok(),
        "webview_version_error": webview_version.as_ref().err(),
        "probe": {
            "fragment": probe_fragment,
            "error": probe_error,
            "calls_that_reached_rust": foreign_calls,
        },
        "tray": tray,
        "dll_policy": dll_policy,
        "windows_left_after_destroy": left,
        "ready_after_ms": ready_ms,
        "total_ms": started.elapsed().as_millis() as u64,
        "tauri_version": tauri::VERSION,
        "app_version": env!("CARGO_PKG_VERSION"),
        "target": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        "all_states": SCENARIOS,
        "setup_actions": SETUP_ACTIONS,
    });
    let text = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
    let written = std::fs::write(options.out.as_path(), text).is_ok();
    log::info!("lifecycle: self-test done (ok: {ok})");
    let code = if ok && written { 0 } else { 1 };
    crate::lifecycle::quit_with(&app, code);
}

/// Opens the probe window; returns the fragment its page wrote, or an error.
fn probe(app: &AppHandle) -> (Option<String>, Option<String>) {
    let built = WebviewWindowBuilder::new(app, PROBE_LABEL, WebviewUrl::App("probe.html".into()))
        .title("Pulso probe")
        .inner_size(360.0, 200.0)
        .additional_browser_args(crate::window::BROWSER_ARGS)
        .build();
    let probe = match built {
        Ok(probe) => probe,
        Err(error) => return (None, Some(error.to_string())),
    };
    let fragment = wait_until(PROBE_TIMEOUT, || {
        let url = probe.url().ok()?;
        url.fragment()
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    });
    // Leave time for a wrongly allowed call to reach Rust.
    thread::sleep(Duration::from_millis(500));
    (fragment, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::ActionId;
    use crate::status::{Context, describe};

    #[test]
    fn every_key_has_a_scenario() {
        for key in SCENARIOS {
            let scenario = scenario(key).expect(key);
            assert_eq!(scenario.key, key);
        }
        assert!(scenario("nonsense").is_none());
    }

    #[test]
    fn scenarios_cover_every_described_state() {
        let mut keys = BTreeSet::new();
        for key in SCENARIOS {
            let scenario = scenario(key).expect(key);
            let shown = match scenario.status {
                Some(status) => Shown::Core(status),
                None => Shown::NeedsConsent,
            };
            keys.insert(describe(&shown, &Context::default()).key);
        }
        assert!(!keys.contains("unknown"));
        // 30 scenarios: two escalations, a second "chosen phone absent" and the status
        // view reuse a state, so 26 distinct states are rendered.
        assert_eq!(keys.len(), 26, "{keys:?}");
    }

    #[test]
    fn setup_actions_exist() {
        for action in SETUP_ACTIONS {
            assert!(ActionId::from_name(action).is_some(), "{action}");
        }
        let html = include_str!("../ui/index.html");
        for action in SETUP_ACTIONS {
            let attribute = format!("data-action=\"{action}\"");
            assert!(html.contains(&attribute), "ui/index.html lacks {action}");
        }
    }

    #[test]
    fn side_files() {
        let path = side_file(Path::new("out.json"), ".rendered");
        assert_eq!(path, PathBuf::from("out.json.rendered"));
    }
}

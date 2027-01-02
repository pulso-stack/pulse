//! What each validated `commands::Action` does. Called from `ipc::run_action`, which is an
//! `async` command: it runs on Tauri's async runtime, never on the main thread. Short disk
//! work (config, markers, the support report) is done here; anything long goes to a worker
//! thread or to the phone loop, and UI changes go through `run_on_main_thread` (tray) or
//! worker threads (window).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use pulso_core::config::{Config, PortSetting};
use pulso_core::weather::WeatherSettings;
use pulso_install::UninstallStage;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use crate::app::{self, AppCore};
use crate::commands::{Action, ActionId};
use crate::opener::{self, Target};
use crate::phone_loop::{PhoneCommand, tail};
use crate::status;
use crate::{ai_setup, lifecycle, tray, window};

/// Log lines in the support report (plan 4.3).
const REPORT_LOG_LINES: usize = 50;

/// First and last port of the automatic range (plan 2, "Port").
const PORT_RANGE: (u16, u16) = (8080, 8089);

/// Whether Pulso starts at sign-in: the OS entry when it can be read, else the setting.
pub fn autostart_enabled(config: &Config) -> bool {
    match pulso_install::autostart::is_enabled() {
        Ok(enabled) => enabled,
        Err(_) => config.autostart,
    }
}

/// Turns "start when I sign in" on or off.
pub fn set_autostart(core: &AppCore, on: bool) {
    if let Err(error) = pulso_install::autostart::set_enabled(on) {
        log::warn!("the sign-in entry could not be changed: {error}");
    }
    core.update_config(|config| config.autostart = on);
}

/// The next port of the automatic range after `current`.
fn next_port(current: Option<u16>) -> Option<u16> {
    let (first, last) = PORT_RANGE;
    current.map(|port| match (first..last).contains(&port) {
        true => port + 1,
        false => first + 1,
    })
}

fn pinned_version() -> Option<String> {
    pulso_adb::pin::compiled().ok().map(|pins| pins.version)
}

/// Runs one action; returns text for the window (the support report) when there is one.
pub fn perform(app: &AppHandle, core: &Arc<AppCore>, action: Action) -> Option<String> {
    log::info!("action: {}", action.id().as_str());
    match action {
        Action::Plain(id) => return plain(app, core, id),
        Action::Theme(theme) => {
            core.update_config(|config| {
                config.theme = theme;
                core.cards.set_theme(theme);
            });
        }
        Action::CardOrder(order) => {
            core.update_config(|config| {
                config.card_order = order;
                core.cards.set_order(order);
            });
        }
        Action::ClockShape(shape) => {
            core.update_config(|config| {
                config.clock_shape = shape;
                core.cards.set_clock_shape(shape);
            });
        }
        Action::AiShape(shape) => {
            core.update_config(|config| {
                config.ai_shape = shape;
                core.cards.set_ai_shape(shape);
            });
        }
        Action::CardBoxes(boxes) => {
            core.update_config(|config| {
                config.card_boxes = boxes.clone();
                core.cards.set_boxes(boxes);
            });
        }
        Action::SearchCity(text) => core.weather.search(text),
        Action::PickCity(index) => {
            if let Some(city) = core.weather.take(index) {
                change_weather(core, |weather| {
                    weather.city = Some(city);
                    weather.on = true;
                });
            }
        }
        Action::WeatherSide(side) => change_weather(core, |weather| weather.side = side),
        Action::Switch(ActionId::SetWeatherPhoto, on) => {
            change_weather(core, |weather| weather.plain = !on);
        }
        Action::Switch(ActionId::SetWeather, on) => {
            change_weather(core, |weather| weather.on = on);
        }
        Action::ChoosePhone(serial) => {
            core.update_config(|config| config.serial = Some(serial.clone()));
            core.phone(PhoneCommand::Choose(Some(serial)));
        }
        Action::Switch(ActionId::SetKeepAwake, on) => {
            core.update_config(|config| config.keep_awake = on);
            core.phone(PhoneCommand::SetKeepAwake(on));
        }
        Action::Switch(ActionId::SetKeepLandscape, on) => {
            core.update_config(|config| config.keep_landscape = on);
            core.phone(PhoneCommand::SetKeepLandscape(on));
        }
        Action::Switch(ActionId::SetAutostart, on) => {
            set_autostart(core, on);
            tray::refresh(app);
        }
        Action::Switch(ActionId::SetKeepPhone, on) => {
            core.update_config(|config| config.keep_phone = on);
            core.phone(PhoneCommand::SetKeepPhone(on));
        }
        // The collector follows `core.cards`, so the phone shows the change with its next poll.
        // Both are set under the settings lock, so two quick clicks cannot leave them apart.
        Action::Switch(ActionId::SetCard(card), on) => {
            core.update_config(|config| {
                config.cards.set(card, on);
                core.cards.set(card, on);
            });
        }
        Action::Switch(..) => {}
    }
    None
}

/// Changes the settings of the weather and hands them to the service.
fn change_weather(core: &AppCore, change: impl FnOnce(&mut WeatherSettings)) {
    core.update_config(|config| {
        change(&mut config.weather);
        core.weather.apply(&config.weather);
    });
}

fn plain(app: &AppHandle, core: &Arc<AppCore>, id: ActionId) -> Option<String> {
    match id {
        ActionId::ShowOnPhone => {
            core.phone(PhoneCommand::Show);
        }
        ActionId::PreviewOnPc => match core.port() {
            Some(port) => opener::open(Target::Preview(port)),
            None => log::warn!("preview: the server is not running"),
        },
        ActionId::TryAgain | ActionId::LookForTools => {
            if !core.phone(PhoneCommand::Retry) {
                app::start_services(core);
            }
        }
        ActionId::UseToolsFolder => pick_folder(app, core),
        ActionId::OpenLogFolder => opener::open(Target::Folder(core.paths.log_dir.clone())),
        ActionId::OpenDownloadPage => opener::open(Target::Releases),
        // Only "Get started" (shown with the terms sentence) records consent (plan 3.6 item
        // 12). "Download" reaches users who may never have seen the terms (adb from PATH or
        // the SDK, a failed start): without consent the loop asks for it first.
        ActionId::AcceptTerms => {
            let version = pinned_version();
            core.update_config(|config| config.adb_consent_version = version);
            core.phone(PhoneCommand::ConsentGiven);
        }
        ActionId::DownloadTools => {
            core.phone(PhoneCommand::DownloadTools);
        }
        ActionId::ViewTerms => opener::open(Target::AndroidTerms),
        ActionId::UseAutomaticPhone => {
            core.update_config(|config| config.serial = None);
            core.phone(PhoneCommand::Choose(None));
        }
        ActionId::UseAnotherPort => {
            let next = next_port(core.port());
            core.update_config(|config| {
                config.port = PortSetting::Auto;
                config.last_port = next;
            });
            app::restart_services(core);
        }
        ActionId::OpenHelp => opener::open(Target::Help),
        ActionId::CopyReport => return Some(report(core)),
        ActionId::SkipSetup => core.finish_setup(),
        ActionId::RemoveTools => {
            core.phone(PhoneCommand::RemoveTools);
        }
        ActionId::CodeSigningPolicy => opener::open(Target::SigningPolicy),
        ActionId::OpenWeatherSite => opener::open(Target::Weather),
        ActionId::AiWaitingOn => ai_setup::waiting_on(core),
        ActionId::AiWaitingOff => ai_setup::waiting_off(core),
        ActionId::AiUsageOn => ai_setup::usage_on(core),
        ActionId::AiUsageOff => ai_setup::usage_off(core),
        ActionId::AiCodexOn => ai_setup::codex_on(core),
        ActionId::AiCodexOff => ai_setup::codex_off(core),
        ActionId::AiCodexSessionsOn => ai_setup::codex_sessions_on(core),
        ActionId::AiCodexSessionsOff => ai_setup::codex_sessions_off(core),
        ActionId::AiKiroOn => ai_setup::set_kiro(core, true),
        ActionId::AiKiroOff => ai_setup::set_kiro(core, false),
        ActionId::CloseWindow => {
            core.close_hint_done();
            window::close(app);
        }
        ActionId::Quit => lifecycle::quit(app),
        ActionId::Uninstall => {
            let spawned = thread::Builder::new()
                .name("pulso-uninstall".to_string())
                .spawn(|| match pulso_install::uninstall(UninstallStage::Start) {
                    Ok(()) => log::info!("uninstall: done"),
                    Err(error) => log::warn!("uninstall: {error}"),
                });
            if let Err(error) = spawned {
                log::warn!("uninstall could not start: {error}");
            }
        }
        // These arrive as validated actions with values.
        ActionId::SetTheme
        | ActionId::SetCardOrder
        | ActionId::SetClockShape
        | ActionId::SetAiShape
        | ActionId::SetCardBoxes
        | ActionId::SetWeather
        | ActionId::SetWeatherPhoto
        | ActionId::SearchCity
        | ActionId::PickCity
        | ActionId::SetWeatherSide
        | ActionId::ChoosePhone
        | ActionId::SetKeepAwake
        | ActionId::SetKeepLandscape
        | ActionId::SetAutostart
        | ActionId::SetKeepPhone
        | ActionId::SetCard(_) => {}
    }
    None
}

/// "Use Android tools from a folder...": the native folder picker, without blocking.
fn pick_folder(app: &AppHandle, core: &Arc<AppCore>) {
    let core = Arc::clone(core);
    app.dialog()
        .file()
        .set_title(status::PICK_FOLDER_TITLE)
        .pick_folder(move |picked| {
            let folder = picked.and_then(|path| path.as_path().map(Path::to_path_buf));
            if let Some(folder) = folder {
                log::info!("tools folder picked");
                core.phone(PhoneCommand::UseFolder(folder));
            }
        });
}

/// The newest `.log` file in `dir`.
fn newest_log(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let logs = entries.flatten().filter(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|ext| ext == "log")
    });
    let dated = logs.filter_map(|entry| {
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
        Some((modified, entry.path()))
    });
    dated
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

fn last_lines(text: &str, count: usize) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(count);
    lines[skip..].to_vec()
}

/// Replaces every `secret` (case as written) in `text` with `mask`.
fn hide(text: &mut String, secret: &str, mask: &str) {
    if secret.len() >= 2 && text.contains(secret) {
        *text = text.replace(secret, mask);
    }
}

/// Hides the PC name, the user name and all but the last four characters of each serial.
fn redact(mut text: String, serials: &[String]) -> String {
    for name in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(name) {
            hide(&mut text, &value, "<pc>");
        }
    }
    for name in ["USERNAME", "USER"] {
        if let Ok(value) = std::env::var(name) {
            hide(&mut text, &value, "<user>");
        }
    }
    for serial in serials {
        hide(&mut text, serial, &tail(serial));
    }
    text
}

/// "Copy report for support": versions, state and the last 50 log lines, redacted.
pub fn report(core: &AppCore) -> String {
    let state = crate::ipc::ui_state(core);
    let mut serials: Vec<String> = Vec::new();
    if let Ok(details) = core.details.lock() {
        serials.extend(details.devices.iter().map(|device| device.serial.clone()));
        serials.extend(details.serial.clone());
        serials.extend(details.candidate.clone());
    }
    serials.extend(core.config().serial);
    let webview = tauri::webview_version().unwrap_or_else(|error| format!("unknown ({error})"));
    let mut text = format!(
        "Pulso {} ({}-{})\nWebView: {webview}\nState: {} - {}\nPort: {}\nPhone: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        state.status.key,
        state.status.text,
        state
            .port
            .map_or_else(|| "none".to_string(), |port| port.to_string()),
        state.phone.as_ref().map_or_else(
            || "none".to_string(),
            |phone| format!("{} {}", phone.label, phone.tail)
        ),
    );
    text.push_str(&format!("Log (last {REPORT_LOG_LINES} lines):\n"));
    let log = newest_log(&core.paths.log_dir).and_then(|path| std::fs::read_to_string(path).ok());
    match log {
        Some(log) => {
            for line in last_lines(&log, REPORT_LOG_LINES) {
                text.push_str(line);
                text.push('\n');
            }
        }
        None => text.push_str("(no log file)\n"),
    }
    redact(text, &serials)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_move_inside_the_range() {
        assert_eq!(next_port(Some(8080)), Some(8081));
        assert_eq!(next_port(Some(8088)), Some(8089));
        assert_eq!(next_port(Some(8089)), Some(8081));
        assert_eq!(next_port(Some(9000)), Some(8081));
        assert_eq!(next_port(None), None);
    }

    #[test]
    fn reports_hide_serials() {
        let text = "phone a1b2c3d4 connected; a1b2c3d4 again".to_string();
        let hidden = redact(text, &["a1b2c3d4".to_string()]);
        assert!(!hidden.contains("a1b2c3d4"));
        assert!(hidden.contains("...c3d4"));
    }

    #[test]
    fn last_lines_of_a_log() {
        assert_eq!(last_lines("a\nb\nc\n", 2), ["b", "c"]);
        assert_eq!(last_lines("a", 5), ["a"]);
        assert!(last_lines("", 5).is_empty());
    }
}

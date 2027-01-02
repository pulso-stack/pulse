//! The four Tauri commands of the window (`commands::COMMANDS`). Each one checks again that
//! it was called by the window labelled `main`, on top of the capability file.
//!
//! All four are `#[tauri::command(async)]` with synchronous bodies: Tauri then runs them on its
//! async runtime instead of the main thread, so their disk work (config writes, markers, the
//! support report, later the autostart registry read) never blocks the event loop (plan 3.3).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use pulso_core::cards::Cards;
use pulso_weather::Search;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State, WebviewWindow};

use crate::ai_setup::{self, AiView};
use crate::app::AppCore;
use crate::commands::{Action, ActionId, MAIN_WINDOW};
use crate::phone_loop::tail;
use crate::status::{self, Button, Context, Described, Row};
use crate::{actions, selftest};

/// A phone the user can pick.
#[derive(Debug, Clone, Serialize)]
pub struct PhoneChoice {
    /// Full serial (the value sent back with "choose_phone").
    pub serial: String,
    /// Model, or the serial when the model is not known.
    pub label: String,
    /// Last four characters of the serial (small text).
    pub tail: String,
}

/// The switches and values of the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// "Keep the phone screen on while plugged in".
    pub keep_awake: bool,
    /// "Keep the phone in landscape".
    pub keep_landscape: bool,
    /// "Start Pulso when I sign in".
    pub autostart: bool,
    /// "Leave the phone as it is when Pulso quits".
    pub keep_phone: bool,
    /// The chosen phone, `None` = automatic.
    pub serial_tail: Option<String>,
    /// Browser package, `None` = automatic.
    pub browser: Option<String>,
    /// The cards of the dashboard: true while a card is shown.
    pub cards: Cards,
    /// The order of the cards.
    pub card_order: pulso_core::model::CardOrder,
    /// The shape of the clock with the phone on its side.
    pub clock_shape: pulso_core::model::Shape,
    /// The shape of the AI card with the phone on its side.
    pub ai_shape: pulso_core::model::Shape,
    /// The user's own boxes for the cards.
    pub card_boxes: pulso_core::model::Boxes,
    /// The weather beside the clock.
    pub weather: pulso_core::weather::WeatherSettings,
    /// The shared theme for the window and the dashboard.
    pub theme: pulso_core::model::Theme,
}

/// Everything the window shows, read twice a second.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiState {
    /// The status line, the tray tooltip and the buttons of the state.
    pub status: Described,
    /// `setup` (checklist) or `status`.
    pub view: &'static str,
    /// The setup checklist.
    pub rows: [Row; 4],
    /// "My phone does not show up" is open.
    pub help_panel: bool,
    /// Phones to choose from (two or more ready, or the one candidate).
    pub phones: Vec<PhoneChoice>,
    /// The phone in use: model and serial tail.
    pub phone: Option<PhoneChoice>,
    /// The dashboard port, while the server runs.
    pub port: Option<u16>,
    /// Settings.
    pub settings: Settings,
    /// The "AI coding tools" section.
    pub ai: AiView,
    /// The search for a city and whether the weather arrives.
    pub weather: WeatherView,
    /// Show the "still running" hint.
    pub close_hint: bool,
    /// Running under `--ui-selftest`.
    pub selftest: bool,
    /// The key of the scripted self-test state.
    pub scenario: Option<String>,
    /// `macos` or `windows`.
    pub platform: &'static str,
    /// Pulso's version.
    pub version: &'static str,
}

/// What the window shows of the weather besides its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherView {
    /// The search: `idle`, `running`, `failed` or `found`.
    pub search: &'static str,
    /// What the search found: name and region of each city.
    pub cities: Vec<(String, String)>,
    /// The last requests for the weather failed.
    pub failing: bool,
}

fn weather_view(core: &AppCore) -> WeatherView {
    let (search, cities) = match core.weather.found() {
        Search::Idle => ("idle", Vec::new()),
        Search::Running => ("running", Vec::new()),
        Search::Failed => ("failed", Vec::new()),
        Search::Found(cities) => ("found", cities),
    };
    let cities = cities.into_iter().map(|city| (city.name, city.region));
    WeatherView {
        search,
        cities: cities.collect(),
        failing: core.weather.failing(),
    }
}

/// Answer of `run_action`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ActionReply {
    /// Text for the window (the support report).
    pub text: Option<String>,
}

/// Refuses every window but `main` and counts the refusals for the self-test.
fn check_window(window: &WebviewWindow, core: &AppCore) -> Result<(), String> {
    if window.label() == MAIN_WINDOW {
        return Ok(());
    }
    core.probe.foreign_calls.fetch_add(1, Ordering::SeqCst);
    log::warn!("a command from window {} was refused", window.label());
    Err("denied".to_string())
}

fn choice(device: &pulso_adb::DeviceInfo) -> PhoneChoice {
    PhoneChoice {
        serial: device.serial.clone(),
        label: device.model.clone().unwrap_or_else(|| tail(&device.serial)),
        tail: tail(&device.serial),
    }
}

/// Builds the state of the window.
pub fn ui_state(core: &AppCore) -> UiState {
    let (shown, age) = core.shown();
    let port = core.port();
    let context = Context {
        age_secs: age.as_secs(),
        port,
    };
    let mut described = status::describe(&shown, &context);
    let details = match core.details.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let ready: Vec<PhoneChoice> = details
        .devices
        .iter()
        .filter(|device| device.state == pulso_adb::DeviceState::Device)
        .map(choice)
        .collect();
    let phones = match described.key {
        "choose_phone" => ready,
        "chosen_phone_absent" => {
            let candidate = details.candidate.as_deref();
            ready
                .into_iter()
                .filter(|p| Some(p.serial.as_str()) == candidate)
                .collect()
        }
        _ => Vec::new(),
    };
    // Several phones: each button names its phone (model and serial tail, plan 4.5). The single
    // candidate of "chosen_phone_absent" is already named by the status line.
    let several = described.key == "choose_phone";
    for phone in &phones {
        let label = match several {
            true => format!("{} ({})", phone.label, phone.tail),
            false => status::USE_THIS_PHONE.to_string(),
        };
        described.buttons.push(Button {
            action: ActionId::ChoosePhone.as_str(),
            value: Some(phone.serial.clone()),
            label,
        });
    }
    let phone = details.serial.as_ref().map(|serial| PhoneChoice {
        serial: serial.clone(),
        label: details.model.clone().unwrap_or_else(|| tail(serial)),
        tail: tail(serial),
    });
    let config = core.config();
    let settings = Settings {
        keep_awake: config.keep_awake,
        keep_landscape: config.keep_landscape,
        autostart: actions::autostart_enabled(&config),
        keep_phone: config.keep_phone,
        serial_tail: config.serial.as_deref().map(tail),
        browser: config.browser.clone(),
        cards: config.cards,
        card_order: config.card_order,
        clock_shape: config.clock_shape,
        ai_shape: config.ai_shape,
        card_boxes: config.card_boxes.clone(),
        weather: config.weather.clone(),
        theme: config.theme,
    };
    let view = match core.in_setup() {
        true => "setup",
        false => "status",
    };
    UiState {
        rows: status::checklist(&shown, &context),
        help_panel: status::help_panel_open(&shown, &context),
        status: described,
        view,
        phones,
        phone,
        port,
        settings,
        ai: ai_setup::view(core),
        weather: weather_view(core),
        close_hint: core.close_hint.load(Ordering::SeqCst),
        selftest: core.selftest.is_some(),
        scenario: core
            .scenario
            .as_ref()
            .map(|scenario| scenario.key.to_string()),
        platform: if cfg!(target_os = "macos") {
            "macos"
        } else {
            "windows"
        },
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// The labels of the window (`status::TEXTS`).
#[tauri::command(async)]
pub fn get_texts(
    window: WebviewWindow,
    core: State<'_, Arc<AppCore>>,
) -> Result<Vec<(&'static str, &'static str)>, String> {
    check_window(&window, &core)?;
    Ok(status::TEXTS.to_vec())
}

/// The state of the window.
#[tauri::command(async)]
pub fn get_state(window: WebviewWindow, core: State<'_, Arc<AppCore>>) -> Result<UiState, String> {
    check_window(&window, &core)?;
    Ok(ui_state(&core))
}

/// One user action: the name and value are validated into `commands::Action` first.
#[tauri::command(async)]
pub fn run_action(
    app: AppHandle,
    window: WebviewWindow,
    core: State<'_, Arc<AppCore>>,
    action: String,
    value: Option<String>,
) -> Result<ActionReply, String> {
    check_window(&window, &core)?;
    let action =
        Action::parse(&action, value.as_deref()).map_err(|error| error.as_str().to_string())?;
    let text = actions::perform(&app, core.inner(), action);
    Ok(ActionReply { text })
}

/// What the window rendered (the self-test compares it with the expected state).
#[tauri::command(async)]
pub fn report_rendered(
    window: WebviewWindow,
    core: State<'_, Arc<AppCore>>,
    info: Value,
) -> Result<(), String> {
    check_window(&window, &core)?;
    selftest::record_rendered(&core, info);
    Ok(())
}

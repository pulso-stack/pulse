//! The fixed command set of the window (plan 3.6 item 10).
//!
//! The webview can call exactly the four Tauri commands named in [`COMMANDS`]; `build.rs`
//! declares the same list through `AppManifest::commands`, so each one needs an explicit
//! permission, and `capabilities/main.json` grants them to the window labelled `main` only.
//! Every user action goes through `run_action`, whose name and value are validated here into
//! the closed enum [`Action`] before anything happens. Unknown names and malformed values are
//! refused.

use pulso_core::model::{Boxes, Card, CardOrder, Shape, Theme};
use pulso_core::validate;
use pulso_core::weather::WeatherSide;
use serde::Deserialize;

/// The Tauri commands of the app. Keep in sync with `build.rs` and `capabilities/main.json`
/// (a unit test checks both files).
#[cfg(test)]
const COMMANDS: [&str; 4] = ["get_texts", "get_state", "run_action", "report_rendered"];

/// The only window label that may call a command; checked again in Rust.
pub const MAIN_WINDOW: &str = "main";

/// Longest action name or value accepted from the webview.
const MAX_INPUT: usize = 64;

/// Longest value of `set_card_boxes`: eight cards in two directions are less than 700 characters.
const MAX_BOXES: usize = 1024;

/// Name of an action, without its value: what a button in the window is wired to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionId {
    /// Open the dashboard on the phone now.
    ShowOnPhone,
    /// Open `http://localhost:<port>` in the PC's default browser.
    PreviewOnPc,
    /// Retry what failed.
    TryAgain,
    /// Pick a folder that holds Google's Android tools.
    UseToolsFolder,
    /// Open the folder with Pulso's log files.
    OpenLogFolder,
    /// Open the page where a newer Pulso can be downloaded.
    OpenDownloadPage,
    /// Download the Android tools (again).
    DownloadTools,
    /// "Get started": accept the Android SDK terms and download the tools.
    AcceptTerms,
    /// Open the Android SDK terms.
    ViewTerms,
    /// Use the phone with this serial (value: serial).
    ChoosePhone,
    /// Choose the phone automatically.
    UseAutomaticPhone,
    /// Move the dashboard to another port.
    UseAnotherPort,
    /// Open the help page.
    OpenHelp,
    /// Build the support report (returned to the window, which copies it).
    CopyReport,
    /// Leave the setup view and use Pulso on this PC only.
    SkipSetup,
    /// "Keep the phone screen on while plugged in" (value: on/off).
    SetKeepAwake,
    /// "Keep the phone in landscape" (value: on/off).
    SetKeepLandscape,
    /// "Start Pulso when I sign in" (value: on/off).
    SetAutostart,
    /// "Leave the phone as it is when Pulso quits" (value: on/off).
    SetKeepPhone,
    /// Look for the Android tools again.
    LookForTools,
    /// Remove the Android tools Pulso downloaded.
    RemoveTools,
    /// Open the code signing policy.
    CodeSigningPolicy,
    /// Close the window (after the "still running" hint).
    CloseWindow,
    /// Quit Pulso.
    Quit,
    /// Remove Pulso from this Mac (M7/M8).
    Uninstall,
    /// "Turn on" in AI coding tools: add Pulso's hook to Claude Code's settings.
    AiWaitingOn,
    /// "Turn off" in AI coding tools: remove Pulso's hook entries.
    AiWaitingOff,
    /// "Turn on" usage limits: make Pulso's bridge Claude Code's status line.
    AiUsageOn,
    /// "Turn off" usage limits: put the user's status line back.
    AiUsageOff,
    /// "Turn on" Codex usage limits: Pulso starts reading Codex's session logs.
    AiCodexOn,
    /// "Turn off" Codex usage limits: Pulso stops reading them.
    AiCodexOff,
    /// "Turn on" Codex's sessions: Pulso starts reading the task events in Codex's logs.
    AiCodexSessionsOn,
    /// "Turn off" Codex's sessions: Pulso stops reading them.
    AiCodexSessionsOff,
    /// Start reading local Kiro sessions.
    AiKiroOn,
    /// Stop reading Kiro sessions.
    AiKiroOff,
    /// Show or hide one card of the dashboard (value: on/off).
    SetCard(Card),
    /// Pick one built-in theme.
    SetTheme,
    /// Put the cards of the dashboard in another order (value: every card name, with commas).
    SetCardOrder,
    /// Choose the shape of the clock with the phone on its side (value: `tall` or `wide`).
    SetClockShape,
    /// Choose the shape of the AI card with the phone on its side (value: `tall` or `wide`).
    SetAiShape,
    /// Put the cards in the user's own boxes (value: [`Boxes`] in JSON; `{}` is none).
    SetCardBoxes,
    /// The weather beside the clock, on or off.
    SetWeather,
    /// The photo of the sky behind the clock, on or off.
    SetWeatherPhoto,
    /// Search cities by name (value: the text).
    SearchCity,
    /// Take a city of the last search (value: its place in the list, from 0).
    PickCity,
    /// Where the weather is in a wide clock card (value: `date` or `right`).
    SetWeatherSide,
    /// Open the site of the weather service.
    OpenWeatherSite,
}

/// Every action and its wire name, in the order the tests check them.
pub const ACTIONS: [(ActionId, &str); 55] = [
    (ActionId::SetTheme, "set_theme"),
    (ActionId::ShowOnPhone, "show_on_phone"),
    (ActionId::PreviewOnPc, "preview_on_pc"),
    (ActionId::TryAgain, "try_again"),
    (ActionId::UseToolsFolder, "use_tools_folder"),
    (ActionId::OpenLogFolder, "open_log_folder"),
    (ActionId::OpenDownloadPage, "open_download_page"),
    (ActionId::DownloadTools, "download_tools"),
    (ActionId::AcceptTerms, "accept_terms"),
    (ActionId::ViewTerms, "view_terms"),
    (ActionId::ChoosePhone, "choose_phone"),
    (ActionId::UseAutomaticPhone, "use_automatic_phone"),
    (ActionId::UseAnotherPort, "use_another_port"),
    (ActionId::OpenHelp, "open_help"),
    (ActionId::CopyReport, "copy_report"),
    (ActionId::SkipSetup, "skip_setup"),
    (ActionId::SetKeepAwake, "set_keep_awake"),
    (ActionId::SetKeepLandscape, "set_keep_landscape"),
    (ActionId::SetAutostart, "set_autostart"),
    (ActionId::SetKeepPhone, "set_keep_phone"),
    (ActionId::LookForTools, "look_for_tools"),
    (ActionId::RemoveTools, "remove_tools"),
    (ActionId::CodeSigningPolicy, "code_signing_policy"),
    (ActionId::CloseWindow, "close_window"),
    (ActionId::Quit, "quit"),
    (ActionId::Uninstall, "uninstall"),
    (ActionId::AiWaitingOn, "ai_waiting_on"),
    (ActionId::AiWaitingOff, "ai_waiting_off"),
    (ActionId::AiUsageOn, "ai_usage_on"),
    (ActionId::AiUsageOff, "ai_usage_off"),
    (ActionId::AiCodexOn, "ai_codex_on"),
    (ActionId::AiCodexOff, "ai_codex_off"),
    (ActionId::AiCodexSessionsOn, "ai_codex_sessions_on"),
    (ActionId::AiCodexSessionsOff, "ai_codex_sessions_off"),
    (ActionId::AiKiroOn, "ai_kiro_on"),
    (ActionId::AiKiroOff, "ai_kiro_off"),
    (ActionId::SetCard(Card::Clock), "set_card_clock"),
    (ActionId::SetCard(Card::Ai), "set_card_ai"),
    (ActionId::SetCard(Card::Cpu), "set_card_cpu"),
    (ActionId::SetCard(Card::Ram), "set_card_ram"),
    (ActionId::SetCard(Card::Gpu), "set_card_gpu"),
    (ActionId::SetCard(Card::Net), "set_card_net"),
    (ActionId::SetCard(Card::Processes), "set_card_processes"),
    (ActionId::SetCard(Card::Disks), "set_card_disks"),
    (ActionId::SetCard(Card::Weather), "set_card_weather"),
    (ActionId::SetCardOrder, "set_card_order"),
    (ActionId::SetClockShape, "set_clock_shape"),
    (ActionId::SetAiShape, "set_ai_shape"),
    (ActionId::SetCardBoxes, "set_card_boxes"),
    (ActionId::SetWeather, "set_weather"),
    (ActionId::SetWeatherPhoto, "set_weather_photo"),
    (ActionId::SearchCity, "search_city"),
    (ActionId::PickCity, "pick_city"),
    (ActionId::SetWeatherSide, "set_weather_side"),
    (ActionId::OpenWeatherSite, "open_weather_site"),
];

impl ActionId {
    /// The name the window uses for this action.
    pub fn as_str(self) -> &'static str {
        let found = ACTIONS.iter().find(|(id, _)| *id == self);
        found.map(|(_, name)| *name).unwrap_or("")
    }

    /// The action with this wire name.
    pub fn from_name(name: &str) -> Option<Self> {
        let found = ACTIONS.iter().find(|(_, known)| *known == name);
        found.map(|(id, _)| *id)
    }
}

/// A validated user action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// An action without a value.
    Plain(ActionId),
    /// Use the phone with this serial (grammar-checked).
    ChoosePhone(String),
    /// Turn a switch on or off: one of the four settings, or a card of the dashboard.
    Switch(ActionId, bool),
    /// Apply a built-in appearance.
    Theme(Theme),
    /// The new order of the cards.
    CardOrder(CardOrder),
    /// The new shape of the clock.
    ClockShape(Shape),
    /// The new shape of the AI card.
    AiShape(Shape),
    /// The new boxes of the cards.
    CardBoxes(Boxes),
    /// The name of a city to search for.
    SearchCity(String),
    /// A city of the last search.
    PickCity(usize),
    /// The new side of the weather.
    WeatherSide(WeatherSide),
}

/// Why the window's request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionError {
    /// The name is not one of [`ACTIONS`].
    Unknown,
    /// The value is missing, unexpected or fails its grammar.
    BadValue,
}

impl ActionError {
    /// Short text returned to the window (never shown to the user).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown action",
            Self::BadValue => "invalid value",
        }
    }
}

fn switch_value(value: Option<&str>) -> Result<bool, ActionError> {
    match value {
        Some("on") => Ok(true),
        Some("off") => Ok(false),
        _ => Err(ActionError::BadValue),
    }
}

impl Action {
    /// Validates a request from the window: a known name and the value that name needs.
    pub fn parse(name: &str, value: Option<&str>) -> Result<Self, ActionError> {
        if name.len() > MAX_INPUT {
            return Err(ActionError::BadValue);
        }
        let id = ActionId::from_name(name);
        let longest = match id {
            Some(ActionId::SetCardBoxes) => MAX_BOXES,
            _ => MAX_INPUT,
        };
        if value.is_some_and(|text| text.len() > longest) {
            return Err(ActionError::BadValue);
        }
        let id = id.ok_or(ActionError::Unknown)?;
        match id {
            ActionId::SetTheme => {
                let name = value.ok_or(ActionError::BadValue)?;
                let input = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name);
                Theme::deserialize(input)
                    .map(Self::Theme)
                    .map_err(|_| ActionError::BadValue)
            }
            ActionId::SetCardOrder => value
                .and_then(CardOrder::from_names)
                .map(Self::CardOrder)
                .ok_or(ActionError::BadValue),
            ActionId::SetClockShape => value
                .and_then(Shape::from_name)
                .map(Self::ClockShape)
                .ok_or(ActionError::BadValue),
            ActionId::SetAiShape => value
                .and_then(Shape::from_name)
                .map(Self::AiShape)
                .ok_or(ActionError::BadValue),
            ActionId::SetCardBoxes => value
                .and_then(|text| serde_json::from_str(text).ok())
                .map(Self::CardBoxes)
                .ok_or(ActionError::BadValue),
            ActionId::SearchCity => value
                .map(str::trim)
                .filter(|text| text.chars().count() >= 2 && !text.chars().any(char::is_control))
                .map(|text| Self::SearchCity(text.to_string()))
                .ok_or(ActionError::BadValue),
            ActionId::PickCity => value
                .and_then(|text| text.parse().ok())
                .map(Self::PickCity)
                .ok_or(ActionError::BadValue),
            ActionId::SetWeatherSide => value
                .and_then(WeatherSide::from_name)
                .map(Self::WeatherSide)
                .ok_or(ActionError::BadValue),
            ActionId::ChoosePhone => match value {
                Some(serial) if validate::is_valid_serial(serial) => {
                    Ok(Self::ChoosePhone(serial.to_string()))
                }
                _ => Err(ActionError::BadValue),
            },
            ActionId::SetKeepAwake
            | ActionId::SetKeepLandscape
            | ActionId::SetAutostart
            | ActionId::SetKeepPhone
            | ActionId::SetWeather
            | ActionId::SetWeatherPhoto
            | ActionId::SetCard(_) => Ok(Self::Switch(id, switch_value(value)?)),
            _ if value.is_some() => Err(ActionError::BadValue),
            _ => Ok(Self::Plain(id)),
        }
    }

    /// The name of this action.
    pub fn id(&self) -> ActionId {
        match self {
            Self::Plain(id) | Self::Switch(id, _) => *id,
            Self::ChoosePhone(_) => ActionId::ChoosePhone,
            Self::Theme(_) => ActionId::SetTheme,
            Self::CardOrder(_) => ActionId::SetCardOrder,
            Self::ClockShape(_) => ActionId::SetClockShape,
            Self::AiShape(_) => ActionId::SetAiShape,
            Self::CardBoxes(_) => ActionId::SetCardBoxes,
            Self::SearchCity(_) => ActionId::SearchCity,
            Self::PickCity(_) => ActionId::PickCity,
            Self::WeatherSide(_) => ActionId::SetWeatherSide,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_round_trip() {
        for (index, (id, name)) in ACTIONS.iter().enumerate() {
            assert_eq!(id.as_str(), *name);
            assert_eq!(ActionId::from_name(name), Some(*id));
            let later = &ACTIONS[index + 1..];
            assert!(later.iter().all(|(other, n)| other != id && n != name));
        }
    }

    #[test]
    fn plain_actions() {
        let quit = Action::parse("quit", None);
        assert_eq!(quit, Ok(Action::Plain(ActionId::Quit)));
        assert_eq!(
            Action::parse("quit", Some("now")),
            Err(ActionError::BadValue)
        );
        let on = Action::parse("ai_waiting_on", None);
        assert_eq!(on, Ok(Action::Plain(ActionId::AiWaitingOn)));
        let off = Action::parse("ai_waiting_off", Some("now"));
        assert_eq!(off, Err(ActionError::BadValue));
        assert_eq!(Action::parse("rm -rf", None), Err(ActionError::Unknown));
        assert_eq!(Action::parse("Quit", None), Err(ActionError::Unknown));
        assert_eq!(Action::parse("", None), Err(ActionError::Unknown));
        let long = "x".repeat(MAX_INPUT + 1);
        assert_eq!(Action::parse(&long, None), Err(ActionError::BadValue));
    }

    #[test]
    fn values_are_validated() {
        let chosen = Action::parse("choose_phone", Some("a1b2c3d4"));
        assert_eq!(chosen, Ok(Action::ChoosePhone("a1b2c3d4".to_string())));
        let bad = Action::parse("choose_phone", Some("a1b2c3d4; reboot"));
        assert_eq!(bad, Err(ActionError::BadValue));
        assert_eq!(
            Action::parse("choose_phone", None),
            Err(ActionError::BadValue)
        );

        let on = Action::parse("set_keep_awake", Some("on"));
        assert_eq!(on, Ok(Action::Switch(ActionId::SetKeepAwake, true)));
        let on = Action::parse("set_keep_landscape", Some("on"));
        assert_eq!(on, Ok(Action::Switch(ActionId::SetKeepLandscape, true)));
        let off = Action::parse("set_keep_landscape", Some("off"));
        assert_eq!(off, Ok(Action::Switch(ActionId::SetKeepLandscape, false)));
        let bare = Action::parse("set_keep_landscape", None);
        assert_eq!(bare, Err(ActionError::BadValue));
        let turned = Action::parse("set_keep_landscape", Some("1"));
        assert_eq!(turned, Err(ActionError::BadValue));
        let off = Action::parse("set_autostart", Some("off"));
        assert_eq!(off, Ok(Action::Switch(ActionId::SetAutostart, false)));
        let yes = Action::parse("set_keep_phone", Some("yes"));
        assert_eq!(yes, Err(ActionError::BadValue));
        assert_eq!(
            Action::parse("set_keep_phone", None),
            Err(ActionError::BadValue)
        );
    }

    #[test]
    fn themes_are_closed_and_have_matching_buttons() {
        let html = include_str!("../ui/index.html");
        for name in [
            "classic",
            "aurora",
            "orbita",
            "serra",
            "terminal",
            "blocos",
            "blueprint",
            "transit",
            "hifi",
            "riso",
        ] {
            let action = Action::parse("set_theme", Some(name)).unwrap();
            assert_eq!(action.id(), ActionId::SetTheme);
            assert!(html.contains(&format!("data-action=\"set_theme\" data-value=\"{name}\"")));
        }
        for value in [None, Some(""), Some("Aurora"), Some("custom.css")] {
            assert_eq!(
                Action::parse("set_theme", value),
                Err(ActionError::BadValue)
            );
        }
    }

    #[test]
    fn every_card_has_a_switch() {
        let html = include_str!("../ui/index.html");
        let script = include_str!("../ui/app.js");
        for card in Card::ALL {
            let name = format!("set_card_{}", card.as_str());
            let id = ActionId::SetCard(card);
            assert_eq!(id.as_str(), name);
            let off = Action::parse(&name, Some("off"));
            assert_eq!(off, Ok(Action::Switch(id, false)));
            let on = Action::parse(&name, Some("on"));
            assert_eq!(on, Ok(Action::Switch(id, true)));
            assert_eq!(Action::parse(&name, None), Err(ActionError::BadValue));
            let checkbox = format!("<input type=\"checkbox\" data-action=\"{name}\">");
            assert_eq!(html.matches(checkbox.as_str()).count(), 1, "{name}");
        }
        let unknown = Action::parse("set_card_battery", Some("off"));
        assert_eq!(unknown, Err(ActionError::Unknown));
        // The window reads the state of every card switch from `settings.cards`.
        assert!(script.contains("setChecked('set_card_' + name, next.settings.cards[name]);"));
    }

    #[test]
    fn a_card_order_names_every_card_once() {
        let names: Vec<&str> = Card::ALL.iter().map(|card| card.as_str()).collect();
        let original = names.join(",");
        assert!(original.len() <= MAX_INPUT);
        let parsed = Action::parse("set_card_order", Some(&original));
        assert_eq!(parsed, Ok(Action::CardOrder(CardOrder::default())));
        let turned: Vec<&str> = names.iter().rev().copied().collect();
        let action = Action::parse("set_card_order", Some(&turned.join(","))).unwrap();
        assert_eq!(action.id(), ActionId::SetCardOrder);
        for bad in [None, Some(""), Some("cpu"), Some("cpu,cpu"), Some("on")] {
            let refused = Action::parse("set_card_order", bad);
            assert_eq!(refused, Err(ActionError::BadValue));
        }
        // The window has one row with a handle for each card, in the original order, and the
        // button that restores this order.
        let html = include_str!("../ui/index.html");
        let rows: Vec<&str> = html
            .split("class=\"card-row\" data-card=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert_eq!(rows, names);
        assert_eq!(html.matches("class=\"grip\"").count(), names.len());
        let button = format!("data-action=\"set_card_order\" data-value=\"{original}\"");
        assert_eq!(html.matches(button.as_str()).count(), 1);
    }

    #[test]
    fn the_shapes_are_closed_and_have_matching_buttons() {
        let html = include_str!("../ui/index.html");
        for (name, shape) in [("tall", Shape::Tall), ("wide", Shape::Wide)] {
            let clock = Action::parse("set_clock_shape", Some(name));
            assert_eq!(clock, Ok(Action::ClockShape(shape)));
            let ai = Action::parse("set_ai_shape", Some(name));
            assert_eq!(ai, Ok(Action::AiShape(shape)));
            for action in ["set_clock_shape", "set_ai_shape"] {
                let button = format!("data-action=\"{action}\" data-value=\"{name}\"");
                assert_eq!(html.matches(button.as_str()).count(), 1);
            }
        }
        for action in ["set_clock_shape", "set_ai_shape"] {
            for bad in [None, Some(""), Some("Wide"), Some("on")] {
                let refused = Action::parse(action, bad);
                assert_eq!(refused, Err(ActionError::BadValue));
            }
        }
    }

    #[test]
    fn card_boxes_are_checked_and_have_room_for_every_card() {
        let none = Action::parse("set_card_boxes", Some("{}"));
        assert_eq!(none, Ok(Action::CardBoxes(Boxes::default())));
        // The longest text the window can send.
        let side: Vec<String> = Card::ALL
            .iter()
            .map(|card| format!("\"{}\":[5000,5000,5000,5000]", card.as_str()))
            .collect();
        let side = side.join(",");
        let text = format!("{{\"landscape\":{{{side}}},\"portrait\":{{{side}}}}}");
        assert!(text.len() > MAX_INPUT && text.len() <= MAX_BOXES);
        let action = Action::parse("set_card_boxes", Some(&text)).unwrap();
        assert_eq!(action.id(), ActionId::SetCardBoxes);
        let spaces = " ".repeat(MAX_BOXES);
        let long = format!("{{}}{spaces}");
        for bad in [
            None,
            Some(""),
            Some("null"),
            Some(r#"{"landscape":{"cpu":[6000,0,5000,5000]}}"#),
            Some(long.as_str()),
        ] {
            let refused = Action::parse("set_card_boxes", bad);
            assert_eq!(refused, Err(ActionError::BadValue));
        }
        // No other action takes a long value.
        assert_eq!(
            Action::parse("set_card_order", Some(&text)),
            Err(ActionError::BadValue)
        );
        assert!(
            include_str!("../ui/app.js").contains("run('set_card_boxes', JSON.stringify(boxes))")
        );
    }

    #[test]
    fn weather_values_are_checked() {
        let search = Action::parse("search_city", Some("  São Paulo "));
        assert_eq!(search, Ok(Action::SearchCity("São Paulo".to_string())));
        assert_eq!(
            Action::parse("pick_city", Some("0")),
            Ok(Action::PickCity(0))
        );
        let side = Action::parse("set_weather_side", Some("right"));
        assert_eq!(side, Ok(Action::WeatherSide(WeatherSide::Right)));
        let on = Action::parse("set_weather", Some("on"));
        assert_eq!(on, Ok(Action::Switch(ActionId::SetWeather, true)));
        let photo = Action::parse("set_weather_photo", Some("off"));
        assert_eq!(photo, Ok(Action::Switch(ActionId::SetWeatherPhoto, false)));
        let long = "x".repeat(MAX_INPUT + 1);
        for (name, bad) in [
            ("search_city", ""),
            ("search_city", " x "),
            ("search_city", "a\nb"),
            ("search_city", long.as_str()),
            ("pick_city", "-1"),
            ("pick_city", "first"),
            ("set_weather_side", "left"),
            ("set_weather", "yes"),
        ] {
            assert_eq!(Action::parse(name, Some(bad)), Err(ActionError::BadValue));
        }
    }

    #[test]
    fn build_script_and_capability_list_the_same_commands() {
        let build = include_str!("../build.rs");
        let capability = include_str!("../capabilities/main.json");
        for command in COMMANDS {
            assert!(
                build.contains(&format!("\"{command}\"")),
                "build.rs lacks {command}"
            );
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(
                capability.contains(&permission),
                "capability lacks {permission}"
            );
        }
        assert!(capability.contains("\"windows\": [\"main\"]"));
        assert!(!capability.contains("\"remote\""));
    }
}

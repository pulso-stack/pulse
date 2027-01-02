//! Settings (`config.json`, plan section 2 "Config").
//!
//! The file is JSON with exactly the keys of `Config`. A missing key takes its default value,
//! an unknown key or an invalid value makes the whole file invalid (nothing is repaired
//! silently). Saving writes a temporary file beside the target and renames it over it, so a
//! crash never leaves half a file.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::atomic;
use crate::cards::Cards;
use crate::error::CoreError;
use crate::model::{Boxes, CardOrder, Shape, Theme};
use crate::validate::{is_valid_package, is_valid_port, is_valid_serial, is_valid_version};
use crate::weather::WeatherSettings;

/// Name of the settings file inside `AppPaths::config_dir`.
pub const CONFIG_FILE_NAME: &str = "config.json";

/// Largest settings file that is read.
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// Which port the dashboard is served on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortSetting {
    /// The port used last time, else 8080, else the next free port in 8081..=8089.
    #[default]
    Auto,
    /// Exactly this port; no fallback.
    Fixed(u16),
}

impl PortSetting {
    /// The fixed port, or `None` for "auto".
    pub fn fixed(self) -> Option<u16> {
        match self {
            Self::Auto => None,
            Self::Fixed(port) => Some(port),
        }
    }
}

/// How `port` appears in the file: the text `"auto"` or a number.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawPort {
    Number(u64),
    Text(String),
}

impl RawPort {
    fn into_setting(self) -> Result<PortSetting, String> {
        match self {
            Self::Text(text) if text == "auto" => Ok(PortSetting::Auto),
            Self::Text(text) => Err(format!("port cannot be \"{text}\"")),
            Self::Number(number) => match u16::try_from(number) {
                Ok(port) if is_valid_port(port) => Ok(PortSetting::Fixed(port)),
                _ => Err(format!("port {number} is outside 1024..=65535")),
            },
        }
    }
}

impl Serialize for PortSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Fixed(port) => serializer.serialize_u16(*port),
        }
    }
}

impl<'de> Deserialize<'de> for PortSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawPort::deserialize(deserializer)?;
        raw.into_setting().map_err(D::Error::custom)
    }
}

/// User settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Port choice.
    pub port: PortSetting,
    /// Port used by the last run (kept so the tab left open on the phone keeps working).
    pub last_port: Option<u16>,
    /// Serial of the chosen phone; `None` means automatic.
    pub serial: Option<String>,
    /// Package name of the browser to open on the phone; `None` means automatic.
    pub browser: Option<String>,
    /// Keep the phone screen on while plugged in.
    pub keep_awake: bool,
    /// Keep the phone in landscape while Pulso uses it (auto-rotate off, one quarter turn).
    pub keep_landscape: bool,
    /// Leave the phone as it is on quit (no restore).
    pub keep_phone: bool,
    /// Start Pulso when the user signs in.
    pub autostart: bool,
    /// Platform-tools version whose download terms the user accepted.
    pub adb_consent_version: Option<String>,
    /// "Show when Claude Code is waiting for you" is on: the hook records events and the
    /// collector shows them (`crate::ai`). Claude Code sessions that are already running may
    /// keep calling the hook after "Turn off"; while this is false the hook records nothing.
    pub ai_waiting: bool,
    /// "Show Claude Code's usage limits" is on: the status line bridge stores the numbers and
    /// the collector shows them.
    pub ai_usage: bool,
    /// "Show Codex's usage limits" is on: only then does Pulso read the limits in Codex's logs.
    pub ai_codex: bool,
    /// "Show what Codex is doing" is on: only then does Pulso read the task events in those logs.
    pub ai_codex_sessions: bool,
    /// Read Kiro's local sessions and reported turn credits.
    pub ai_kiro: bool,
    /// Which cards the dashboard shows (`Cards`: all but Top processes until the user changes it).
    pub cards: Cards,
    /// The order of the cards on the dashboard; left out of the file while it is the original one.
    #[serde(skip_serializing_if = "CardOrder::is_original")]
    pub card_order: CardOrder,
    /// The shape of the clock with the phone on its side; left out of the file while it is tall.
    #[serde(skip_serializing_if = "Shape::is_tall")]
    pub clock_shape: Shape,
    /// The shape of the AI card with the phone on its side; left out of the file while it is wide.
    #[serde(skip_serializing_if = "Shape::is_wide")]
    pub ai_shape: Shape,
    /// The user's own boxes for the cards; left out of the file while the page arranges them.
    #[serde(skip_serializing_if = "Boxes::is_empty")]
    pub card_boxes: Boxes,
    /// The weather beside the clock; left out of the file until the user touches it.
    #[serde(skip_serializing_if = "WeatherSettings::is_untouched")]
    pub weather: WeatherSettings,
    /// Width and height of the Pulso window, when the user changed them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[u16; 2]>,
    /// The built-in theme for the window and dashboard.
    #[serde(skip_serializing_if = "Theme::is_classic")]
    pub theme: Theme,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: PortSetting::Auto,
            last_port: None,
            serial: None,
            browser: None,
            keep_awake: true,
            keep_landscape: false,
            keep_phone: false,
            autostart: true,
            adb_consent_version: None,
            ai_waiting: false,
            ai_usage: false,
            ai_codex: false,
            ai_codex_sessions: false,
            ai_kiro: false,
            cards: Cards::default(),
            card_order: CardOrder::default(),
            clock_shape: Shape::Tall,
            ai_shape: Shape::Wide,
            card_boxes: Boxes::default(),
            weather: WeatherSettings::default(),
            window_size: None,
            theme: Theme::Classic,
        }
    }
}

impl Config {
    /// Checks every value against its grammar; the error names the first bad setting.
    pub fn validate(&self) -> Result<(), CoreError> {
        let fixed_port = self.port.fixed();
        if fixed_port.is_some_and(|port| !is_valid_port(port)) {
            return invalid("port");
        }
        if self.last_port.is_some_and(|port| !is_valid_port(port)) {
            return invalid("last_port");
        }
        let serial = self.serial.as_deref();
        if serial.is_some_and(|serial| !is_valid_serial(serial)) {
            return invalid("serial");
        }
        let browser = self.browser.as_deref();
        if browser.is_some_and(|package| !is_valid_package(package)) {
            return invalid("browser");
        }
        let consent = self.adb_consent_version.as_deref();
        if consent.is_some_and(|version| !is_valid_version(version)) {
            return invalid("adb_consent_version");
        }
        Ok(())
    }

    /// Parses and validates the text of a settings file.
    pub fn from_json(text: &str) -> Result<Self, CoreError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // A derived struct would also accept a JSON array: the file must be one object.
        let value: serde_json::Value = serde_json::from_str(text)?;
        if !value.is_object() {
            return invalid("the settings file must hold one JSON object");
        }
        // The same for the cards: a list of true and false would be read by position.
        if value.get("cards").is_some_and(|cards| !cards.is_object()) {
            return invalid("cards");
        }
        let config: Self = serde_json::from_value(value)?;
        config.validate()?;
        Ok(config)
    }

    /// The text of the settings file for these settings.
    pub fn to_json(&self) -> Result<String, CoreError> {
        self.validate()?;
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Reads the settings file. A file that does not exist gives the default settings; a file
    /// that cannot be read, is too large or is invalid is an error.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(CoreError::Io(error)),
        };
        let mut text = String::new();
        let mut limited = file.take(MAX_CONFIG_BYTES + 1);
        limited.read_to_string(&mut text)?;
        if text.len() as u64 > MAX_CONFIG_BYTES {
            return invalid("the settings file is too large");
        }
        Self::from_json(&text)
    }

    /// Writes the settings file atomically: a temporary file in the same folder is written,
    /// flushed to disk and renamed over `path`. The folder is created when it is missing.
    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        let text = self.to_json()?;
        let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Some(folder) = folder {
            fs::create_dir_all(folder)?;
        }
        atomic::write_atomically(path, text.as_bytes(), None).map_err(CoreError::Io)
    }
}

fn invalid<T>(what: &str) -> Result<T, CoreError> {
    Err(CoreError::InvalidConfig(what.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Card;
    use std::path::PathBuf;

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!("pulso-core-config-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn is_invalid(result: Result<Config, CoreError>, what: &str) -> bool {
        matches!(result, Err(CoreError::InvalidConfig(s)) if s == what)
    }

    #[test]
    fn the_default_file_has_every_key() {
        let text = Config::default().to_json().unwrap();
        let expected = "{\n  \"port\": \"auto\",\n  \"last_port\": null,\n  \"serial\": null,\n  \
            \"browser\": null,\n  \"keep_awake\": true,\n  \"keep_landscape\": false,\n  \
            \"keep_phone\": false,\n  \
            \"autostart\": true,\n  \"adb_consent_version\": null,\n  \"ai_waiting\": false,\n  \"ai_usage\": false,\n  \"ai_codex\": false,\n  \"ai_codex_sessions\": false,\n  \
            \"ai_kiro\": false,\n  \"cards\": {\n    \"clock\": true,\n    \"ai\": true,\n    \"cpu\": true,\n    \
            \"ram\": true,\n    \"gpu\": true,\n    \"net\": true,\n    \"processes\": false,\n    \"disks\": true,\n    \"weather\": false\n  }\n}\n";
        assert_eq!(text, expected);
        assert_eq!(Config::from_json(&text).unwrap(), Config::default());
    }

    #[test]
    fn settings_round_trip() {
        let config = Config {
            port: PortSetting::Fixed(9090),
            last_port: Some(8081),
            serial: Some("a1b2c3d4".to_string()),
            browser: Some("com.android.chrome".to_string()),
            keep_awake: false,
            keep_landscape: true,
            keep_phone: true,
            autostart: false,
            adb_consent_version: Some("37.0.3".to_string()),
            ai_waiting: true,
            ai_usage: true,
            ai_codex: true,
            ai_codex_sessions: true,
            ai_kiro: true,
            cards: Cards::without(&[Card::Clock, Card::Gpu]),
            card_order: CardOrder::from_names("disks,cpu,clock,weather,ram,gpu,net,processes,ai")
                .unwrap(),
            clock_shape: Shape::Wide,
            ai_shape: Shape::Tall,
            card_boxes: serde_json::from_str(r#"{"landscape":{"cpu":[0,0,5000,9000]}}"#).unwrap(),
            weather: serde_json::from_str(
                r#"{"on":true,"city":{"name":"X","latitude":1,"longitude":2},"side":"right"}"#,
            )
            .unwrap(),
            window_size: Some([800, 700]),
            theme: Theme::Serra,
        };
        let text = config.to_json().unwrap();
        assert!(text.contains("\"port\": 9090"));
        assert!(text.contains("\"clock\": false"));
        assert!(text.contains("\"cpu\": true"));
        assert_eq!(Config::from_json(&text).unwrap(), config);
    }

    #[test]
    fn missing_keys_take_their_defaults() {
        assert_eq!(Config::from_json("{}").unwrap().theme, Theme::Classic);
        assert!(Config::from_json(r#"{"theme":"custom.css"}"#).is_err());
        let config = Config::from_json("{\"keep_phone\": true}").unwrap();
        assert!(config.keep_phone);
        assert_eq!(config.port, PortSetting::Auto);
        assert!(config.keep_awake);
        assert!(!config.keep_landscape);
        assert_eq!(Config::from_json("{}").unwrap(), Config::default());
        let landscape = Config::from_json("{\"keep_landscape\": true}").unwrap();
        assert!(landscape.keep_landscape);
        let with_mark = Config::from_json("\u{feff}{}").unwrap();
        assert_eq!(with_mark, Config::default());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let result = Config::from_json("{\"port\": \"auto\", \"theme\": \"dark\"}");
        assert!(matches!(result, Err(CoreError::Json(_))));
        let result = Config::from_json("{\"cards\": {\"battery\": false}}");
        assert!(matches!(result, Err(CoreError::Json(_))));
    }

    #[test]
    fn a_card_without_a_key_takes_its_default() {
        // A settings file written before the cards could be hidden.
        let old = "{\"keep_awake\": false, \"ai_usage\": true}";
        assert_eq!(Config::from_json(old).unwrap().cards, Cards::default());
        let some = Config::from_json("{\"cards\": {\"gpu\": false, \"net\": false}}").unwrap();
        let off = [Card::Gpu, Card::Net, Card::Processes, Card::Weather];
        assert_eq!(some.cards.hidden(), off);
        assert!(some.cards.shows(Card::Cpu));
        let empty = Config::from_json("{\"cards\": {}}").unwrap();
        assert_eq!(empty, Config::default());
    }

    #[test]
    fn a_file_without_a_card_order_has_the_original_one() {
        assert!(Config::from_json("{}").unwrap().card_order.is_original());
        let moved = Config::from_json("{\"card_order\": [\"gpu\", \"clock\"]}").unwrap();
        assert_eq!(moved.card_order.cards()[..2], [Card::Gpu, Card::Clock]);
        for bad in ["[\"gpu\", \"gpu\"]", "[\"battery\"]", "\"gpu\"", "null"] {
            let text = format!("{{\"card_order\": {bad}}}");
            assert!(Config::from_json(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_file_without_shapes_has_the_tall_clock_and_the_wide_ai_card() {
        let config = Config::from_json("{}").unwrap();
        assert!(config.clock_shape.is_tall() && config.ai_shape.is_wide());
        assert!(!config.to_json().unwrap().contains("_shape"));
        let text = r#"{"clock_shape":"wide","ai_shape":"tall"}"#;
        let changed = Config::from_json(text).unwrap();
        assert!(changed.clock_shape.is_wide() && changed.ai_shape.is_tall());
        for key in ["clock_shape", "ai_shape"] {
            for bad in ["\"Wide\"", "\"square\"", "true", "null"] {
                let text = format!("{{\"{key}\": {bad}}}");
                assert!(Config::from_json(&text).is_err(), "{text}");
            }
        }
    }

    #[test]
    fn a_file_without_boxes_leaves_the_arrangement_to_the_page() {
        let config = Config::from_json("{}").unwrap();
        assert!(config.card_boxes.is_empty());
        assert!(!config.to_json().unwrap().contains("card_boxes"));
        let text = r#"{"card_boxes":{"landscape":{"cpu":[0,0,10001,500]}}}"#;
        assert!(Config::from_json(text).is_err());
    }

    #[test]
    fn the_weather_is_off_until_the_user_turns_it_on() {
        let config = Config::from_json("{}").unwrap();
        assert!(!config.weather.on && config.weather.city.is_none());
        assert!(!config.to_json().unwrap().contains("\"weather\": {"));
        for bad in [
            r#"{"on":"yes"}"#,
            r#"{"url":"x"}"#,
            r#"{"city":{}}"#,
            "null",
        ] {
            let text = format!("{{\"weather\":{bad}}}");
            assert!(Config::from_json(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn bad_values_are_rejected() {
        let bad_json = [
            "{\"port\": \"automatic\"}",
            "{\"port\": 80}",
            "{\"port\": 70000}",
            "{\"port\": -1}",
            "{\"port\": 8080.5}",
            "{\"port\": null}",
            "{\"last_port\": \"8080\"}",
            "{\"keep_awake\": 1}",
            "{\"cards\": {\"gpu\": \"off\"}}",
            "{\"keep_landscape\": \"on\"}",
            "{\"port\": \"auto\"",
            "",
        ];
        for text in bad_json {
            let result = Config::from_json(text);
            assert!(matches!(result, Err(CoreError::Json(_))), "{text}");
        }
        for text in ["[]", "null", "8080", "\"auto\""] {
            let result = Config::from_json(text);
            let refused = matches!(result, Err(CoreError::InvalidConfig(_)));
            assert!(refused, "{text}");
        }
        for text in ["{\"cards\": [false]}", "{\"cards\": null}"] {
            assert!(is_invalid(Config::from_json(text), "cards"), "{text}");
        }
        let last_port = Config::from_json("{\"last_port\": 80}");
        assert!(is_invalid(last_port, "last_port"));
        let serial = Config::from_json("{\"serial\": \"a;reboot\"}");
        assert!(is_invalid(serial, "serial"));
        let browser = Config::from_json("{\"browser\": \"com.x/.Main\"}");
        assert!(is_invalid(browser, "browser"));
        let consent = Config::from_json("{\"adb_consent_version\": \"1 2\"}");
        assert!(is_invalid(consent, "adb_consent_version"));
    }

    #[test]
    fn invalid_settings_are_not_saved() {
        let config = Config {
            port: PortSetting::Fixed(80),
            ..Config::default()
        };
        assert!(matches!(config.to_json(), Err(CoreError::InvalidConfig(_))));
        let dir = scratch_dir("invalid");
        let path = dir.join(CONFIG_FILE_NAME);
        assert!(config.save(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = scratch_dir("missing");
        let config = Config::load(&dir.join(CONFIG_FILE_NAME)).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn save_creates_the_folder_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = scratch_dir("save");
        let path = dir.join("nested").join(CONFIG_FILE_NAME);
        let first = Config {
            last_port: Some(8082),
            ..Config::default()
        };
        first.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), first);
        let second = Config {
            keep_phone: true,
            ..Config::default()
        };
        second.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), second);
        let folder = path.parent().unwrap();
        let mut names = Vec::new();
        for entry in fs::read_dir(folder).unwrap() {
            let name = entry.unwrap().file_name();
            names.push(name.to_string_lossy().into_owned());
        }
        assert_eq!(names, [CONFIG_FILE_NAME]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_an_error_and_is_left_alone() {
        let dir = scratch_dir("broken");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CONFIG_FILE_NAME);
        fs::write(&path, "{ not json").unwrap();
        assert!(matches!(Config::load(&path), Err(CoreError::Json(_))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
        let large = " ".repeat(MAX_CONFIG_BYTES as usize + 1);
        fs::write(&path, large).unwrap();
        let result = Config::load(&path);
        assert!(matches!(result, Err(CoreError::InvalidConfig(_))));
        let _ = fs::remove_dir_all(&dir);
    }
}

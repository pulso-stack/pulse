//! The `/api/stats` contract (plan section 3.5). Key names, nesting and types are frozen:
//! `tests/smoke.ps1` and the page in `index.html` depend on them. Nullable fields are
//! `Option` and are always written (as `null`), never skipped.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::weather::Weather;

/// The exact body served before the first sample exists.
pub const INITIAL_JSON: &str = r#"{"ready":false}"#;

/// The exact body served while a hung collector is being restarted.
pub const COLLECTOR_RESTARTING_JSON: &str = r#"{"ready":false,"error":"collector restarting"}"#;

/// Built-in styles shared by the window and dashboard. No paths or custom CSS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// The original Pulso design.
    #[default]
    Classic,
    /// Indigo waves and filled charts.
    Aurora,
    /// Circular gauges.
    Orbita,
    /// Light landscape.
    Serra,
    /// Monospaced system monitor.
    Terminal,
    /// Pastel tiles.
    Blocos,
    /// White lines on a cobalt drawing sheet.
    Blueprint,
    /// White station board with black rules and one red.
    Transit,
    /// Amber figures in the windows of a metal receiver.
    Hifi,
    /// Two fluorescent inks on deep green.
    Riso,
}

impl Theme {
    /// Keep legacy settings and samples unchanged until a new theme is selected.
    pub fn is_classic(&self) -> bool {
        *self == Self::Classic
    }
}

/// The shape of the clock or of the AI card with the phone on its side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// A column at the left or right edge, whichever is nearer to its place in the order. The clock
    /// starts with it.
    #[default]
    Tall,
    /// A row across the screen, in its place. The AI card starts with it.
    Wide,
}

impl Shape {
    /// True for the column.
    pub fn is_tall(&self) -> bool {
        *self == Self::Tall
    }

    /// True for the row.
    pub fn is_wide(&self) -> bool {
        *self == Self::Wide
    }

    /// Reads `tall` or `wide`.
    pub fn from_name(text: &str) -> Option<Self> {
        match text {
            "tall" => Some(Self::Tall),
            "wide" => Some(Self::Wide),
            _ => None,
        }
    }

    fn wide() -> Self {
        Self::Wide
    }
}

/// One complete sample, serialized as the `/api/stats` response body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    /// True once `cpu.total` is known (from the second tick on).
    pub ready: bool,
    /// PC local time as `YYYY-MM-DDTHH:MM:SS`, no zone; changes on every tick.
    pub time: String,
    /// Computer name.
    pub host: String,
    /// Seconds since boot, or null when unknown.
    pub uptime: Option<u64>,
    /// Processor usage.
    pub cpu: Cpu,
    /// Memory usage.
    pub ram: Ram,
    /// Fixed disks / data volumes.
    pub disks: Vec<Disk>,
    /// Network throughput.
    pub net: Net,
    /// Main graphics adapter, or null when none is readable.
    pub gpu: Option<Gpu>,
    /// Error of the current tick, or null.
    pub error: Option<String>,
    /// AI coding agents on this PC. Optional and added after v0: absent (not null) while no
    /// agent has reported anything, so a document without it keeps the contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<Ai>,
    /// The programs that use the most processor time and memory, busiest first. Optional and
    /// added after v0: absent while the Top processes card is off, which is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes: Option<Vec<Program>>,
    /// Cards the user turned off in the Pulso window (`pulso_core::cards`). Optional and added
    /// after v0: absent (not empty) while every card is shown. The section of a hidden card
    /// carries no data: an empty `host`, zeros, an empty list, null or no `ai` at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<Card>,
    /// Dashboard appearance. Absent on older servers and for the original style.
    #[serde(default, skip_serializing_if = "Theme::is_classic")]
    pub theme: Theme,
    /// The order of the cards, every card once. Optional and added after v0: absent while the
    /// user keeps the original order.
    #[serde(default, skip_serializing_if = "CardOrder::is_original")]
    pub order: CardOrder,
    /// The shape of the clock in landscape. Optional and added after v0: absent while it is tall.
    #[serde(default, rename = "clockShape", skip_serializing_if = "Shape::is_tall")]
    pub clock_shape: Shape,
    /// The shape of the AI card in landscape. Optional and added after v0: absent while it is wide.
    #[serde(
        default = "Shape::wide",
        rename = "aiShape",
        skip_serializing_if = "Shape::is_wide"
    )]
    pub ai_shape: Shape,
    /// The boxes of the user's own arrangement. Optional and added after v0: absent while the page
    /// arranges the cards by itself.
    #[serde(default, skip_serializing_if = "Boxes::is_empty")]
    pub boxes: Boxes,
    /// The weather beside the clock. Optional and added after v0: absent while it is off (the
    /// default), the clock card is hidden, or there is none that is fresh enough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<Weather>,
}

/// Processor usage in percent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cpu {
    /// Whole-machine usage, 0..=100 with one decimal, or null before the second tick.
    pub total: Option<f64>,
    /// Usage per logical core, one decimal each.
    pub cores: Vec<f64>,
}

/// Memory in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ram {
    /// Bytes in use.
    pub used: u64,
    /// Bytes installed.
    pub total: u64,
}

/// One disk or volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    /// Drive name (`C:` on Windows, the volume name on macOS).
    pub name: String,
    /// Volume label; null when the drive has none (Windows), `""` on macOS.
    pub label: Option<String>,
    /// Size in bytes.
    pub total: u64,
    /// Free bytes.
    pub free: u64,
    /// Used space in percent, one decimal.
    pub usage: f64,
}

/// Network throughput in bytes per second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Net {
    /// Received bytes per second.
    pub down: u64,
    /// Sent bytes per second.
    pub up: u64,
}

/// Most programs in `processes`.
pub const MAX_PROGRAMS: usize = 5;

/// Longest program name, in characters.
pub const MAX_PROGRAM_NAME_CHARS: usize = 40;

/// One program, all its processes added up. Only its name: no path, no command line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// Name of the executable without `.exe`.
    pub name: String,
    /// Share of the whole processor in percent, 0..=100 with one decimal.
    pub cpu: f64,
    /// Memory in use, bytes.
    pub ram: u64,
}

/// Graphics adapter; every field is nullable because each source knows only some of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gpu {
    /// Adapter name.
    pub name: Option<String>,
    /// Usage in percent, one decimal.
    pub usage: Option<f64>,
    /// Temperature in degrees Celsius.
    pub temp: Option<i64>,
    /// Dedicated memory in use, bytes.
    #[serde(rename = "memUsed")]
    pub mem_used: Option<u64>,
    /// Dedicated memory installed, bytes.
    #[serde(rename = "memTotal")]
    pub mem_total: Option<u64>,
}

/// A card of the dashboard page, by the name used in `hidden`, in the settings file and in the
/// `data-card` attributes of `index.html`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Card {
    /// Clock, date, computer name and connection state.
    Clock,
    /// AI coding agents.
    Ai,
    /// Processor.
    Cpu,
    /// Memory.
    Ram,
    /// Graphics adapter.
    Gpu,
    /// Network.
    Net,
    /// The programs that use the most processor time and memory (off until turned on).
    Processes,
    /// Disks and the time since boot.
    Disks,
    /// The weather as a picture (off until turned on).
    Weather,
}

impl Card {
    /// Every card, in the order the page shows them.
    pub const ALL: [Self; 9] = [
        Self::Clock,
        Self::Ai,
        Self::Cpu,
        Self::Ram,
        Self::Gpu,
        Self::Net,
        Self::Processes,
        Self::Disks,
        Self::Weather,
    ];

    /// The name used in the contract and in the settings file.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clock => "clock",
            Self::Ai => "ai",
            Self::Cpu => "cpu",
            Self::Ram => "ram",
            Self::Gpu => "gpu",
            Self::Net => "net",
            Self::Processes => "processes",
            Self::Disks => "disks",
            Self::Weather => "weather",
        }
    }

    /// The card with this name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|card| card.as_str() == name)
    }
}

/// The order of the cards on the dashboard: every card exactly once. In JSON it is a list of card
/// names. A list that names a card twice is refused; a card it does not name (one added by a newer
/// Pulso) goes to the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Card>", into = "Vec<Card>")]
pub struct CardOrder([Card; Card::ALL.len()]);

impl Default for CardOrder {
    fn default() -> Self {
        Self(Card::ALL)
    }
}

impl CardOrder {
    /// True for the order Pulso starts with.
    pub fn is_original(&self) -> bool {
        *self == Self::default()
    }

    /// The cards, first to last.
    pub fn cards(&self) -> &[Card] {
        &self.0
    }

    /// Reads card names with commas between them. Every card must be there exactly once.
    pub fn from_names(text: &str) -> Option<Self> {
        let named: Option<Vec<Card>> = text.split(',').map(Card::from_name).collect();
        let named = named.filter(|cards| cards.len() == Card::ALL.len())?;
        Self::try_from(named).ok()
    }
}

impl TryFrom<Vec<Card>> for CardOrder {
    type Error = &'static str;

    fn try_from(named: Vec<Card>) -> Result<Self, Self::Error> {
        let twice = |(index, card): (usize, &Card)| named[..index].contains(card);
        if named.iter().enumerate().any(twice) {
            return Err("the card order names a card twice");
        }
        let missing = Card::ALL.iter().filter(|card| !named.contains(card));
        let all: Vec<Card> = named.iter().chain(missing).copied().collect();
        let all = <[Card; Card::ALL.len()]>::try_from(all);
        all.map(Self).map_err(|_| "the card order is not complete")
    }
}

impl From<CardOrder> for Vec<Card> {
    fn from(order: CardOrder) -> Self {
        order.0.to_vec()
    }
}

/// The place of one card: left, top, width and height in ten-thousandths of the screen. Cards side by
/// side touch each other; the page leaves the gap between them.
pub type CardBox = [u16; 4];

/// The user's own arrangement: a box for every card, one set for each direction of the phone. A
/// direction without boxes is arranged by the page. In JSON:
/// `{"landscape": {"cpu": [0, 0, 5000, 5000], ...}, "portrait": {...}}`. Every box is inside the
/// screen and large enough to be seen. The box of a card that is off is kept, so two boxes can be
/// over each other here; the page shows only those of the cards that are on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBoxes")]
pub struct Boxes {
    /// The boxes with the phone on its side.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    landscape: BTreeMap<Card, CardBox>,
    /// The boxes with the phone upright.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    portrait: BTreeMap<Card, CardBox>,
}

/// [`Boxes`] before they are checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct RawBoxes {
    landscape: BTreeMap<Card, CardBox>,
    portrait: BTreeMap<Card, CardBox>,
}

impl Boxes {
    /// The width and the height of the screen in the unit of a box.
    pub const SCREEN: u16 = 10_000;
    /// The least width and height of a box.
    pub const LEAST: u16 = 200;

    /// True while the page arranges the cards in both directions.
    pub fn is_empty(&self) -> bool {
        self.landscape.is_empty() && self.portrait.is_empty()
    }

    fn fits([left, top, width, height]: &CardBox) -> bool {
        let inside = |start: u16, size: u16| {
            size >= Self::LEAST
                && start
                    .checked_add(size)
                    .is_some_and(|end| end <= Self::SCREEN)
        };
        inside(*left, *width) && inside(*top, *height)
    }
}

impl TryFrom<RawBoxes> for Boxes {
    type Error = &'static str;

    fn try_from(raw: RawBoxes) -> Result<Self, Self::Error> {
        if raw
            .landscape
            .values()
            .chain(raw.portrait.values())
            .all(Self::fits)
        {
            Ok(Self {
                landscape: raw.landscape,
                portrait: raw.portrait,
            })
        } else {
            Err("a card's box is not inside the screen or is too small")
        }
    }
}

/// What the AI coding agents on this PC are doing (`pulso_core::ai`). Only states, ages, short
/// session tags, usage percentages, turn credits and model names. No conversation or folder names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ai {
    /// One entry per recent session, those waiting for the user first.
    #[serde(default)]
    pub sessions: Vec<AiSession>,
    /// Usage of each agent's plan limits; left out while no agent reported any (added after
    /// the sessions, so a document without it keeps the contract).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<AiUsage>,
}

/// How much of an agent's plan limits is used, as the agent itself reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiUsage {
    /// Which agent.
    pub tool: AiTool,
    /// The model's display name, when the agent reported one.
    pub model: Option<String>,
    /// The short window (5 hours), or null when the agent did not report it.
    #[serde(rename = "fiveHour")]
    pub five_hour: Option<AiWindow>,
    /// The weekly window, or null when the agent did not report it.
    pub week: Option<AiWindow>,
    /// Seconds since the agent reported these numbers.
    pub age: u64,
}

/// One usage window of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiWindow {
    /// Used share of the window in percent, 0..=100 with one decimal.
    pub used: f64,
    /// Length of the window in seconds (for the pace: used versus elapsed).
    pub length: u64,
    /// Seconds until the window resets, or null when unknown.
    #[serde(rename = "resetsIn")]
    pub resets_in: Option<u64>,
}

/// One session of an AI coding agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiSession {
    /// Which agent.
    pub tool: AiTool,
    /// A short part of the session id, to tell sessions apart.
    pub id: String,
    /// What the session is doing.
    pub state: AiState,
    /// Seconds since the session entered this state.
    pub age: u64,
    /// Credits in Kiro's latest turn summary, when available.
    #[serde(
        rename = "lastTurnCredits",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub last_turn_credits: Option<f64>,
}

/// An AI coding agent Pulso knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiTool {
    /// Claude Code.
    Claude,
    /// OpenAI Codex CLI.
    Codex,
    /// Kiro CLI v3 or IDE.
    Kiro,
}

impl AiTool {
    /// The name used in the contract and in file names.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Kiro => "kiro",
        }
    }
}

/// The state of an AI coding agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiState {
    /// Waiting for the user: a permission prompt, a question, or idle at the prompt.
    Waiting,
    /// Working on the user's request.
    Working,
    /// The turn is finished.
    Done,
    /// Started, no request yet.
    Idle,
}

/// Rounds a percentage to the one decimal the contract promises.
pub fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn sample() -> Stats {
        let gpu = Gpu {
            name: Some("Example GPU".to_string()),
            usage: Some(7.5),
            temp: Some(41),
            mem_used: Some(1_048_576),
            mem_total: None,
        };
        let disk = Disk {
            name: "C:".to_string(),
            label: None,
            total: 1000,
            free: 250,
            usage: 75.0,
        };
        Stats {
            ready: true,
            time: "2026-01-01T00:00:01".to_string(),
            host: "EXAMPLE-PC".to_string(),
            uptime: Some(3600),
            cpu: Cpu {
                total: Some(12.5),
                cores: vec![10.0, 15.0],
            },
            ram: Ram {
                used: 4_294_967_296,
                total: 17_179_869_184,
            },
            disks: vec![disk],
            net: Net {
                down: 1_048_576,
                up: 524_288,
            },
            gpu: Some(gpu),
            error: None,
            ai: None,
            processes: None,
            hidden: Vec::new(),
            theme: Default::default(),
            order: Default::default(),
            clock_shape: Default::default(),
            ai_shape: crate::model::Shape::Wide,
            boxes: Default::default(),
            weather: None,
        }
    }

    #[test]
    fn sample_serializes_with_contract_keys() {
        let value = serde_json::to_value(sample()).unwrap();
        let expected = json!({
            "ready": true,
            "time": "2026-01-01T00:00:01",
            "host": "EXAMPLE-PC",
            "uptime": 3600,
            "cpu": { "total": 12.5, "cores": [10.0, 15.0] },
            "ram": { "used": 4_294_967_296_u64, "total": 17_179_869_184_u64 },
            "disks": [
                { "name": "C:", "label": null, "total": 1000, "free": 250, "usage": 75.0 }
            ],
            "net": { "down": 1_048_576, "up": 524_288 },
            "gpu": {
                "name": "Example GPU",
                "usage": 7.5,
                "temp": 41,
                "memUsed": 1_048_576,
                "memTotal": null
            },
            "error": null
        });
        assert_eq!(value, expected);
    }

    #[test]
    fn sample_round_trips() {
        let text = serde_json::to_string(&sample()).unwrap();
        let back: Stats = serde_json::from_str(&text).unwrap();
        assert_eq!(back, sample());
    }

    #[test]
    fn absent_gpu_is_null_not_missing() {
        let mut stats = sample();
        stats.gpu = None;
        let value = serde_json::to_value(stats).unwrap();
        assert_eq!(value.get("gpu"), Some(&Value::Null));
    }

    #[test]
    fn initial_value_is_exactly_ready_false() {
        assert_eq!(INITIAL_JSON, "{\"ready\":false}");
        let value: Value = serde_json::from_str(INITIAL_JSON).unwrap();
        assert_eq!(value, json!({ "ready": false }));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text = r#"{"used":1,"total":2,"extra":3}"#;
        assert!(serde_json::from_str::<Ram>(text).is_err());
    }

    #[test]
    fn card_names_match_their_serialized_form() {
        for card in Card::ALL {
            let value = serde_json::to_value(card).unwrap();
            assert_eq!(value, json!(card.as_str()));
            assert_eq!(Card::from_name(card.as_str()), Some(card));
        }
        assert_eq!(Card::from_name("Clock"), None);
        assert_eq!(Card::from_name(""), None);
    }

    #[test]
    fn a_card_order_holds_every_card_once() {
        let original = CardOrder::default();
        assert_eq!(original.cards(), Card::ALL);
        assert!(original.is_original());
        let names = "disks,ai,cpu,ram,weather,gpu,net,processes,clock";
        let moved = CardOrder::from_names(names).unwrap();
        assert!(!moved.is_original());
        assert_eq!(moved.cards()[0], Card::Disks);
        let text = serde_json::to_string(&moved).unwrap();
        assert_eq!(text, format!("[\"{}\"]", names.replace(',', "\",\"")));
        assert_eq!(serde_json::from_str::<CardOrder>(&text).unwrap(), moved);

        // A file written before a card existed: the card goes to the end.
        let older: CardOrder = serde_json::from_str("[\"net\",\"clock\"]").unwrap();
        assert_eq!(older.cards()[..3], [Card::Net, Card::Clock, Card::Ai]);
        assert_eq!(older.cards().len(), Card::ALL.len());

        for bad in ["[\"cpu\",\"cpu\"]", "[\"battery\"]", "\"cpu\"", "{}", "[0]"] {
            assert!(serde_json::from_str::<CardOrder>(bad).is_err(), "{bad}");
        }
        let twice = "disks,ai,cpu,ram,gpu,net,processes,weather,disks";
        for bad in [
            "",
            "cpu",
            "cpu,",
            twice,
            "Clock,ai,cpu,ram,gpu,net,processes,disks",
        ] {
            assert_eq!(CardOrder::from_names(bad), None, "{bad}");
        }
        assert_eq!(CardOrder::from_names(&format!("{names},cpu")), None);
    }

    #[test]
    fn boxes_are_inside_the_screen_and_large_enough() {
        assert!(Boxes::default().is_empty());
        let text = r#"{"landscape":{"clock":[0,0,10000,1200],"cpu":[0,1400,5000,8600]}}"#;
        let boxes: Boxes = serde_json::from_str(text).unwrap();
        assert!(!boxes.is_empty());
        assert_eq!(serde_json::to_string(&boxes).unwrap(), text);
        assert!(serde_json::from_str::<Boxes>("{}").unwrap().is_empty());
        let in_cpu = |values: &str| format!("{{\"portrait\":{{\"cpu\":{values}}}}}");
        for good in ["[0,0,200,200]", "[9800,9800,200,200]"] {
            assert!(
                serde_json::from_str::<Boxes>(&in_cpu(good)).is_ok(),
                "{good}"
            );
        }
        for bad in [
            "[0,0,199,200]",
            "[0,0,200,199]",
            "[9801,0,200,200]",
            "[0,9801,200,200]",
            "[65535,0,65535,200]",
            "[-1,0,200,200]",
            "[0.5,0,200,200]",
            "[0,0,200]",
            "[0,0,200,200,1]",
            "null",
        ] {
            assert!(
                serde_json::from_str::<Boxes>(&in_cpu(bad)).is_err(),
                "{bad}"
            );
        }
        for bad in [
            r#"{"landscape":{"battery":[0,0,200,200]}}"#,
            r#"{"sideways":{}}"#,
            r#"{"landscape":null}"#,
            "7",
        ] {
            assert!(serde_json::from_str::<Boxes>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hidden_cards_are_listed_only_when_there_are_some() {
        let mut stats = sample();
        let value = serde_json::to_value(&stats).unwrap();
        assert_eq!(value.get("hidden"), None);
        stats.hidden = vec![Card::Gpu, Card::Disks];
        let value = serde_json::to_value(&stats).unwrap();
        assert_eq!(value.get("hidden"), Some(&json!(["gpu", "disks"])));
        let text = serde_json::to_string(&stats).unwrap();
        assert_eq!(serde_json::from_str::<Stats>(&text).unwrap(), stats);
    }

    #[test]
    fn round1_keeps_one_decimal() {
        assert_eq!(round1(12.34), 12.3);
        assert_eq!(round1(99.96), 100.0);
    }
}

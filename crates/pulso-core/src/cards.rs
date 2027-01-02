//! Which cards the dashboard page shows, and in what order (issue #27).
//!
//! The choice lives in Pulso's settings ([`Cards`], the `cards` object of `config.json`, and
//! [`CardOrder`], its `card_order` list) and is
//! shared with the collector through [`CardSwitches`], so a switch in the window reaches the
//! phone with the next sample. [`with_cards`] wraps the sampler: it lists the hidden cards in
//! the optional `hidden` key of `/api/stats` and empties their sections with [`hide`], so the
//! data of a hidden card is never sent. The page (`index.html`) reads `hidden` and lays out
//! the cards that are left; `order` tells it where each card goes.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::model::{Boxes, Card, CardOrder, Net, Ram, Shape, Stats, Theme};
use crate::sampler::Sampler;
use crate::weather::{Weather, WeatherSide};

/// Older weather is not shown: better none than that of this morning.
const WEATHER_KEPT: Duration = Duration::from_secs(2 * 60 * 60);

/// The `cards` object of the settings file: one key per card, true while the card is shown.
/// A missing key takes its default: shown, except for the Top processes card, which names the
/// programs the user runs, and the Weather card, which needs the internet. Both wait until they are
/// turned on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Cards {
    /// Clock, date, computer name and connection state.
    pub clock: bool,
    /// AI coding agents (shown only while a tool reported something).
    pub ai: bool,
    /// Processor.
    pub cpu: bool,
    /// Memory.
    pub ram: bool,
    /// Graphics adapter.
    pub gpu: bool,
    /// Network.
    pub net: bool,
    /// The programs that use the most processor time and memory.
    pub processes: bool,
    /// Disks and the time since boot.
    pub disks: bool,
    /// The weather as a picture, while the weather itself is on.
    pub weather: bool,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            clock: true,
            ai: true,
            cpu: true,
            ram: true,
            gpu: true,
            net: true,
            processes: false,
            disks: true,
            weather: false,
        }
    }
}

impl Cards {
    /// Settings with exactly the cards of `hidden` turned off, whatever the defaults are.
    pub fn without(hidden: &[Card]) -> Self {
        let mut cards = Self::default();
        for card in Card::ALL {
            cards.set(card, !hidden.contains(&card));
        }
        cards
    }

    fn slot(&mut self, card: Card) -> &mut bool {
        match card {
            Card::Clock => &mut self.clock,
            Card::Ai => &mut self.ai,
            Card::Cpu => &mut self.cpu,
            Card::Ram => &mut self.ram,
            Card::Gpu => &mut self.gpu,
            Card::Net => &mut self.net,
            Card::Processes => &mut self.processes,
            Card::Disks => &mut self.disks,
            Card::Weather => &mut self.weather,
        }
    }

    /// True while `card` is shown.
    pub fn shows(&self, card: Card) -> bool {
        let mut copy = *self;
        *copy.slot(card)
    }

    /// Shows or hides `card`.
    pub fn set(&mut self, card: Card, shown: bool) {
        *self.slot(card) = shown;
    }

    /// The hidden cards, in page order.
    pub fn hidden(&self) -> Vec<Card> {
        let all = Card::ALL.iter().copied();
        all.filter(|card| !self.shows(*card)).collect()
    }
}

/// What the window and the collector share: the hidden cards (one bit per card), their order,
/// the shapes of the clock and the AI card, the user's own boxes, the theme
/// and the weather.
#[derive(Debug)]
pub struct CardSwitches {
    hidden: AtomicU16,
    theme: Mutex<Theme>,
    order: Mutex<CardOrder>,
    clock_shape: Mutex<Shape>,
    ai_shape: Mutex<Shape>,
    boxes: Mutex<Boxes>,
    weather: Mutex<Option<(Weather, Instant)>>,
}

// One bit for each card.
const _: () = assert!(Card::ALL.len() <= u16::BITS as usize);

fn bit(card: Card) -> u16 {
    1 << (card as u8)
}

impl CardSwitches {
    /// Switches that start as `cards` says.
    pub fn new(cards: &Cards) -> Arc<Self> {
        let hidden = cards
            .hidden()
            .iter()
            .fold(0, |bits, card| bits | bit(*card));
        Arc::new(Self {
            hidden: AtomicU16::new(hidden),
            theme: Mutex::default(),
            order: Mutex::default(),
            clock_shape: Mutex::new(Shape::Tall),
            ai_shape: Mutex::new(Shape::Wide),
            boxes: Mutex::default(),
            weather: Mutex::default(),
        })
    }

    /// Update the appearance without restarting the collector.
    pub fn set_theme(&self, theme: Theme) {
        *self.theme.lock().unwrap_or_else(|e| e.into_inner()) = theme;
    }

    /// Puts the cards in this order from the next sample on.
    pub fn set_order(&self, order: CardOrder) {
        *self.order.lock().unwrap_or_else(|e| e.into_inner()) = order;
    }

    /// Gives the clock this shape from the next sample on.
    pub fn set_clock_shape(&self, shape: Shape) {
        *self.clock_shape.lock().unwrap_or_else(|e| e.into_inner()) = shape;
    }

    /// Gives the AI card this shape from the next sample on.
    pub fn set_ai_shape(&self, shape: Shape) {
        *self.ai_shape.lock().unwrap_or_else(|e| e.into_inner()) = shape;
    }

    /// Puts the cards in these boxes from the next sample on; none: the page arranges them.
    pub fn set_boxes(&self, boxes: Boxes) {
        *self.boxes.lock().unwrap_or_else(|e| e.into_inner()) = boxes;
    }

    /// The weather from the next sample on, as it is now; `None` takes it off the page.
    pub fn set_weather(&self, weather: Option<Weather>) {
        *self.weather.lock().unwrap_or_else(|e| e.into_inner()) =
            weather.map(|weather| (weather, Instant::now()));
    }

    /// Moves the weather inside the clock card, and shows the photo behind it unless `plain`.
    pub fn set_weather_look(&self, side: WeatherSide, plain: bool) {
        let mut kept = self.weather.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((weather, _)) = kept.as_mut() {
            weather.side = side;
            weather.plain = plain;
        }
    }

    /// The weather with its age, unless it is too old.
    pub fn weather(&self) -> Option<Weather> {
        let kept = self.weather.lock().unwrap_or_else(|e| e.into_inner());
        let (weather, since) = kept.as_ref()?;
        fresh(weather, since.elapsed())
    }

    /// Shows or hides `card` from the next sample on.
    pub fn set(&self, card: Card, shown: bool) {
        match shown {
            true => self.hidden.fetch_and(!bit(card), Ordering::SeqCst),
            false => self.hidden.fetch_or(bit(card), Ordering::SeqCst),
        };
    }

    /// True while `card` is shown.
    pub fn shows(&self, card: Card) -> bool {
        self.hidden.load(Ordering::SeqCst) & bit(card) == 0
    }

    /// The hidden cards, in page order.
    pub fn hidden(&self) -> Vec<Card> {
        let bits = self.hidden.load(Ordering::SeqCst);
        let all = Card::ALL.iter().copied();
        all.filter(|card| bits & bit(*card) != 0).collect()
    }
}

fn fresh(weather: &Weather, age: Duration) -> Option<Weather> {
    (age < WEATHER_KEPT).then(|| Weather {
        age: age.as_secs(),
        ..weather.clone()
    })
}

/// Lists `hidden` in the sample and empties the section of each hidden card: no computer name
/// without the clock, no weather without the clock and the Weather card, no AI section, zeros for processor, memory and network, no GPU, no
/// programs, no disks and no uptime (the page shows it on the Disks card). `time`, `ready` and
/// `error` stay: the page needs them to know that the PC still answers.
pub fn hide(stats: &mut Stats, hidden: &[Card]) {
    for card in hidden {
        match card {
            Card::Clock => stats.host.clear(),
            // The clock shows the weather too, while this card is off.
            Card::Weather => {
                if hidden.contains(&Card::Clock) {
                    stats.weather = None;
                }
            }
            Card::Ai => stats.ai = None,
            Card::Cpu => {
                // Null only before the second tick, as the contract says for `ready`.
                stats.cpu.total = stats.cpu.total.map(|_| 0.0);
                stats.cpu.cores.clear();
            }
            Card::Ram => stats.ram = Ram { used: 0, total: 0 },
            Card::Gpu => stats.gpu = None,
            Card::Net => stats.net = Net { down: 0, up: 0 },
            Card::Processes => stats.processes = None,
            Card::Disks => {
                stats.disks.clear();
                stats.uptime = None;
            }
        }
    }
    stats.hidden = hidden.to_vec();
}

/// A sampler that hides the cards its switches name in every sample of another one.
pub struct WithCards {
    inner: Box<dyn Sampler>,
    switches: Arc<CardSwitches>,
}

impl Sampler for WithCards {
    fn sample(&mut self, tick: u64) -> Stats {
        let mut stats = self.inner.sample(tick);
        stats.weather = self.switches.weather();
        hide(&mut stats, &self.switches.hidden());
        stats.theme = *self
            .switches
            .theme
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stats.order = *self
            .switches
            .order
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stats.clock_shape = *self
            .switches
            .clock_shape
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stats.ai_shape = *self
            .switches
            .ai_shape
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stats.boxes = self
            .switches
            .boxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        stats
    }
}

/// Wraps `inner` (the outermost wrapper, so the AI section is covered too) so its samples
/// follow `switches`.
pub fn with_cards(inner: Box<dyn Sampler>, switches: Arc<CardSwitches>) -> Box<dyn Sampler> {
    Box::new(WithCards { inner, switches })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{Level, check_document};
    use crate::model::{Ai, AiSession, AiState, AiTool, Cpu, Disk, Gpu, Program};

    fn full() -> Stats {
        let session = AiSession {
            tool: AiTool::Claude,
            id: "2f3c1a9e".to_string(),
            state: AiState::Waiting,
            age: 3,
            last_turn_credits: None,
        };
        let disk = Disk {
            name: "C:".to_string(),
            label: None,
            total: 1000,
            free: 250,
            usage: 75.0,
        };
        let gpu = Gpu {
            name: Some("Example GPU".to_string()),
            usage: Some(7.5),
            temp: Some(41),
            mem_used: Some(1),
            mem_total: Some(2),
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
            ram: Ram { used: 1, total: 2 },
            disks: vec![disk],
            net: Net { down: 3, up: 4 },
            gpu: Some(gpu),
            error: None,
            ai: Some(Ai {
                sessions: vec![session],
                usage: Vec::new(),
            }),
            processes: Some(vec![Program {
                name: "example".to_string(),
                cpu: 1.5,
                ram: 9,
            }]),
            hidden: Vec::new(),
            theme: Default::default(),
            order: Default::default(),
            clock_shape: Default::default(),
            ai_shape: crate::model::Shape::Wide,
            boxes: Default::default(),
            weather: None,
        }
    }

    struct Full;

    impl Sampler for Full {
        fn sample(&mut self, _tick: u64) -> Stats {
            full()
        }
    }

    #[test]
    fn every_card_but_the_programs_and_the_weather_is_shown_by_default() {
        let cards = Cards::default();
        assert_eq!(cards.hidden(), [Card::Processes, Card::Weather]);
        let switches = CardSwitches::new(&cards);
        assert_eq!(switches.hidden(), [Card::Processes, Card::Weather]);
        assert!(!switches.shows(Card::Processes));
        assert!(switches.shows(Card::Cpu));
        assert!(Cards::without(&[]).hidden().is_empty());
    }

    #[test]
    fn each_card_has_its_own_setting() {
        for card in Card::ALL {
            let mut cards = Cards::without(&[]);
            cards.set(card, false);
            assert_eq!(cards.hidden(), [card]);
            assert_eq!(cards, Cards::without(&[card]));
            let text = serde_json::to_string(&cards).unwrap();
            assert!(text.contains(&format!("\"{}\":false", card.as_str())));
            assert_eq!(serde_json::from_str::<Cards>(&text).unwrap(), cards);
            cards.set(card, true);
            assert_eq!(cards, Cards::without(&[]));
        }
    }

    #[test]
    fn a_missing_card_key_takes_its_default_and_an_unknown_one_is_refused() {
        let cards: Cards = serde_json::from_str("{\"gpu\":false}").unwrap();
        assert_eq!(cards.hidden(), [Card::Gpu, Card::Processes, Card::Weather]);
        let on: Cards = serde_json::from_str(r#"{"processes":true,"weather":true}"#).unwrap();
        assert_eq!(on, Cards::without(&[]));
        assert!(serde_json::from_str::<Cards>("{\"battery\":false}").is_err());
        assert!(serde_json::from_str::<Cards>("{\"gpu\":0}").is_err());
    }

    #[test]
    fn switches_follow_the_settings_and_change_one_card_at_a_time() {
        let cards = Cards::without(&[Card::Disks, Card::Clock]);
        let switches = CardSwitches::new(&cards);
        assert_eq!(switches.hidden(), [Card::Clock, Card::Disks]);
        switches.set(Card::Gpu, false);
        switches.set(Card::Gpu, false);
        switches.set(Card::Clock, true);
        assert_eq!(switches.hidden(), [Card::Gpu, Card::Disks]);
        for card in Card::ALL {
            switches.set(card, false);
        }
        assert_eq!(switches.hidden(), Card::ALL);
    }

    #[test]
    fn nothing_hidden_changes_nothing() {
        let mut stats = full();
        hide(&mut stats, &[]);
        assert_eq!(stats, full());
        assert!(!serde_json::to_string(&stats).unwrap().contains("hidden"));
    }

    #[test]
    fn a_hidden_card_sends_no_data() {
        let mut stats = full();
        hide(&mut stats, &[Card::Gpu, Card::Net]);
        assert_eq!(stats.hidden, [Card::Gpu, Card::Net]);
        assert_eq!(stats.gpu, None);
        assert_eq!(stats.net, Net { down: 0, up: 0 });
        // The other cards keep their data.
        let mut expected = full();
        expected.gpu = None;
        expected.net = Net { down: 0, up: 0 };
        expected.hidden = vec![Card::Gpu, Card::Net];
        assert_eq!(stats, expected);

        let mut stats = full();
        hide(&mut stats, &Card::ALL);
        let text = serde_json::to_string(&stats).unwrap();
        let expected = concat!(
            r#"{"ready":true,"time":"2026-01-01T00:00:01","host":"","uptime":null,"#,
            r#""cpu":{"total":0.0,"cores":[]},"ram":{"used":0,"total":0},"disks":[],"#,
            r#""net":{"down":0,"up":0},"gpu":null,"error":null,"#,
            r#""hidden":["clock","ai","cpu","ram","gpu","net","processes","disks","weather"]}"#
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn a_sample_with_hidden_cards_keeps_the_contract() {
        for level in [Level::V0Compat, Level::Strict] {
            for card in Card::ALL {
                let mut stats = full();
                hide(&mut stats, &[card]);
                let text = serde_json::to_string(&stats).unwrap();
                let problems = check_document(&text, level);
                assert!(problems.is_empty(), "{card:?} {level:?}: {problems:?}");
            }
            let mut stats = full();
            hide(&mut stats, &Card::ALL);
            let text = serde_json::to_string(&stats).unwrap();
            assert!(check_document(&text, level).is_empty(), "{level:?}");
        }
    }

    #[test]
    fn cpu_total_stays_null_before_the_second_tick() {
        let mut stats = full();
        stats.ready = false;
        stats.cpu.total = None;
        hide(&mut stats, &[Card::Cpu]);
        assert_eq!(stats.cpu.total, None);
    }

    #[test]
    fn the_wrapper_follows_the_switches_on_the_next_sample() {
        let switches = CardSwitches::new(&Cards::without(&[]));
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        assert_eq!(sampler.sample(0), full());
        switches.set(Card::Ai, false);
        let hidden = sampler.sample(1);
        assert_eq!(hidden.ai, None);
        assert_eq!(hidden.hidden, [Card::Ai]);
        switches.set(Card::Ai, true);
        assert_eq!(sampler.sample(2), full());
    }

    #[test]
    fn theme_follows_the_next_sample_and_resets_without_a_key() {
        let switches = CardSwitches::new(&Cards::default());
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        for theme in [
            Theme::Aurora,
            Theme::Orbita,
            Theme::Serra,
            Theme::Terminal,
            Theme::Blocos,
            Theme::Blueprint,
            Theme::Transit,
            Theme::Hifi,
            Theme::Riso,
            Theme::Classic,
        ] {
            switches.set_theme(theme);
            let stats = sampler.sample(1);
            assert_eq!(stats.theme, theme);
            assert_eq!(stats.hidden, [Card::Processes, Card::Weather]);
            let json = serde_json::to_string(&stats).unwrap();
            assert_eq!(json.contains("\"theme\""), !theme.is_classic());
            assert_eq!(serde_json::from_str::<Stats>(&json).unwrap(), stats);
            for level in [Level::V0Compat, Level::Strict] {
                assert!(check_document(&json, level).is_empty());
            }
        }
    }

    #[test]
    fn the_order_follows_the_next_sample_and_has_no_key_while_it_is_the_original() {
        let switches = CardSwitches::new(&Cards::without(&[Card::Gpu]));
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        let json = serde_json::to_string(&sampler.sample(0)).unwrap();
        assert!(!json.contains("\"order\""));
        let order =
            CardOrder::from_names("net,clock,gpu,cpu,ram,ai,weather,disks,processes").unwrap();
        switches.set_order(order);
        let stats = sampler.sample(1);
        assert_eq!(stats.order, order);
        // The place of a hidden card is kept, and the list of hidden cards stays as it was.
        assert_eq!(stats.hidden, [Card::Gpu]);
        let json = serde_json::to_string(&stats).unwrap();
        assert!(json.contains(
            r#""order":["net","clock","gpu","cpu","ram","ai","weather","disks","processes"]"#
        ));
        for level in [Level::V0Compat, Level::Strict] {
            assert!(check_document(&json, level).is_empty());
        }
        // The strict contract refuses a list with a card twice.
        let twice = json.replace("\"net\",\"clock\"", "\"net\",\"net\"");
        assert!(!check_document(&twice, Level::Strict).is_empty());
        switches.set_order(CardOrder::default());
        assert!(sampler.sample(2).order.is_original());
    }

    #[test]
    fn the_shapes_follow_the_next_sample_and_have_no_key_while_they_are_the_original() {
        let switches = CardSwitches::new(&Cards::default());
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        let first = sampler.sample(0);
        assert_eq!(
            (first.clock_shape, first.ai_shape),
            (Shape::Tall, Shape::Wide)
        );
        for clock in [Shape::Tall, Shape::Wide] {
            for ai in [Shape::Tall, Shape::Wide] {
                switches.set_clock_shape(clock);
                switches.set_ai_shape(ai);
                let stats = sampler.sample(1);
                assert_eq!((stats.clock_shape, stats.ai_shape), (clock, ai));
                let json = serde_json::to_string(&stats).unwrap();
                assert_eq!(json.contains(r#""clockShape":"wide""#), clock.is_wide());
                assert_eq!(json.contains("clockShape"), clock.is_wide());
                assert_eq!(json.contains(r#""aiShape":"tall""#), ai.is_tall());
                assert_eq!(json.contains("aiShape"), ai.is_tall());
                assert_eq!(serde_json::from_str::<Stats>(&json).unwrap(), stats);
                for level in [Level::V0Compat, Level::Strict] {
                    assert!(check_document(&json, level).is_empty());
                }
            }
        }
    }

    #[test]
    fn the_boxes_follow_the_next_sample_and_have_no_key_while_there_are_none() {
        let switches = CardSwitches::new(&Cards::default());
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        let json = serde_json::to_string(&sampler.sample(0)).unwrap();
        assert!(!json.contains("\"boxes\""));
        let text = r#"{"landscape":{"cpu":[0,0,5000,10000]},"portrait":{"ai":[0,0,10000,2500]}}"#;
        let boxes: Boxes = serde_json::from_str(text).unwrap();
        switches.set_boxes(boxes.clone());
        let stats = sampler.sample(1);
        assert_eq!(stats.boxes, boxes);
        let json = serde_json::to_string(&stats).unwrap();
        assert!(json.contains(&format!("\"boxes\":{text}")));
        for level in [Level::V0Compat, Level::Strict] {
            assert!(check_document(&json, level).is_empty());
        }
        let outside = json.replace("[0,0,5000,10000]", "[6000,0,5000,10000]");
        assert!(!check_document(&outside, Level::Strict).is_empty());
        switches.set_boxes(Boxes::default());
        assert!(sampler.sample(2).boxes.is_empty());
    }

    #[test]
    fn the_weather_is_in_the_samples_while_it_is_fresh_and_a_card_shows_it() {
        let weather = Weather {
            place: "Exampleville".to_string(),
            temp: 27,
            high: 31,
            low: 19,
            code: 2,
            day: true,
            age: 0,
            side: WeatherSide::Date,
            plain: false,
        };
        let switches = CardSwitches::new(&Cards::default());
        let mut sampler = with_cards(Box::new(Full), Arc::clone(&switches));
        let json = serde_json::to_string(&sampler.sample(0)).unwrap();
        assert!(!json.contains(r#""weather":"#));
        switches.set_weather(Some(weather.clone()));
        switches.set_weather_look(WeatherSide::Right, false);
        let json = serde_json::to_string(&sampler.sample(1)).unwrap();
        assert!(json.contains(r#""weather":{"place":"Exampleville","temp":27,"high":31,"#));
        assert!(json.contains(r#""side":"right""#) && !json.contains("plain"));
        switches.set_weather_look(WeatherSide::Right, true);
        let json = serde_json::to_string(&sampler.sample(1)).unwrap();
        assert!(json.contains(r#""plain":true"#));
        for level in [Level::V0Compat, Level::Strict] {
            assert!(check_document(&json, level).is_empty());
        }
        switches.set(Card::Clock, false);
        assert!(sampler.sample(2).weather.is_none());
        switches.set(Card::Weather, true);
        assert!(sampler.sample(2).weather.is_some());
        switches.set(Card::Weather, false);
        switches.set(Card::Clock, true);
        assert!(sampler.sample(3).weather.is_some());
        switches.set_weather(None);
        assert!(sampler.sample(4).weather.is_none());
        let old = fresh(&weather, WEATHER_KEPT - Duration::from_secs(1));
        assert_eq!(old.unwrap().age, 2 * 60 * 60 - 1);
        assert_eq!(fresh(&weather, WEATHER_KEPT), None);
    }

    #[test]
    fn the_page_has_every_card() {
        let page = std::str::from_utf8(crate::INDEX_HTML).unwrap();
        for card in Card::ALL {
            let attribute = format!("data-card=\"{}\"", card.as_str());
            assert_eq!(page.matches(attribute.as_str()).count(), 1, "{attribute}");
        }
        assert_eq!(page.matches("data-card=\"").count(), Card::ALL.len());
    }
}

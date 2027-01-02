//! Keeps the weather of the clock card fresh, and searches cities for the window.
//!
//! One thread, started when the weather is first wanted; until then there is none. It sleeps
//! between two requests and wakes at once when the settings change.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::cards::CardSwitches;
use pulso_core::weather::{City, Weather, WeatherSettings};

use crate::open_meteo::Source;

/// Between two requests. Open-Meteo's own values change every 15 minutes.
const EVERY: Duration = Duration::from_secs(30 * 60);

/// After a failure: soon at first, then less and less often.
const RETRY: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    EVERY,
];

/// The last search of the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Search {
    /// None yet, or its result was used.
    #[default]
    Idle,
    /// Waiting for the answer.
    Running,
    /// There was no answer.
    Failed,
    /// The cities, best match first; empty when none has the name.
    Found(Vec<City>),
}

#[derive(Default)]
struct State {
    settings: WeatherSettings,
    /// Grows with every change, so an answer for the city before is not used.
    change: u64,
    started: bool,
    failures: usize,
    search: Search,
}

/// The weather of the running Pulso.
pub struct WeatherService {
    state: Mutex<State>,
    wake: Condvar,
    source: Box<dyn Source>,
    switches: Arc<CardSwitches>,
}

impl WeatherService {
    /// A service that puts the weather into the samples through `switches`. Asks nothing yet.
    pub fn new(source: Box<dyn Source>, switches: Arc<CardSwitches>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            wake: Condvar::new(),
            source,
            switches,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes the settings of the user. What no longer fits them leaves the page at once.
    pub fn apply(self: &Arc<Self>, settings: &WeatherSettings) {
        self.switches
            .set_weather_look(settings.side, settings.plain);
        let mut state = self.lock();
        if state.settings.wanted() != settings.wanted() {
            self.switches.set_weather(None);
            state.change += 1;
            state.failures = 0;
        }
        state.settings = settings.clone();
        if settings.wanted().is_some() && !state.started {
            let service = Arc::clone(self);
            let thread = thread::Builder::new().name("pulso-weather".to_string());
            match thread.spawn(move || service.run()) {
                Ok(_) => state.started = true,
                Err(error) => log::warn!("weather: no thread: {error}"),
            }
        }
        drop(state);
        self.wake.notify_all();
    }

    /// True while the last requests for the weather failed.
    pub fn failing(&self) -> bool {
        let state = self.lock();
        state.failures > 0 && state.settings.wanted().is_some()
    }

    /// The last search.
    pub fn found(&self) -> Search {
        self.lock().search.clone()
    }

    /// Searches cities on a thread of its own; one search at a time.
    pub fn search(self: &Arc<Self>, text: String) {
        let mut state = self.lock();
        if state.search == Search::Running {
            return;
        }
        let service = Arc::clone(self);
        let thread = thread::Builder::new().name("pulso-weather-search".to_string());
        let spawned = thread.spawn(move || {
            let result = match service.source.search(&text) {
                Ok(cities) => Search::Found(cities),
                Err(problem) => {
                    log::warn!("weather: the search failed: {problem}");
                    Search::Failed
                }
            };
            service.lock().search = result;
        });
        state.search = match spawned {
            Ok(_) => Search::Running,
            Err(_) => Search::Failed,
        };
    }

    /// Takes one city out of the last search, which is over with that.
    pub fn take(&self, index: usize) -> Option<City> {
        let mut state = self.lock();
        let Search::Found(cities) = &state.search else {
            return None;
        };
        let city = cities.get(index).cloned()?;
        state.search = Search::Idle;
        Some(city)
    }

    /// The thread: waits for something to ask, asks, sleeps.
    fn run(&self) {
        loop {
            let (city, change) = self.next_city();
            let pause = self.ask(&city, change);
            self.sleep(pause, change);
        }
    }

    fn next_city(&self) -> (City, u64) {
        let mut state = self.lock();
        loop {
            if let Some(city) = state.settings.wanted() {
                return (city.clone(), state.change);
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// One request; returns how long to wait for the next one.
    fn ask(&self, city: &City, change: u64) -> Duration {
        let answer = self.source.weather(city);
        let mut state = self.lock();
        if state.change != change {
            return Duration::ZERO;
        }
        match answer {
            Ok(report) => {
                state.failures = 0;
                self.switches.set_weather(Some(Weather {
                    place: city.name.clone(),
                    temp: report.temp,
                    high: report.high,
                    low: report.low,
                    code: report.code,
                    day: report.day,
                    age: 0,
                    side: state.settings.side,
                    plain: state.settings.plain,
                }));
                EVERY
            }
            Err(problem) => {
                let pause = RETRY[state.failures.min(RETRY.len() - 1)];
                state.failures += 1;
                log::warn!("weather: {problem}; next try in {} s", pause.as_secs());
                pause
            }
        }
    }

    /// Sleeps for `pause`, or until what is asked for changes.
    fn sleep(&self, pause: Duration, change: u64) {
        let until = Instant::now() + pause;
        let mut state = self.lock();
        while state.change == change {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                return;
            };
            if left.is_zero() {
                return;
            }
            let woken = self.wake.wait_timeout(state, left);
            state = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use pulso_core::cards::Cards;
    use pulso_core::weather::WeatherSide;

    use super::*;
    use crate::{Problem, Report};

    const REPORT: Report = Report {
        temp: 27,
        high: 31,
        low: 19,
        code: 2,
        day: true,
    };

    /// Tells the test what it was asked and answers when the test says so.
    struct Scripted {
        asked: Mutex<Sender<String>>,
        answers: Mutex<Receiver<Result<Report, Problem>>>,
    }

    impl Source for Scripted {
        fn weather(&self, city: &City) -> Result<Report, Problem> {
            self.asked.lock().unwrap().send(city.name.clone()).unwrap();
            let answers = self.answers.lock().unwrap();
            answers.recv().unwrap_or(Err(Problem::Answer))
        }

        fn search(&self, text: &str) -> Result<Vec<City>, Problem> {
            match text {
                "offline" => Err(Problem::Status(503)),
                name => Ok(City::new(name, "", 1.0, 2.0).into_iter().collect()),
            }
        }
    }

    type Parts = (
        Arc<WeatherService>,
        Arc<CardSwitches>,
        Receiver<String>,
        Sender<Result<Report, Problem>>,
    );

    fn service() -> Parts {
        let (asked_tx, asked) = channel();
        let (answer, answers) = channel();
        let source = Scripted {
            asked: Mutex::new(asked_tx),
            answers: Mutex::new(answers),
        };
        let switches = CardSwitches::new(&Cards::default());
        let service = WeatherService::new(Box::new(source), Arc::clone(&switches));
        (service, switches, asked, answer)
    }

    fn settings(on: bool, city: &str) -> WeatherSettings {
        WeatherSettings {
            on,
            city: City::new(city, "", 1.0, 2.0),
            side: WeatherSide::Date,
            plain: false,
        }
    }

    fn soon(check: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !check() {
            assert!(Instant::now() < until, "it did not happen in time");
            thread::sleep(Duration::from_millis(5));
        }
    }

    const SHORT: Duration = Duration::from_millis(150);

    #[test]
    fn nothing_is_asked_while_it_is_off_or_has_no_city() {
        let (service, switches, asked, _answer) = service();
        service.apply(&WeatherSettings::default());
        service.apply(&settings(false, "Exampleville"));
        service.apply(&settings(true, ""));
        assert!(asked.recv_timeout(SHORT).is_err());
        assert!(!service.lock().started);
        assert!(switches.weather().is_none());
    }

    #[test]
    fn the_weather_arrives_and_leaves_with_the_switch() {
        let (service, switches, asked, answer) = service();
        service.apply(&settings(true, "Exampleville"));
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            "Exampleville"
        );
        answer.send(Ok(REPORT)).unwrap();
        soon(|| switches.weather().is_some());
        let weather = switches.weather().unwrap();
        assert_eq!((weather.place.as_str(), weather.temp), ("Exampleville", 27));
        // Another side: nothing is asked again and the weather stays.
        let mut right = settings(true, "Exampleville");
        right.side = WeatherSide::Right;
        right.plain = true;
        service.apply(&right);
        assert_eq!(switches.weather().unwrap().side, WeatherSide::Right);
        assert!(switches.weather().unwrap().plain);
        assert!(asked.recv_timeout(SHORT).is_err());
        service.apply(&settings(false, "Exampleville"));
        assert!(switches.weather().is_none());
        assert!(asked.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn an_answer_for_the_city_before_is_not_used() {
        let (service, switches, asked, answer) = service();
        service.apply(&settings(true, "First"));
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            "First"
        );
        service.apply(&settings(true, "Second"));
        answer.send(Ok(REPORT)).unwrap();
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            "Second"
        );
        assert!(switches.weather().is_none());
        answer.send(Ok(REPORT)).unwrap();
        soon(|| {
            switches
                .weather()
                .is_some_and(|weather| weather.place == "Second")
        });
    }

    #[test]
    fn a_failure_is_tried_again_later_and_less_often() {
        let (service, switches, _asked, answer) = service();
        let city = settings(true, "Exampleville").city.unwrap();
        service.lock().settings = settings(true, "Exampleville");
        for pause in RETRY.into_iter().chain([EVERY]) {
            answer.send(Err(Problem::Status(500))).unwrap();
            assert_eq!(service.ask(&city, 0), pause);
            assert!(service.failing());
        }
        answer.send(Ok(REPORT)).unwrap();
        assert_eq!(service.ask(&city, 0), EVERY);
        assert!(!service.failing());
        // The last weather stays during a failure; the sampler drops it when it is too old.
        answer.send(Err(Problem::Answer)).unwrap();
        assert_eq!(service.ask(&city, 0), RETRY[0]);
        assert!(switches.weather().is_some());
    }

    #[test]
    fn a_search_gives_cities_to_pick_from() {
        let (service, _switches, _asked, _answer) = service();
        assert_eq!(service.found(), Search::Idle);
        service.search("Exampleville".to_string());
        soon(|| service.found() != Search::Running);
        assert_eq!(service.take(1), None);
        assert_eq!(service.take(0).unwrap().name, "Exampleville");
        assert_eq!(service.found(), Search::Idle);
        assert_eq!(service.take(0), None);
        service.search("offline".to_string());
        soon(|| service.found() == Search::Failed);
    }
}

//! The collector: one `Sampler` per OS lives in `pulso-metrics`; this module owns the 1 s
//! tick and gives the samplers the cadence and staleness rules they share.
//!
//! M1 decision on the open question of M0: the `Sampler` trait stays as frozen. A sampler
//! returns the whole document for a tick, so `time` (which must change on every tick, also on
//! a failed one) and `error` (the error of this very tick) are the sampler's job. The rules
//! every OS sampler must follow are written once, here, as `Section`: a section is read every
//! N ticks, and after a failed read it keeps its last value for at most `STALE_AFTER`.
//! The scheduler below calls `sample` once per second, publishes the result and survives a
//! sampler that panics.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::headless::StopFlag;
use crate::model::{COLLECTOR_RESTARTING_JSON, Stats};
use crate::publish::StatsCell;

/// Time between two samples.
pub const TICK: Duration = Duration::from_secs(1);

/// Disks are read on every 10th tick: they change slowly.
pub const DISKS_EVERY_TICKS: u64 = 10;

/// A section that fails keeps its last value for this long, then becomes null or empty.
pub const STALE_AFTER: Duration = Duration::from_secs(5);

/// A GPU sample older than this is dropped (the GPU is read on its own thread every 2 s).
pub const GPU_MAX_AGE: Duration = Duration::from_secs(6);

/// How often a sleeping worker looks at the stop flag.
pub const STOP_POLL: Duration = Duration::from_millis(100);

/// Source of complete `/api/stats` samples.
pub trait Sampler: Send {
    /// Takes the sample for collector tick `tick` (one tick per second, starting at 0).
    fn sample(&mut self, tick: u64) -> Stats;
}

/// One part of the sample (disks, network, ...) with its cadence and staleness rule.
#[derive(Debug, Clone)]
pub struct Section<T> {
    every: u64,
    value: Option<T>,
    failing_since: Option<Instant>,
}

impl<T> Section<T> {
    /// A section that is read on every `every`-th tick (1 = every tick).
    pub fn new(every: u64) -> Self {
        Self {
            every: every.max(1),
            value: None,
            failing_since: None,
        }
    }

    /// True when the section should be read on this tick: on its cadence, and on every tick
    /// while it has no fresh value.
    pub fn is_due(&self, tick: u64) -> bool {
        let unhealthy = self.value.is_none() || self.failing_since.is_some();
        unhealthy || tick.is_multiple_of(self.every)
    }

    /// Records a successful read.
    pub fn store(&mut self, value: T) {
        self.value = Some(value);
        self.failing_since = None;
    }

    /// Records a failed read at `now`. The last value stays visible for `STALE_AFTER`,
    /// counted from the first failure in a row.
    pub fn fail(&mut self, now: Instant) {
        let since = *self.failing_since.get_or_insert(now);
        if now.saturating_duration_since(since) > STALE_AFTER {
            self.value = None;
        }
    }

    /// The value to publish, if there is one that is not stale.
    pub fn get(&self) -> Option<&T> {
        self.value.as_ref()
    }
}

/// Runs the collector on the calling thread until `stop` is set: one sample per `TICK`,
/// published to `cell`. A sampler that panics costs that tick only.
pub fn run_collector(mut sampler: Box<dyn Sampler>, cell: &StatsCell, stop: &StopFlag) {
    let mut tick: u64 = 0;
    let mut wake = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        publish_tick(sampler.as_mut(), tick, cell);
        tick = tick.wrapping_add(1);
        // A late tick is not made up for: after a stall the next sample is one tick away.
        wake = (wake + TICK).max(Instant::now());
        sleep_until(wake, stop);
    }
}

/// Starts `run_collector` on its own thread.
pub fn spawn_collector(
    sampler: Box<dyn Sampler>,
    cell: StatsCell,
    stop: StopFlag,
) -> io::Result<JoinHandle<()>> {
    let builder = thread::Builder::new().name("pulso-collector".to_string());
    builder.spawn(move || run_collector(sampler, &cell, &stop))
}

fn publish_tick(sampler: &mut dyn Sampler, tick: u64, cell: &StatsCell) {
    let sampled = catch_unwind(AssertUnwindSafe(|| sampler.sample(tick)));
    let published = match sampled {
        Ok(stats) => cell.publish(&stats).is_ok(),
        Err(_) => false,
    };
    if !published {
        log::error!("the collector failed on tick {tick}");
        cell.set_json(COLLECTOR_RESTARTING_JSON);
    }
}

/// Sleeps until `wake`, in short slices so a stop request is noticed quickly.
pub fn sleep_until(wake: Instant, stop: &StopFlag) {
    while !stop.load(Ordering::SeqCst) {
        let left = wake.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        thread::sleep(left.min(STOP_POLL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cpu, INITIAL_JSON, Net, Ram};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct Counting {
        fail_on: Option<u64>,
    }

    impl Sampler for Counting {
        fn sample(&mut self, tick: u64) -> Stats {
            assert!(self.fail_on != Some(tick), "planned failure");
            Stats {
                ready: tick > 0,
                time: format!("2026-01-01T00:00:{tick:02}"),
                host: "TEST".to_string(),
                uptime: Some(tick),
                cpu: Cpu {
                    total: Some(1.0),
                    cores: Vec::new(),
                },
                ram: Ram { used: 1, total: 2 },
                disks: Vec::new(),
                net: Net { down: 0, up: 0 },
                gpu: None,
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
    }

    fn wait_for(cell: &StatsCell, wanted: &str) -> bool {
        let give_up = Instant::now() + Duration::from_secs(10);
        while Instant::now() < give_up {
            if cell.get().contains(wanted) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn the_collector_publishes_and_stops() {
        let cell = StatsCell::new();
        assert_eq!(&*cell.get(), INITIAL_JSON);
        let stop: StopFlag = Arc::new(AtomicBool::new(false));
        let sampler = Box::new(Counting { fail_on: None });
        let worker = spawn_collector(sampler, cell.clone(), Arc::clone(&stop)).unwrap();
        // The test sampler is ready from the second tick on, about one second after the start.
        assert!(wait_for(&cell, "\"ready\":true"));
        assert!(cell.get().contains("\"host\":\"TEST\""));
        stop.store(true, Ordering::SeqCst);
        worker.join().unwrap();
    }

    #[test]
    fn each_tick_is_published_with_its_own_time() {
        let cell = StatsCell::new();
        let mut sampler = Counting { fail_on: None };
        publish_tick(&mut sampler, 0, &cell);
        assert!(cell.get().contains("\"time\":\"2026-01-01T00:00:00\""));
        assert!(cell.get().contains("\"ready\":false"));
        publish_tick(&mut sampler, 1, &cell);
        assert!(cell.get().contains("\"time\":\"2026-01-01T00:00:01\""));
        assert!(cell.get().contains("\"ready\":true"));
    }

    #[test]
    fn a_failing_sampler_costs_one_tick() {
        let cell = StatsCell::new();
        let mut sampler = Counting { fail_on: Some(0) };
        publish_tick(&mut sampler, 0, &cell);
        assert_eq!(&*cell.get(), COLLECTOR_RESTARTING_JSON);
        publish_tick(&mut sampler, 1, &cell);
        assert!(cell.get().contains("\"time\":\"2026-01-01T00:00:01\""));
    }

    #[test]
    fn a_section_follows_its_cadence() {
        let mut disks: Section<u32> = Section::new(DISKS_EVERY_TICKS);
        assert!(disks.is_due(0));
        assert!(disks.is_due(3), "no value yet: read on every tick");
        disks.store(7);
        assert_eq!(disks.get(), Some(&7));
        assert!(!disks.is_due(3));
        assert!(!disks.is_due(9));
        assert!(disks.is_due(10));
        assert!(disks.is_due(20));
        let every_tick: Section<u32> = Section::new(0);
        assert!(every_tick.is_due(7));
    }

    #[test]
    fn a_failing_section_keeps_its_value_for_five_seconds() {
        let start = Instant::now();
        let mut net: Section<u32> = Section::new(1);
        net.store(5);
        net.fail(start);
        assert_eq!(net.get(), Some(&5));
        assert!(net.is_due(3), "a failing section is read again at once");
        net.fail(start + Duration::from_secs(5));
        assert_eq!(net.get(), Some(&5));
        net.fail(start + Duration::from_secs(6));
        assert!(net.get().is_none());
        net.store(9);
        net.fail(start + Duration::from_secs(7));
        // The five seconds start again after a good read.
        assert_eq!(net.get(), Some(&9));
    }
}

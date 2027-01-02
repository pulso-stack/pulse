//! Deterministic sampler: the same tick always gives the same sample. Used by the tests, by
//! `pulso-headless --fake-metrics` and as the sampler on Linux.

use pulso_core::model::{Cpu, Disk, Gpu, Net, Program, Ram, Stats, round1};
use pulso_core::sampler::Sampler;
use pulso_core::weather::{Weather, WeatherSide};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// An example of the weather, always the same: a rainy day.
pub fn weather() -> Weather {
    Weather {
        place: "Exampleville".to_string(),
        temp: 18,
        high: 21,
        low: 14,
        code: 61,
        day: true,
        age: 0,
        side: WeatherSide::Date,
        plain: false,
    }
}

/// A `Sampler` whose values depend only on the tick number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FakeSampler;

impl Sampler for FakeSampler {
    fn sample(&mut self, tick: u64) -> Stats {
        let phase = tick % 50;
        let step = phase as f64;
        let second = tick % 60;
        let minute = tick / 60 % 60;
        let hour = tick / 3600 % 24;
        let total = match tick {
            0 => None,
            _ => Some(round1(10.0 + step)),
        };
        let cpu = Cpu {
            total,
            cores: vec![round1(5.0 + step), round1(15.0 + step)],
        };
        let ram = Ram {
            used: 6 * GIB + phase * MIB,
            total: 16 * GIB,
        };
        let disk = Disk {
            name: "C:".to_string(),
            label: Some("Fake".to_string()),
            total: 500 * GIB,
            free: 125 * GIB,
            usage: 75.0,
        };
        let net = Net {
            down: 1000 * phase,
            up: 100 * phase,
        };
        let gpu = Gpu {
            name: Some("Fake GPU".to_string()),
            usage: Some(round1(20.0 + step)),
            temp: Some(40),
            mem_used: Some(GIB),
            mem_total: Some(4 * GIB),
        };
        Stats {
            ready: tick > 0,
            time: format!("2026-01-01T{hour:02}:{minute:02}:{second:02}"),
            host: "FAKE-PC".to_string(),
            uptime: Some(tick.saturating_add(3600)),
            cpu,
            ram,
            disks: vec![disk],
            net,
            gpu: Some(gpu),
            error: None,
            ai: None,
            processes: Some(programs()),
            hidden: Vec::new(),
            theme: Default::default(),
            order: Default::default(),
            clock_shape: Default::default(),
            ai_shape: pulso_core::model::Shape::Wide,
            boxes: Default::default(),
            weather: None,
        }
    }
}

/// Five made-up programs, busiest first.
fn programs() -> Vec<Program> {
    let list = [
        ("example-browser", 12.5, 1843),
        ("example-editor", 6.0, 912),
        ("example-game", 3.4, 640),
        ("example-music", 1.2, 210),
        ("example-chat", 0.3, 180),
    ];
    list.map(|(name, cpu, mib)| Program {
        name: name.to_string(),
        cpu,
        ram: mib * MIB,
    })
    .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_tick_gives_the_same_sample() {
        let mut first = FakeSampler;
        let mut second = FakeSampler;
        assert_eq!(first.sample(7), second.sample(7));
    }

    #[test]
    fn first_tick_is_not_ready() {
        let stats = FakeSampler.sample(0);
        assert!(!stats.ready);
        assert_eq!(stats.cpu.total, None);
    }

    #[test]
    fn later_ticks_are_ready_and_the_clock_moves() {
        let stats = FakeSampler.sample(3661);
        assert!(stats.ready);
        assert_eq!(stats.time, "2026-01-01T01:01:01");
    }
}

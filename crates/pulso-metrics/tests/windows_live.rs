//! The real Windows sampler on the machine running the tests (a GitHub runner in CI): the
//! contract rules of plan 3.5 that hold on any PC, and `gpu` null or valid.
#![cfg(windows)]

use std::thread;
use std::time::{Duration, Instant};

use pulso_core::cards::{CardSwitches, Cards};
use pulso_core::model::{Card, MAX_PROGRAMS, Stats};
use pulso_metrics::system_sampler;

fn assert_contract(stats: &Stats) {
    assert_eq!(stats.time.len(), 19, "time {}", stats.time);
    assert_eq!(&stats.time[10..11], "T");
    assert!(!stats.host.is_empty());
    assert!(
        stats.uptime.is_some_and(|seconds| seconds > 0),
        "{:?}",
        stats.uptime
    );
    assert!(stats.ram.total > 0 && stats.ram.used > 0 && stats.ram.used <= stats.ram.total);
    assert!(!stats.disks.is_empty(), "no fixed disk");
    for disk in &stats.disks {
        assert_eq!(disk.name.len(), 2, "{disk:?}");
        assert!(disk.name.ends_with(':'), "{disk:?}");
        assert!(disk.total > 0 && disk.free <= disk.total, "{disk:?}");
        assert!((0.0..=100.0).contains(&disk.usage), "{disk:?}");
        assert_ne!(disk.label.as_deref(), Some(""), "{disk:?}");
    }
    if let Some(gpu) = &stats.gpu {
        if let Some(usage) = gpu.usage {
            assert!((0.0..=100.0).contains(&usage), "{gpu:?}");
        }
        if let (Some(used), Some(total)) = (gpu.mem_used, gpu.mem_total) {
            assert!(used <= total, "{gpu:?}");
        }
        assert!(
            gpu.name.is_some() || gpu.usage.is_some() || gpu.mem_used.is_some(),
            "a GPU object must carry something: {gpu:?}"
        );
    }
    assert_eq!(stats.error, None);
}

#[test]
fn real_metrics_follow_the_contract() {
    let mut sampler = system_sampler(&CardSwitches::new(&Cards::default()));
    let first = sampler.sample(0);
    assert!(!first.ready, "ready only from the second tick");
    assert_eq!(first.cpu.total, None);
    assert_contract(&first);

    // The GPU thread reads every 2 s; give it time for one sample.
    thread::sleep(Duration::from_millis(2500));
    let second = sampler.sample(1);
    assert!(second.ready);
    let total = second.cpu.total.unwrap();
    assert!((0.0..=100.0).contains(&total), "{total}");
    assert!(!second.cpu.cores.is_empty());
    assert!(
        second
            .cpu
            .cores
            .iter()
            .all(|core| (0.0..=100.0).contains(core))
    );
    assert_contract(&second);
    assert_ne!(first.time, second.time, "the clock moves on every tick");

    println!("sample: {}", summary(&second));
    println!("gpu on this machine: {:?}", second.gpu);
}

#[test]
fn the_programs_are_read_only_while_their_card_is_shown() {
    let switches = CardSwitches::new(&Cards::default());
    let mut sampler = system_sampler(&switches);
    assert_eq!(sampler.sample(0).processes, None, "off by default");
    switches.set(Card::Processes, true);
    let first = sampler.sample(1).processes;
    assert_eq!(first, None, "processor time needs two reads");
    thread::sleep(Duration::from_millis(1100));
    let started = Instant::now();
    let list = sampler.sample(2).processes.unwrap();
    println!("sample with programs in {:?}: {list:?}", started.elapsed());
    assert!(!list.is_empty() && list.len() <= MAX_PROGRAMS, "{list:?}");
    for program in &list {
        assert!(!program.name.is_empty(), "{program:?}");
        assert!(!program.name.contains(['\\', '/', ':']), "{program:?}");
        assert!(
            !program.name.to_lowercase().ends_with(".exe"),
            "{program:?}"
        );
        assert!((0.0..=100.0).contains(&program.cpu), "{program:?}");
    }
    assert!(list.iter().any(|program| program.ram > 0), "{list:?}");
    switches.set(Card::Processes, false);
    assert_eq!(sampler.sample(3).processes, None);
}

/// A readable one-line summary without a JSON dependency.
fn summary(stats: &Stats) -> String {
    format!(
        "host={} cpu={:?} ram={}/{} disks={} net={:?} gpu={}",
        stats.host,
        stats.cpu.total,
        stats.ram.used,
        stats.ram.total,
        stats.disks.len(),
        stats.net,
        stats.gpu.is_some()
    )
}

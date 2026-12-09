//! CPU, RAM and uptime through `sysinfo` (feature `system`), with a `GetSystemTimes` fallback
//! for `cpu.total` when sysinfo's counters give nothing.

use pulso_core::model::{Cpu, Ram, round1};
use sysinfo::System;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::GetSystemTimes;

use super::parse::{self, SystemTimes};

/// CPU and memory reader. The first `read` only takes the baseline (CPU usage is a rate), so
/// `cpu.total` is null on the first tick and known from the second one on.
pub struct CpuRam {
    system: Option<System>,
    primed: bool,
    times: Option<SystemTimes>,
}

impl Default for CpuRam {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuRam {
    /// A reader with no baseline yet.
    pub fn new() -> Self {
        Self {
            system: System::new().ok(),
            primed: false,
            times: None,
        }
    }

    /// CPU usage since the previous call, and memory now (`None` when it cannot be read).
    pub fn read(&mut self) -> (Cpu, Option<Ram>) {
        if self.system.is_none() {
            self.system = System::new().ok();
        }
        let times = system_times();
        let fallback = match (self.times, times) {
            (Some(before), Some(now)) => parse::cpu_from_times(before, now),
            _ => None,
        };
        self.times = times;

        let mut cores = Vec::new();
        let mut total = None;
        let mut ram = None;
        if let Some(system) = self.system.as_mut() {
            system.refresh_cpu_usage();
            system.refresh_memory();
            cores = system
                .cpus()
                .iter()
                .map(|cpu| percent(f64::from(cpu.usage())))
                .collect();
            total = Some(percent(f64::from(system.global_cpu_usage())));
            let installed = system.total_memory();
            if installed > 0 {
                let used = installed.saturating_sub(system.available_memory());
                ram = Some(Ram {
                    used,
                    total: installed,
                });
            }
        }

        // sysinfo reads English PDH counters; when they are broken it reports exactly 0 for
        // the machine and every core. Then GetSystemTimes gives the total (cores stay as read).
        let counters_silent =
            total.is_none_or(|value| value == 0.0) && cores.iter().all(|&core| core == 0.0);
        if counters_silent && fallback.is_some() {
            total = fallback;
        }
        if !self.primed {
            self.primed = true;
            total = None;
        }
        (Cpu { total, cores }, ram)
    }
}

/// Seconds since boot, or `None` when unknown.
pub fn uptime() -> Option<u64> {
    System::uptime().ok().filter(|&seconds| seconds > 0)
}

fn percent(value: f64) -> f64 {
    match value.is_finite() {
        true => round1(value.clamp(0.0, 100.0)),
        false => 0.0,
    }
}

fn system_times() -> Option<SystemTimes> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the three pointers are to live, writable FILETIME values owned by this frame.
    let result = unsafe {
        GetSystemTimes(
            Some(&raw mut idle),
            Some(&raw mut kernel),
            Some(&raw mut user),
        )
    };
    result.ok()?;
    Some(SystemTimes {
        idle: filetime(idle),
        kernel: filetime(kernel),
        user: filetime(user),
    })
}

fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn first_read_is_the_baseline_then_values_follow() {
        let mut reader = CpuRam::new();
        let (cpu, ram) = reader.read();
        assert_eq!(cpu.total, None);
        let ram = ram.unwrap();
        assert!(
            ram.total > 0 && ram.used > 0 && ram.used <= ram.total,
            "{ram:?}"
        );
        thread::sleep(Duration::from_millis(1100));
        let (cpu, _) = reader.read();
        let total = cpu.total.unwrap();
        assert!((0.0..=100.0).contains(&total), "{total}");
        assert!(!cpu.cores.is_empty());
        assert!(cpu.cores.iter().all(|core| (0.0..=100.0).contains(core)));
    }

    #[test]
    fn the_machine_has_been_up_for_a_while() {
        assert!(uptime().unwrap() > 0);
    }

    #[test]
    fn system_times_move_forward() {
        let before = system_times().unwrap();
        thread::sleep(Duration::from_millis(200));
        let now = system_times().unwrap();
        assert!(now.kernel + now.user > before.kernel + before.user);
    }
}

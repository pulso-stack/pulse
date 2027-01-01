//! The Windows `Sampler`: puts the collectors together on the 1 s tick of `pulso-core`.
//!
//! - CPU, RAM, uptime, network, clock: every tick. Disks: every `DISKS_EVERY_TICKS` ticks.
//! - Disks and network follow the shared `Section` rule: after a failed read the last value
//!   stays for `STALE_AFTER`, and the failure is this tick's `error`.
//! - GPU: its own thread every 2 s (nvidia-smi when present and signer-checked, else the PDH
//!   counters); the collector only takes the latest sample and drops it after `GPU_MAX_AGE`.
//!   A PC without a readable GPU has `gpu: null`, which is not an error. nvidia-smi is checked
//!   again whenever its size or last-write time changes, and looked for again every
//!   `GPU_RETRY` while it is missing or refused; a PDH query that stops collecting is closed
//!   and reopened after `GPU_RETRY`.
//! - Host: the computer name, else `%COMPUTERNAME%`; when neither gives a name the tick
//!   reports an `error` (the contract requires a non-empty `host`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::model::{Disk, Gpu, Net, Ram, Stats};
use pulso_core::sampler::{DISKS_EVERY_TICKS, GPU_MAX_AGE, STOP_POLL, Sampler, Section};

use super::gpu_nvidia_smi::{NvidiaSmi, Unavailable};
use super::gpu_pdh::PdhGpu;
use super::{cpu_ram, disks, host_clock, net};

/// Time between two GPU reads.
pub const GPU_EVERY: Duration = Duration::from_secs(2);
/// Time between two attempts to open the PDH GPU counters (missing or broken) or to find and
/// check nvidia-smi again (missing or refused).
const GPU_RETRY: Duration = Duration::from_secs(60);

/// Real metrics of this Windows PC.
pub struct WindowsSampler {
    host: String,
    cpu_ram: cpu_ram::CpuRam,
    disks: Section<Vec<Disk>>,
    net_meter: net::NetMeter,
    net: Section<Net>,
    gpu: Arc<GpuShared>,
}

impl Default for WindowsSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsSampler {
    /// Creates the sampler and starts its GPU thread.
    pub fn new() -> Self {
        let gpu = Arc::new(GpuShared::default());
        let worker = Arc::clone(&gpu);
        let spawned = thread::Builder::new()
            .name("pulso-gpu".to_string())
            .spawn(move || gpu_loop(&worker));
        if let Err(error) = spawned {
            log::error!("could not start the GPU thread: {error}");
        }
        Self {
            host: read_host(),
            cpu_ram: cpu_ram::CpuRam::new(),
            disks: Section::new(DISKS_EVERY_TICKS),
            net_meter: net::NetMeter::new(),
            net: Section::new(1),
            gpu,
        }
    }
}

impl Drop for WindowsSampler {
    fn drop(&mut self) {
        self.gpu.stop.store(true, Ordering::SeqCst);
    }
}

impl Sampler for WindowsSampler {
    fn sample(&mut self, tick: u64) -> Stats {
        let time = host_clock::local_time();
        let mut errors: Vec<String> = Vec::new();

        if self.host.is_empty() {
            self.host = read_host();
            if self.host.is_empty() {
                errors.push("host: could not be read".to_string());
            }
        }

        let (cpu, ram) = self.cpu_ram.read();
        let ram = ram.unwrap_or_else(|| {
            errors.push("memory: could not be read".to_string());
            Ram { used: 0, total: 0 }
        });

        if self.disks.is_due(tick) {
            match disks::read() {
                Ok(list) => self.disks.store(list),
                Err(error) => {
                    self.disks.fail(Instant::now());
                    errors.push(format!("disks: {error}"));
                }
            }
        }

        match self.net_meter.read() {
            Ok(rates) => self.net.store(rates),
            Err(error) => {
                self.net.fail(Instant::now());
                errors.push(format!("network: {error}"));
            }
        }

        Stats {
            ready: cpu.total.is_some(),
            time,
            host: self.host.clone(),
            uptime: cpu_ram::uptime(),
            cpu,
            ram,
            disks: self.disks.get().cloned().unwrap_or_default(),
            net: self.net.get().cloned().unwrap_or(Net { down: 0, up: 0 }),
            gpu: self.gpu.latest(),
            error: (!errors.is_empty()).then(|| errors.join("; ")),
            ai: None,
            processes: None,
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

/// The computer name, else `%COMPUTERNAME%`, else "" (the caller reports the error).
fn read_host() -> String {
    host_clock::computer_name()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::env::var("COMPUTERNAME")
                .ok()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_default()
}

/// What the GPU thread shares with the collector.
#[derive(Default)]
struct GpuShared {
    latest: Mutex<Option<(Instant, Option<Gpu>)>>,
    stop: AtomicBool,
}

impl GpuShared {
    /// The latest GPU sample if it is fresh enough.
    fn latest(&self) -> Option<Gpu> {
        let latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        match latest.as_ref() {
            Some((at, gpu)) if at.elapsed() <= GPU_MAX_AGE => gpu.clone(),
            _ => None,
        }
    }

    fn publish(&self, gpu: Option<Gpu>) {
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        *latest = Some((Instant::now(), gpu));
    }
}

/// Which source gave the last GPU sample (logged only when it changes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuSource {
    NvidiaSmi,
    Counters,
    Nothing,
}

/// nvidia-smi as the GPU thread tracks it: the checked program, when to look again, and the
/// last reason it was not used (logged only when it changes).
struct NvidiaState {
    smi: Option<NvidiaSmi>,
    retry_at: Instant,
    last_refusal: Option<Unavailable>,
}

impl NvidiaState {
    fn new() -> Self {
        let mut state = Self {
            smi: None,
            retry_at: Instant::now(),
            last_refusal: None,
        };
        state.refresh();
        state
    }

    /// Drops a checked nvidia-smi whose file changed and, when none is held and the retry
    /// time has come, finds and checks it again. Returns the program to run, if any.
    fn refresh(&mut self) -> Option<&NvidiaSmi> {
        if self.smi.as_ref().is_some_and(|smi| !smi.unchanged()) {
            log::info!("GPU: nvidia-smi changed on disk; checking its signer again");
            self.smi = None;
            // A changed file is checked right away; `retry_at` limits only the next attempts.
            self.retry_at = Instant::now();
        }
        if self.smi.is_none() && Instant::now() >= self.retry_at {
            self.retry_at = Instant::now() + GPU_RETRY;
            match NvidiaSmi::locate() {
                Ok(smi) => {
                    log::info!(
                        "GPU: using the signer-checked nvidia-smi at {}",
                        smi.path().display()
                    );
                    self.last_refusal = None;
                    self.smi = Some(smi);
                }
                Err(reason) => {
                    if self.last_refusal.as_ref() != Some(&reason) {
                        match &reason {
                            Unavailable::Missing => log::debug!("GPU: no nvidia-smi in System32"),
                            other => log::warn!("GPU: nvidia-smi is not used: {other:?}"),
                        }
                        self.last_refusal = Some(reason);
                    }
                }
            }
        }
        self.smi.as_ref()
    }
}

fn gpu_loop(shared: &GpuShared) {
    let mut nvidia = NvidiaState::new();
    let mut pdh: Option<PdhGpu> = None;
    let mut pdh_retry_at = Instant::now();
    let mut source: Option<GpuSource> = None;
    let mut wake = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        let mut sample = nvidia.refresh().and_then(NvidiaSmi::read);
        let mut now_source = GpuSource::NvidiaSmi;
        if sample.is_none() {
            now_source = GpuSource::Counters;
            if pdh.is_none() && Instant::now() >= pdh_retry_at {
                match PdhGpu::open() {
                    Ok(opened) => pdh = Some(opened),
                    Err(status) => {
                        if source.is_none() {
                            log::info!(
                                "GPU: no GPU performance counters ({status:#x}); gpu stays null"
                            );
                        }
                        pdh_retry_at = Instant::now() + GPU_RETRY;
                    }
                }
            }
            sample = match pdh.as_mut().map(PdhGpu::read) {
                Some(Ok(gpu)) => gpu,
                Some(Err(status)) => {
                    // Dropping the query closes it; a new one is opened after GPU_RETRY.
                    log::info!(
                        "GPU: the performance counters stopped collecting ({status:#x}); reopening later"
                    );
                    pdh = None;
                    pdh_retry_at = Instant::now() + GPU_RETRY;
                    None
                }
                None => None,
            };
        }
        if sample.is_none() {
            now_source = GpuSource::Nothing;
        }
        if source != Some(now_source) {
            log::info!("GPU source: {now_source:?}");
            source = Some(now_source);
        }
        shared.publish(sample);
        wake = (wake + GPU_EVERY).max(Instant::now());
        wait_until(wake, &shared.stop);
    }
}

fn wait_until(wake: Instant, stop: &AtomicBool) {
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

    #[test]
    fn a_stale_gpu_sample_is_dropped() {
        let shared = GpuShared::default();
        assert_eq!(shared.latest(), None);
        let gpu = Gpu {
            name: None,
            usage: Some(1.0),
            temp: None,
            mem_used: Some(1),
            mem_total: None,
        };
        shared.publish(Some(gpu.clone()));
        assert_eq!(shared.latest(), Some(gpu.clone()));
        let old = Instant::now().checked_sub(GPU_MAX_AGE + Duration::from_secs(1));
        if let Some(old) = old {
            *shared.latest.lock().unwrap() = Some((old, Some(gpu)));
            assert_eq!(shared.latest(), None);
        }
    }
}

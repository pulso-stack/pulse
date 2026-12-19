//! Pulso metrics: one `Sampler` per OS plus a deterministic fake (also the Linux sampler).
//!
//! `unsafe` is allowed only under `src/windows` and `src/macos`, each block with a
//! `// SAFETY:` comment. Because this crate has a module called `windows`, code at the crate
//! root must name the `windows` crate as `::windows`.

pub mod fake;
pub mod macos;
pub mod programs;
pub mod windows;

use std::sync::Arc;

use pulso_core::cards::CardSwitches;
use pulso_core::sampler::Sampler;

/// Returns the metrics source for this OS. The running programs are read only while `switches`
/// shows their card.
pub fn system_sampler(switches: &Arc<CardSwitches>) -> Box<dyn Sampler> {
    os_sampler(switches)
}

/// Windows: real metrics (M2).
#[cfg(windows)]
fn os_sampler(switches: &Arc<CardSwitches>) -> Box<dyn Sampler> {
    let sampler = Box::new(crate::windows::WindowsSampler::new());
    crate::windows::programs::with_programs(sampler, Arc::clone(switches))
}

/// Every other OS. TODO(M3): the macOS sampler; until then macOS and Linux get the fake one.
#[cfg(not(windows))]
fn os_sampler(_switches: &Arc<CardSwitches>) -> Box<dyn Sampler> {
    Box::new(fake::FakeSampler)
}

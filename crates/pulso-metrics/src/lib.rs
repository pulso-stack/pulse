//! Pulso metrics: one `Sampler` per OS plus a deterministic fake (also the Linux sampler).
//!
//! `unsafe` is allowed only under `src/windows` and `src/macos`, each block with a
//! `// SAFETY:` comment. Because this crate has a module called `windows`, code at the crate
//! root must name the `windows` crate as `::windows`.

pub mod fake;
pub mod macos;
pub mod windows;

use pulso_core::sampler::Sampler;

/// Returns the metrics source for this OS.
pub fn system_sampler() -> Box<dyn Sampler> {
    os_sampler()
}

/// Windows: real metrics (M2).
#[cfg(windows)]
fn os_sampler() -> Box<dyn Sampler> {
    Box::new(crate::windows::WindowsSampler::new())
}

/// Every other OS. TODO(M3): the macOS sampler; until then macOS and Linux get the fake one.
#[cfg(not(windows))]
fn os_sampler() -> Box<dyn Sampler> {
    Box::new(fake::FakeSampler)
}

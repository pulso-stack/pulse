//! Windows collectors. Only `parse` (pure parsers, tested with fixtures) is built on every OS.

#[cfg(windows)]
pub mod cpu_ram;
#[cfg(windows)]
pub mod disks;
#[cfg(windows)]
pub mod gpu_nvidia_smi;
#[cfg(windows)]
pub mod gpu_pdh;
#[cfg(windows)]
pub mod host_clock;
#[cfg(windows)]
pub mod net;
pub mod parse;
#[cfg(windows)]
pub mod programs;
#[cfg(windows)]
pub mod sampler;
#[cfg(windows)]
pub mod trust;

#[cfg(windows)]
pub use sampler::WindowsSampler;

//! macOS collectors. Only `parse` (pure parsers, tested with fixtures) is built on every OS.

#[cfg(target_os = "macos")]
pub mod cpu_ram;
#[cfg(target_os = "macos")]
pub mod disks;
#[cfg(target_os = "macos")]
pub mod gpu_ioreg;
#[cfg(target_os = "macos")]
pub mod host_clock;
#[cfg(target_os = "macos")]
pub mod net;
pub mod parse;

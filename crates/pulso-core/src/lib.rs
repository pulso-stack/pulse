//! Pulso core: the `/api/stats` model, the collector, the localhost HTTP server, configuration
//! and the status bus. No UI and no OS FFI: this crate builds and is tested on Linux too.
//!
//! M0 froze the public interfaces (`Stats`, `Sampler`, `StatsCell`, `AppStatus`,
//! `run_headless`); M1 filled them in and added, without changing them, `headless::start`,
//! the `contract` checker and the HTTP server under `http`.

#![forbid(unsafe_code)]

pub mod ai;
pub mod atomic;
pub mod cards;
pub mod config;
pub mod contract;
pub mod error;
pub mod headless;
pub mod http;
pub mod logging;
pub mod model;
pub mod paths;
pub mod publish;
pub mod sampler;
pub mod sky;
pub mod status;
pub mod validate;
pub mod weather;

pub use error::CoreError;
pub use headless::{HeadlessParts, PhoneService, StopFlag, run_headless};
pub use model::{Cpu, Disk, Gpu, Net, Ram, Stats};
pub use publish::StatsCell;
pub use sampler::Sampler;
pub use status::{AppStatus, StatusReceiver, StatusSender, status_channel};

/// The dashboard page served at `/` and `/index.html`: the repository's `index.html`, unchanged.
pub const INDEX_HTML: &[u8] = include_bytes!("../../../index.html");

//! Pulso adb: talks to Google's adb server over its smart-socket protocol, drives the phone
//! (reverse, stay awake, landscape, open page, restore) and downloads the pinned
//! platform-tools.
//!
//! `AdbBackend` and `ListenerOwner` are the interfaces frozen in M0. The adb server is an
//! untrusted peer: every read is bounded and every field validated.
//!
//! - `wire`: smart-socket client (the real `AdbBackend`); `devices`: device list and choice.
//! - `server`: start only when nothing listens, stop only what is Pulso's own.
//! - `phone` + `journal` + `commands` + `browser`: what changes on the phone and its undo.
//! - `locate`, `pin`, `fetch`, `extract`: finding or downloading the pinned adb.

#![forbid(unsafe_code)]

pub mod backend;
pub mod browser;
pub mod commands;
pub mod devices;
pub mod error;
pub mod extract;
pub mod fetch;
pub mod journal;
pub mod locate;
pub mod owner;
pub mod phone;
pub mod pin;
pub mod server;
#[cfg(any(test, feature = "test-seams"))]
pub mod testkit;
pub mod wire;

pub use backend::{AdbBackend, DeviceInfo, DeviceState, ReverseRule, ShellOutput};
pub use error::AdbError;
pub use owner::{ListenerOwner, PortOwner};

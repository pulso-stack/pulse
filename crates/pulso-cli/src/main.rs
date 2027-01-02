//! `pulso-headless`: the server, collector and phone loop without any UI. CI only, never shipped.
//!
//! Modes (see `args::USAGE`): serve the dashboard until the process is stopped, check a
//! running server against the `/api/stats` contract, or print the SHA-256 of the embedded page.
//! It reads no settings file and writes none: every setting comes from the command line, and
//! the log goes to standard error.
//!
//! M1 serves the dashboard on this PC only. The phone options are parsed and validated, and
//! `phone_service` is the one place where M4b hands the adb-backed `PhoneService` to
//! `pulso_core::headless`.

mod args;

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use pulso_core::cards::{self, CardSwitches, Cards};
use pulso_core::config::Config;
use pulso_core::contract::{self, Level};
use pulso_core::headless::{self, HeadlessParts, PhoneService, StopFlag};
use pulso_core::logging;
use pulso_core::model::Card;
use pulso_core::sampler::Sampler;
use pulso_core::status::{StatusReceiver, status_channel};
use pulso_metrics::fake::FakeSampler;
use sha2::{Digest, Sha256};

use crate::args::{Mode, ServeOptions, USAGE};

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// How long `--check-contract` waits for the first complete sample (as `tests/smoke.ps1`).
const CONTRACT_WAIT: Duration = Duration::from_secs(30);

fn main() -> ExitCode {
    let args = match arguments() {
        Ok(args) => args,
        Err(message) => return usage_error(&message),
    };
    match args::parse(&args) {
        Ok(Mode::Help) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Mode::PrintPageHash) => {
            println!("{}", page_hash());
            ExitCode::SUCCESS
        }
        Ok(Mode::CheckContract { url, level }) => check_contract(&url, level),
        Ok(Mode::Serve(options)) => serve(options),
        Err(message) => usage_error(&message),
    }
}

/// The arguments after the program name.
fn arguments() -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(text) => args.push(text),
            Err(_) => return Err("arguments must be valid Unicode".to_string()),
        }
    }
    Ok(args)
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("pulso-headless: {message}");
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// Returns the SHA-256 of the embedded dashboard page as 64 lowercase hex digits.
fn page_hash() -> String {
    let digest = Sha256::digest(pulso_core::INDEX_HTML);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

/// `--check-contract`: prints the checked sample, or every problem found in it.
fn check_contract(url: &str, level: Level) -> ExitCode {
    match contract::check_url(url, level, CONTRACT_WAIT) {
        Ok(document) => {
            println!("{document}");
            println!("contract kept ({level:?})");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("pulso-headless: {url}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The serving mode: runs until the process is stopped from outside.
fn serve(options: ServeOptions) -> ExitCode {
    let _log = match logging::init_stderr() {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("pulso-headless: {error}");
            None
        }
    };
    let phone = phone_service(&options);
    // The cards of a new installation, changed by the three options.
    let mut shown = Cards::default();
    shown.set(Card::Processes, options.top_processes);
    shown.set(Card::Weather, options.weather);
    for card in &options.hidden {
        shown.set(*card, false);
    }
    let switches = CardSwitches::new(&shown);
    switches.set_order(options.order);
    if options.weather {
        switches.set_weather(Some(pulso_metrics::fake::weather()));
    }
    let mut sampler: Box<dyn Sampler> = match options.fake_metrics {
        true => Box::new(FakeSampler),
        false => pulso_metrics::system_sampler(&switches),
    };
    if let Some(dir) = options.ai_dir {
        sampler = pulso_core::ai::with_ai(sampler, dir);
    }
    sampler = cards::with_cards(sampler, switches);
    let config = Config {
        port: options.port,
        serial: options.serial,
        browser: options.browser,
        keep_phone: options.keep_phone,
        ..Config::default()
    };
    let (status, statuses) = status_channel();
    thread::spawn(move || log_statuses(statuses));
    let stop: StopFlag = Arc::new(AtomicBool::new(false));
    let parts = HeadlessParts {
        config,
        sampler,
        phone,
        status,
        stop,
    };
    let running = match headless::start(parts) {
        Ok(running) => running,
        Err(error) => {
            eprintln!("pulso-headless: {error}");
            return ExitCode::FAILURE;
        }
    };
    let port = running.port();
    println!("Pulso: server at http://localhost:{port}/");
    let _ = std::io::stdout().flush();
    running.wait();
    ExitCode::SUCCESS
}

/// The phone loop for the serving mode. M1 has none, so the dashboard is served on this PC
/// only; M4b returns the adb-backed service here.
fn phone_service(options: &ServeOptions) -> Option<Box<dyn PhoneService>> {
    let names_a_phone = options.serial.is_some() || options.browser.is_some();
    let changes_the_phone = options.keep_phone || options.allow_emulator;
    if names_a_phone || changes_the_phone {
        log::warn!("phone options are accepted but not used yet: serving on this PC only");
    }
    None
}

/// Writes every status change to the log; ends when the last sender is gone.
fn log_statuses(statuses: StatusReceiver) {
    for status in statuses {
        log::info!("status: {status:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulso_core::http::csp;

    #[test]
    fn page_hash_is_64_lowercase_hex_digits() {
        let hash = page_hash();
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| HEX_DIGITS.contains(&b)));
    }

    #[test]
    fn embedded_page_is_not_empty() {
        assert!(!pulso_core::INDEX_HTML.is_empty());
    }

    #[test]
    fn the_csp_digest_of_the_core_matches_the_sha2_crate() {
        let page = pulso_core::INDEX_HTML;
        let fixed: [&[u8]; 4] = [b"", b"abc", page, &page[..1000]];
        let mut samples = fixed.to_vec();
        samples.extend(csp::inline_blocks(page, "style"));
        samples.extend(csp::inline_blocks(page, "script"));
        assert_eq!(samples.len(), 6);
        for sample in samples {
            let expected: Vec<u8> = Sha256::digest(sample).into_iter().collect();
            assert_eq!(csp::sha256(sample).to_vec(), expected);
        }
    }

    #[test]
    fn no_phone_service_exists_before_m4b() {
        let options = ServeOptions {
            serial: Some("emulator-5554".to_string()),
            ..ServeOptions::default()
        };
        assert!(phone_service(&options).is_none());
        assert!(phone_service(&ServeOptions::default()).is_none());
    }
}

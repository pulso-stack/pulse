//! Command line of `pulso-headless`. Every value is checked against its grammar here, before
//! anything else sees it; an unknown argument is an error, never ignored.

use std::path::PathBuf;

use pulso_core::config::PortSetting;
use pulso_core::contract::Level;
use pulso_core::model::{Card, CardOrder};
use pulso_core::validate::{is_valid_package, is_valid_serial, parse_port};

/// Help text, printed for `--help` and after a usage error.
pub const USAGE: &str = "\
pulso-headless: the Pulso server, collector and phone loop without any UI (CI tool).

Serve the dashboard until the process is stopped:
  pulso-headless [--port auto|N] [--serial S] [--browser PACKAGE] [--keep-phone]
                 [--allow-emulator] [--fake-metrics] [--ai-dir DIR] [--hide-cards LIST]
                 [--card-order LIST] [--top-processes] [--weather]
  --ai-dir DIR adds the AI agent sessions found in DIR (the state files written by
  pulso --ai-hook) to /api/stats.
  --hide-cards LIST hides dashboard cards, as the switches of the Pulso window do. LIST is
  card names with commas between them: clock, ai, cpu, ram, gpu, net, processes, disks,
  weather.
  --card-order LIST puts the cards in this order. LIST names every card once, as above.
  --top-processes shows the card with the names of the busiest programs. It is hidden without
  this option, as in a new installation.
  --weather shows the Weather card with an example, always the same. Nothing is asked for.

Other modes:
  pulso-headless --check-contract URL [--strict]
      Fetch /api/stats from URL (this machine only), wait for a complete sample and check it
      against the v0-compatible schema, or with --strict against the strict Rust contract.
  pulso-headless --print-page-hash
      Print the SHA-256 of the embedded dashboard page.
  pulso-headless --help

Exit status: 0 success, 1 failure, 2 wrong usage.
";

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// `--help`.
    Help,
    /// `--print-page-hash`.
    PrintPageHash,
    /// `--check-contract <url> [--strict]`.
    CheckContract {
        /// Where the server under test listens.
        url: String,
        /// Which contract level to check.
        level: Level,
    },
    /// Serve the dashboard.
    Serve(ServeOptions),
}

/// Options of the serving mode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServeOptions {
    /// `--port auto|N`; "auto" when absent.
    pub port: PortSetting,
    /// `--serial S`: use this phone only.
    pub serial: Option<String>,
    /// `--browser PACKAGE`: open the page with this browser.
    pub browser: Option<String>,
    /// `--keep-phone`: leave the phone as it is on exit.
    pub keep_phone: bool,
    /// `--allow-emulator`: accept `emulator-*` devices (the e2e job).
    pub allow_emulator: bool,
    /// `--fake-metrics`: serve the deterministic fake sampler.
    pub fake_metrics: bool,
    /// `--ai-dir DIR`: add the AI agent sessions of this folder.
    pub ai_dir: Option<PathBuf>,
    /// `--hide-cards LIST`: the dashboard cards that are not shown.
    pub hidden: Vec<Card>,
    /// `--card-order LIST`: the order of the dashboard cards.
    pub order: CardOrder,
    /// `--top-processes`: show the card of the busiest programs (off otherwise).
    pub top_processes: bool,
    /// `--weather`: show the Weather card with an example (off otherwise).
    pub weather: bool,
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Mode, String> {
    let mut options = ServeOptions::default();
    let mut check_url = None;
    let mut strict = false;
    let mut print_hash = false;
    let mut help = false;
    let mut serving_flags = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--help" | "-h" => help = true,
            "--print-page-hash" => print_hash = true,
            "--strict" => strict = true,
            "--check-contract" => check_url = Some(value_of(arg, &mut rest)?),
            "--keep-phone" => options.keep_phone = true,
            "--allow-emulator" => options.allow_emulator = true,
            "--fake-metrics" => options.fake_metrics = true,
            "--top-processes" => options.top_processes = true,
            "--weather" => options.weather = true,
            "--port" => options.port = port_setting(&value_of(arg, &mut rest)?)?,
            "--serial" => options.serial = Some(serial(value_of(arg, &mut rest)?)?),
            "--browser" => options.browser = Some(package(value_of(arg, &mut rest)?)?),
            "--ai-dir" => options.ai_dir = Some(PathBuf::from(value_of(arg, &mut rest)?)),
            "--hide-cards" => options.hidden = cards(&value_of(arg, &mut rest)?)?,
            "--card-order" => options.order = order(&value_of(arg, &mut rest)?)?,
            other => return Err(format!("unknown argument: {other}")),
        }
        serving_flags |= is_serving_flag(arg);
    }
    if help {
        return Ok(Mode::Help);
    }
    if print_hash {
        return Ok(Mode::PrintPageHash);
    }
    let level = match strict {
        true => Level::Strict,
        false => Level::V0Compat,
    };
    match check_url {
        Some(_) if serving_flags => Err("--check-contract takes only --strict".to_string()),
        Some(url) => Ok(Mode::CheckContract { url, level }),
        None if strict => Err("--strict needs --check-contract".to_string()),
        None => Ok(Mode::Serve(options)),
    }
}

fn is_serving_flag(arg: &str) -> bool {
    let flags = [
        "--port",
        "--serial",
        "--browser",
        "--keep-phone",
        "--allow-emulator",
        "--fake-metrics",
        "--ai-dir",
        "--hide-cards",
        "--card-order",
        "--top-processes",
        "--weather",
    ];
    flags.contains(&arg)
}

fn value_of(flag: &str, rest: &mut std::slice::Iter<'_, String>) -> Result<String, String> {
    match rest.next() {
        Some(value) => Ok(value.clone()),
        None => Err(format!("{flag} needs a value")),
    }
}

fn port_setting(text: &str) -> Result<PortSetting, String> {
    if text == "auto" {
        return Ok(PortSetting::Auto);
    }
    match parse_port(text) {
        Some(port) => Ok(PortSetting::Fixed(port)),
        None => Err(format!("--port must be auto or 1024..65535, not {text}")),
    }
}

/// The cards named in `text`, each one once.
fn cards(text: &str) -> Result<Vec<Card>, String> {
    let mut named = Vec::new();
    for name in text.split(',') {
        match Card::from_name(name) {
            Some(card) if !named.contains(&card) => named.push(card),
            Some(_) => return Err(format!("--hide-cards names {name} twice")),
            None => return Err(format!("--hide-cards does not know the card \"{name}\"")),
        }
    }
    Ok(named)
}

fn order(text: &str) -> Result<CardOrder, String> {
    CardOrder::from_names(text)
        .ok_or_else(|| "--card-order must name every card exactly once".to_string())
}

fn serial(text: String) -> Result<String, String> {
    match is_valid_serial(&text) {
        true => Ok(text),
        false => Err("--serial has characters a phone serial cannot have".to_string()),
    }
}

fn package(text: String) -> Result<String, String> {
    match is_valid_package(&text) {
        true => Ok(text),
        false => Err("--browser must be an Android package name".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Mode, String> {
        let args: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        parse(&args)
    }

    #[test]
    fn no_arguments_serve_with_the_defaults() {
        let expected = Mode::Serve(ServeOptions::default());
        assert_eq!(parse_words(&[]), Ok(expected));
    }

    #[test]
    fn serving_options_are_read() {
        let words = [
            "--port",
            "9090",
            "--serial",
            "emulator-5554",
            "--browser",
            "com.android.chrome",
            "--keep-phone",
            "--allow-emulator",
            "--fake-metrics",
            "--ai-dir",
            "ai-state",
            "--hide-cards",
            "disks,clock",
            "--card-order",
            "disks,ai,cpu,ram,gpu,net,weather,processes,clock",
            "--top-processes",
            "--weather",
        ];
        let expected = ServeOptions {
            port: PortSetting::Fixed(9090),
            serial: Some("emulator-5554".to_string()),
            browser: Some("com.android.chrome".to_string()),
            keep_phone: true,
            allow_emulator: true,
            fake_metrics: true,
            ai_dir: Some(PathBuf::from("ai-state")),
            hidden: vec![Card::Disks, Card::Clock],
            order: CardOrder::from_names("disks,ai,cpu,ram,gpu,net,weather,processes,clock")
                .unwrap(),
            top_processes: true,
            weather: true,
        };
        assert_eq!(parse_words(&words), Ok(Mode::Serve(expected)));
        let auto = parse_words(&["--port", "auto"]);
        assert_eq!(auto, Ok(Mode::Serve(ServeOptions::default())));
    }

    #[test]
    fn values_are_checked_against_their_grammar() {
        let bad: [&[&str]; 17] = [
            &["--ai-dir"],
            &["--hide-cards"],
            &["--hide-cards", ""],
            &["--hide-cards", "gpu,"],
            &["--hide-cards", "gpu,gpu"],
            &["--hide-cards", "GPU"],
            &["--card-order"],
            &["--card-order", "gpu,cpu"],
            &["--port", "80"],
            &["--port", "8080x"],
            &["--port", "65536"],
            &["--port"],
            &["--serial", "a;reboot"],
            &["--serial"],
            &["--browser", "com.x/.Main"],
            &["--browser", "$(id)"],
            &["--bogus"],
        ];
        for words in bad {
            assert!(parse_words(words).is_err(), "{words:?}");
        }
    }

    #[test]
    fn contract_mode() {
        let url = "http://localhost:8080".to_string();
        let compat = Mode::CheckContract {
            url: url.clone(),
            level: Level::V0Compat,
        };
        let words = ["--check-contract", "http://localhost:8080"];
        assert_eq!(parse_words(&words), Ok(compat));
        let strict = Mode::CheckContract {
            url,
            level: Level::Strict,
        };
        let words = ["--strict", "--check-contract", "http://localhost:8080"];
        assert_eq!(parse_words(&words), Ok(strict));
        assert!(parse_words(&["--check-contract"]).is_err());
        assert!(parse_words(&["--strict"]).is_err());
        let mixed = [
            "--check-contract",
            "http://localhost:8080",
            "--fake-metrics",
        ];
        assert!(parse_words(&mixed).is_err());
        let with_ai = ["--check-contract", "http://localhost:8080", "--ai-dir", "x"];
        assert!(parse_words(&with_ai).is_err());
        let with_cards = [
            "--check-contract",
            "http://localhost:8080",
            "--hide-cards",
            "gpu",
        ];
        assert!(parse_words(&with_cards).is_err());
    }

    #[test]
    fn help_and_page_hash_win_over_everything_else() {
        let help = parse_words(&["--fake-metrics", "--help"]);
        assert_eq!(help, Ok(Mode::Help));
        assert_eq!(parse_words(&["-h"]), Ok(Mode::Help));
        let hash = parse_words(&["--print-page-hash", "--fake-metrics"]);
        assert_eq!(hash, Ok(Mode::PrintPageHash));
    }

    #[test]
    fn the_usage_text_names_every_flag() {
        let flags = [
            "--port",
            "--serial",
            "--browser",
            "--keep-phone",
            "--allow-emulator",
            "--fake-metrics",
            "--check-contract",
            "--strict",
            "--print-page-hash",
            "--ai-dir",
            "--hide-cards",
            "--card-order",
        ];
        for flag in flags {
            assert!(USAGE.contains(flag), "{flag}");
        }
    }
}

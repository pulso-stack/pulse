//! Command-line modes of the one binary (plan 3.2), decided before Tauri starts.
//!
//! The exe is GUI-subsystem in release builds and prints nothing: every mode reports through
//! its exit code and the log only.

use std::path::PathBuf;

use pulso_core::config::{Config, PortSetting};
use pulso_core::validate;

/// Exit code: success.
pub const EXIT_OK: u8 = 0;
/// Exit code: the mode ran and failed (self-test failed, install cancelled, ...).
pub const EXIT_FAILURE: u8 = 1;
/// Exit code: the command line is invalid.
/// Never 2: to Claude Code that code of a hook means "block this prompt".
pub const EXIT_USAGE: u8 = 64;
/// Exit code: the mode exists but its milestone has not landed yet.
pub const EXIT_NOT_IMPLEMENTED: u8 = 3;

/// Longest hold time accepted by `--ui-hold`, in seconds.
pub const MAX_HOLD_SECS: u64 = 60;

/// Settings given on the command line; they win over `config.json` for this run only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// `--port <n|auto>`.
    pub port: Option<PortSetting>,
    /// `--serial <serial>`.
    pub serial: Option<String>,
    /// `--browser <package>`.
    pub browser: Option<String>,
    /// `--keep-phone`.
    pub keep_phone: bool,
}

impl Overrides {
    /// Writes the overrides into `config`.
    pub fn apply(&self, config: &mut Config) {
        if let Some(port) = self.port {
            config.port = port;
        }
        if let Some(serial) = &self.serial {
            config.serial = Some(serial.clone());
        }
        if let Some(browser) = &self.browser {
            config.browser = Some(browser.clone());
        }
        if self.keep_phone {
            config.keep_phone = true;
        }
    }
}

/// How the normal app starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Started by the user: the window opens on first run.
    Normal,
    /// `--autostart`: started at sign-in, tray only.
    Autostart,
    /// `--show-window`: open the window right away.
    ShowWindow,
}

/// What `--ui-selftest` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelftestOptions {
    /// Where the JSON report is written.
    pub out: PathBuf,
    /// `--ui-state <key>`: a scripted state instead of the real phone loop.
    pub state: Option<String>,
    /// `--ui-hold <secs>`: keep the rendered window on screen this long (screenshots).
    pub hold_secs: u64,
}

/// The mode of this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Tray app (and window).
    App {
        /// How it starts.
        start: Start,
        /// Command-line settings.
        overrides: Overrides,
    },
    /// Server + collector + phone loop, no UI.
    Headless {
        /// Command-line settings.
        overrides: Overrides,
    },
    /// The installer (M7).
    Install {
        /// `--quiet` (ci-hooks builds only).
        quiet: bool,
    },
    /// The uninstaller (M7).
    Uninstall {
        /// `--uninstall-stage2`.
        stage2: bool,
        /// `--quiet` (ci-hooks builds only).
        quiet: bool,
    },
    /// Ask the running Pulso to quit.
    Quit,
    /// Open the window, record what it rendered, exit (CI).
    UiSelftest(SelftestOptions),
    /// One Claude Code hook event on standard input (`pulso_core::ai::hook`).
    AiHook,
    /// Claude Code's status line bridge (`pulso_core::ai::statusline`).
    StatusLine {
        /// `--pass-through`: print the input for the user's own status line command.
        pass_through: bool,
    },
}

/// The one flag that picks the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeFlag {
    Headless,
    Install,
    Uninstall,
    UninstallStage2,
    Quit,
    UiSelftest,
    AiHook,
    StatusLine,
}

fn take_value<'a>(args: &'a [String], index: &mut usize, flag: &str) -> Result<&'a str, String> {
    *index += 1;
    match args.get(*index) {
        Some(value) if !value.starts_with("--") => Ok(value.as_str()),
        _ => Err(format!("{flag} needs a value")),
    }
}

fn set_mode(slot: &mut Option<ModeFlag>, flag: ModeFlag) -> Result<(), String> {
    match slot {
        Some(_) => Err(
            "only one of --headless, --install, --uninstall, --quit, --ui-selftest, --ai-hook and --statusline may be given"
                .to_string(),
        ),
        None => {
            *slot = Some(flag);
            Ok(())
        }
    }
}

fn parse_port(text: &str) -> Result<PortSetting, String> {
    if text == "auto" {
        return Ok(PortSetting::Auto);
    }
    match validate::parse_port(text) {
        Some(port) => Ok(PortSetting::Fixed(port)),
        None => Err(format!(
            "--port must be \"auto\" or a number from 1024 to 65535, not \"{text}\""
        )),
    }
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Mode, String> {
    let mut mode: Option<ModeFlag> = None;
    let mut start = Start::Normal;
    let mut overrides = Overrides::default();
    let mut quiet = false;
    let mut out: Option<PathBuf> = None;
    let mut state: Option<String> = None;
    let mut hold_secs = 0;
    let mut pass_through = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--headless" => set_mode(&mut mode, ModeFlag::Headless)?,
            "--install" => set_mode(&mut mode, ModeFlag::Install)?,
            "--uninstall" => set_mode(&mut mode, ModeFlag::Uninstall)?,
            "--uninstall-stage2" => set_mode(&mut mode, ModeFlag::UninstallStage2)?,
            "--quit" => set_mode(&mut mode, ModeFlag::Quit)?,
            "--ai-hook" => set_mode(&mut mode, ModeFlag::AiHook)?,
            "--statusline" => set_mode(&mut mode, ModeFlag::StatusLine)?,
            "--pass-through" => pass_through = true,
            "--ui-selftest" => {
                set_mode(&mut mode, ModeFlag::UiSelftest)?;
                out = Some(PathBuf::from(take_value(args, &mut index, arg)?));
            }
            "--autostart" => start = Start::Autostart,
            "--show-window" => start = Start::ShowWindow,
            "--port" => overrides.port = Some(parse_port(take_value(args, &mut index, arg)?)?),
            "--serial" => {
                let serial = take_value(args, &mut index, arg)?;
                if !validate::is_valid_serial(serial) {
                    return Err("--serial is not a valid serial number".to_string());
                }
                overrides.serial = Some(serial.to_string());
            }
            "--browser" => {
                let package = take_value(args, &mut index, arg)?;
                if !validate::is_valid_package(package) {
                    return Err("--browser is not a valid package name".to_string());
                }
                overrides.browser = Some(package.to_string());
            }
            "--keep-phone" => overrides.keep_phone = true,
            "--quiet" => quiet = true,
            "--ui-state" => state = Some(take_value(args, &mut index, arg)?.to_string()),
            "--ui-hold" => {
                let text = take_value(args, &mut index, arg)?;
                hold_secs = match text.parse::<u64>() {
                    Ok(secs) if secs <= MAX_HOLD_SECS => secs,
                    _ => return Err(format!("--ui-hold must be 0 to {MAX_HOLD_SECS} seconds")),
                };
            }
            other => return Err(format!("unknown argument \"{other}\"")),
        }
        index += 1;
    }

    let installs = matches!(
        mode,
        Some(ModeFlag::Install | ModeFlag::Uninstall | ModeFlag::UninstallStage2)
    );
    if quiet && !installs {
        return Err("--quiet is only valid with --install or --uninstall".to_string());
    }
    if quiet && !cfg!(feature = "ci-hooks") {
        return Err("--quiet exists only in CI builds".to_string());
    }
    if pass_through && mode != Some(ModeFlag::StatusLine) {
        return Err("--pass-through is only valid with --statusline".to_string());
    }
    let selftest = mode == Some(ModeFlag::UiSelftest);
    if (state.is_some() || hold_secs > 0) && !selftest {
        return Err("--ui-state and --ui-hold are only valid with --ui-selftest".to_string());
    }
    let app_like = mode.is_none() || mode == Some(ModeFlag::Headless);
    if !app_like && overrides != Overrides::default() {
        return Err(
            "--port, --serial, --browser and --keep-phone only apply to the app".to_string(),
        );
    }
    if mode.is_some() && start != Start::Normal {
        return Err("--autostart and --show-window only apply to the app".to_string());
    }

    Ok(match mode {
        None => Mode::App { start, overrides },
        Some(ModeFlag::Headless) => Mode::Headless { overrides },
        Some(ModeFlag::Install) => Mode::Install { quiet },
        Some(ModeFlag::Uninstall) => Mode::Uninstall {
            stage2: false,
            quiet,
        },
        Some(ModeFlag::UninstallStage2) => Mode::Uninstall {
            stage2: true,
            quiet,
        },
        Some(ModeFlag::Quit) => Mode::Quit,
        Some(ModeFlag::AiHook) => Mode::AiHook,
        Some(ModeFlag::StatusLine) => Mode::StatusLine { pass_through },
        Some(ModeFlag::UiSelftest) => Mode::UiSelftest(SelftestOptions {
            out: out.unwrap_or_default(),
            state,
            hold_secs,
        }),
    })
}

/// What a second launch, forwarded by the single-instance plugin, asks the running app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondLaunch {
    /// Quit (`pulso --quit`).
    Quit,
    /// Started at sign-in while Pulso already runs: nothing to do.
    Ignore,
    /// Anything else: show the window.
    ShowWindow,
}

/// Decides what a second launch with `args` (program name first) asks for.
pub fn second_launch(args: &[String]) -> SecondLaunch {
    let flags = args.iter().skip(1).map(String::as_str);
    let mut answer = SecondLaunch::ShowWindow;
    for flag in flags {
        match flag {
            "--quit" => return SecondLaunch::Quit,
            "--autostart" => answer = SecondLaunch::Ignore,
            _ => {}
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| (*text).to_string()).collect()
    }

    fn app(start: Start) -> Mode {
        Mode::App {
            start,
            overrides: Overrides::default(),
        }
    }

    #[test]
    fn modes() {
        assert_eq!(parse(&args(&[])), Ok(app(Start::Normal)));
        assert_eq!(parse(&args(&["--autostart"])), Ok(app(Start::Autostart)));
        assert_eq!(parse(&args(&["--show-window"])), Ok(app(Start::ShowWindow)));
        assert_eq!(parse(&args(&["--quit"])), Ok(Mode::Quit));
        assert_eq!(parse(&args(&["--ai-hook"])), Ok(Mode::AiHook));
        let bridge = Mode::StatusLine {
            pass_through: false,
        };
        assert_eq!(parse(&args(&["--statusline"])), Ok(bridge));
        let wrapping = Mode::StatusLine { pass_through: true };
        assert_eq!(
            parse(&args(&["--statusline", "--pass-through"])),
            Ok(wrapping)
        );
        assert_eq!(
            parse(&args(&["--install"])),
            Ok(Mode::Install { quiet: false })
        );
        assert_eq!(
            parse(&args(&["--uninstall-stage2"])),
            Ok(Mode::Uninstall {
                stage2: true,
                quiet: false
            })
        );
        let headless = parse(&args(&["--headless", "--port", "8085", "--keep-phone"]));
        let overrides = Overrides {
            port: Some(PortSetting::Fixed(8085)),
            keep_phone: true,
            ..Overrides::default()
        };
        assert_eq!(headless, Ok(Mode::Headless { overrides }));
    }

    #[test]
    fn selftest_options() {
        let parsed = parse(&args(&[
            "--ui-selftest",
            "out.json",
            "--ui-state",
            "no_phone",
            "--ui-hold",
            "3",
        ]));
        let expected = Mode::UiSelftest(SelftestOptions {
            out: PathBuf::from("out.json"),
            state: Some("no_phone".to_string()),
            hold_secs: 3,
        });
        assert_eq!(parsed, Ok(expected));
        assert!(parse(&args(&["--ui-selftest"])).is_err());
        assert!(parse(&args(&["--ui-state", "no_phone"])).is_err());
        assert!(parse(&args(&["--ui-selftest", "a.json", "--ui-hold", "61"])).is_err());
    }

    #[test]
    fn invalid_command_lines() {
        assert!(parse(&args(&["--headless", "--quit"])).is_err());
        assert!(parse(&args(&["--port", "80"])).is_err());
        assert!(parse(&args(&["--port"])).is_err());
        assert!(parse(&args(&["--serial", "bad serial"])).is_err());
        assert!(parse(&args(&["--browser", "com.x;rm"])).is_err());
        assert!(parse(&args(&["--quit", "--port", "8080"])).is_err());
        assert!(parse(&args(&["--install", "--autostart"])).is_err());
        assert!(parse(&args(&["--quiet"])).is_err());
        assert!(parse(&args(&["--frobnicate"])).is_err());
        assert!(parse(&args(&["--ai-hook", "--quit"])).is_err());
        assert!(parse(&args(&["--ai-hook", "--port", "8080"])).is_err());
        assert!(parse(&args(&["--ai-hook", "--autostart"])).is_err());
        assert!(parse(&args(&["--ai-hook", "extra"])).is_err());
        assert!(parse(&args(&["--pass-through"])).is_err());
        assert!(parse(&args(&["--ai-hook", "--pass-through"])).is_err());
        assert!(parse(&args(&["--statusline", "--ai-hook"])).is_err());
        assert!(parse(&args(&["--statusline", "--show-window"])).is_err());
    }

    #[test]
    fn quiet_needs_a_ci_build() {
        let quiet = parse(&args(&["--install", "--quiet"]));
        let ci_build = cfg!(feature = "ci-hooks");
        assert_eq!(quiet.is_ok(), ci_build);
    }

    #[test]
    fn port_auto_and_overrides() {
        let parsed = parse(&args(&["--port", "auto", "--serial", "a1b2c3d4"]));
        let Ok(Mode::App { overrides, .. }) = parsed else {
            panic!("expected the app mode");
        };
        let mut config = Config {
            port: PortSetting::Fixed(8085),
            ..Config::default()
        };
        overrides.apply(&mut config);
        assert_eq!(config.port, PortSetting::Auto);
        assert_eq!(config.serial.as_deref(), Some("a1b2c3d4"));
        assert!(!config.keep_phone);
    }

    #[test]
    fn second_launches() {
        let exe = "pulso.exe";
        assert_eq!(second_launch(&args(&[exe])), SecondLaunch::ShowWindow);
        assert_eq!(second_launch(&args(&[exe, "--quit"])), SecondLaunch::Quit);
        let autostart = args(&[exe, "--autostart"]);
        assert_eq!(second_launch(&autostart), SecondLaunch::Ignore);
        let shown = args(&[exe, "--show-window"]);
        assert_eq!(second_launch(&shown), SecondLaunch::ShowWindow);
        // The program name itself is never read as a flag.
        assert_eq!(second_launch(&args(&["--quit"])), SecondLaunch::ShowWindow);
    }
}

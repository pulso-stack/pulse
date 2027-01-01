//! The supervisor (plan 3.3): owns the settings, starts the HTTP server, the collector and the
//! phone loop through `pulso_core::headless::start`, restarts them when the port changes,
//! carries status changes to the tray and the window, and builds the Tauri application.
//!
//! The main thread runs the Tauri event loop only. Everything that can block (binding ports,
//! adb, disk, the shutdown) runs on its own thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::ai::{AiReader, codex};
use pulso_core::cards::{self, CardSwitches};
use pulso_core::config::{Config, PortSetting};
use pulso_core::headless::{self, HeadlessParts, PhoneService, Running};
use pulso_core::paths::AppPaths;
use pulso_core::status::{AppStatus, StatusReceiver, StatusSender, status_channel};
use pulso_install::quit_channel::RunningInstance;
use pulso_weather::{OpenMeteo, WeatherService};
use tauri::{AppHandle, Manager, RunEvent, Wry};

use crate::ai_setup::AiPanel;
use crate::mode::{Overrides, SelftestOptions, Start};
use crate::phone_loop::{
    AdbPhoneLoop, PhoneCommand, PhoneDetails, PhoneSettings, Places, PollSource, SharedDetails,
};
use crate::selftest::{self, Scenario};
use crate::status::Shown;
use crate::{ipc, lifecycle, tray, window};

/// Marker file: the setup view was finished or skipped once.
const SETUP_DONE: &str = "setup-done";

/// Marker file: the "still running" hint was shown once.
const CLOSE_HINT_SHOWN: &str = "close-hint-shown";

/// Retry when every PC port was taken (plan 4.5).
const PORTS_RETRY: Duration = Duration::from_secs(60);

/// Shown state and when it began.
#[derive(Debug, Clone)]
pub struct StatusView {
    /// The last state reported by the workers.
    pub status: AppStatus,
    /// When it began.
    pub since: Instant,
}

/// What the self-test collects from the window.
#[derive(Debug, Default)]
pub struct SelftestProbe {
    /// The first report of the main window after it rendered the expected state.
    pub rendered: Mutex<Option<serde_json::Value>>,
    /// Commands that reached Rust from a window other than `main` (must stay 0).
    pub foreign_calls: AtomicUsize,
}

/// Everything the app shares between the event loop, the commands and the workers.
pub struct AppCore {
    /// Per-user folders.
    pub paths: AppPaths,
    /// How the app was started.
    pub start: Start,
    /// The settings as stored in `config.json`.
    file_config: Mutex<Config>,
    /// Command-line settings of this run (never written to the file).
    overrides: Overrides,
    /// The shown state.
    status: Mutex<StatusView>,
    /// Sending half of the status bus, cloned into every start of the workers.
    status_tx: StatusSender,
    /// What the phone loop knows beyond the state.
    pub details: SharedDetails,
    /// The running server, collector and phone loop.
    running: Mutex<Option<Running>>,
    /// Port of the running server.
    port: Mutex<Option<u16>>,
    /// Commands for the phone loop of the current run.
    phone_tx: Mutex<Option<Sender<PhoneCommand>>>,
    /// Set once Quit was asked for.
    quitting: AtomicBool,
    /// A start or restart of the workers is in progress.
    starting: AtomicBool,
    /// The window asked to close for the first time and shows the hint.
    pub close_hint: AtomicBool,
    /// Handles of the tray menu items that change.
    pub tray: Mutex<Option<tray::TrayHandles>>,
    /// Self-test run, when `--ui-selftest` was given.
    pub selftest: Option<SelftestOptions>,
    /// Scripted state of the self-test.
    pub scenario: Option<Scenario>,
    /// What the self-test collected.
    pub probe: SelftestProbe,
    /// The "AI coding tools" section: switches shared with the collector, last problem.
    pub ai: AiPanel,
    /// Which dashboard cards are shown, shared with the collector.
    pub cards: Arc<CardSwitches>,
    /// The weather beside the clock.
    pub weather: Arc<WeatherService>,
    /// Registration with the quit channel (M7), kept for the life of the process.
    _quit_registration: Mutex<Option<RunningInstance>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AppCore {
    fn new(
        paths: AppPaths,
        start: Start,
        overrides: Overrides,
        selftest: Option<SelftestOptions>,
        scenario: Option<Scenario>,
        status_tx: StatusSender,
    ) -> Self {
        let file = paths.config_file();
        let file_config = match Config::load(&file) {
            Ok(config) => config,
            Err(error) => {
                log::warn!("the settings file could not be read ({error}); using the defaults");
                Config::default()
            }
        };
        let ai = AiPanel::new(&file_config);
        let cards = CardSwitches::new(&file_config.cards);
        cards.set_theme(file_config.theme);
        cards.set_order(file_config.card_order);
        cards.set_clock_shape(file_config.clock_shape);
        cards.set_ai_shape(file_config.ai_shape);
        cards.set_boxes(file_config.card_boxes.clone());
        let weather = WeatherService::new(Box::new(OpenMeteo), Arc::clone(&cards));
        // The self-test reads the settings of the user but must not use the network.
        if selftest.is_none() {
            weather.apply(&file_config.weather);
        }
        Self {
            paths,
            start,
            file_config: Mutex::new(file_config),
            overrides,
            status: Mutex::new(StatusView {
                status: AppStatus::Starting,
                since: Instant::now(),
            }),
            status_tx,
            details: Arc::new(Mutex::new(PhoneDetails::default())),
            running: Mutex::new(None),
            port: Mutex::new(None),
            phone_tx: Mutex::new(None),
            quitting: AtomicBool::new(false),
            starting: AtomicBool::new(false),
            close_hint: AtomicBool::new(false),
            tray: Mutex::new(None),
            selftest,
            scenario,
            probe: SelftestProbe::default(),
            ai,
            cards,
            weather,
            _quit_registration: Mutex::new(None),
        }
    }

    /// The settings of this run: the file plus the command line.
    pub fn config(&self) -> Config {
        let mut config = lock(&self.file_config).clone();
        self.overrides.apply(&mut config);
        config
    }

    /// Changes the stored settings and writes them to `config.json`.
    pub fn update_config(&self, change: impl FnOnce(&mut Config)) {
        let mut config = lock(&self.file_config);
        change(&mut config);
        if let Err(error) = config.save(&self.paths.config_file()) {
            log::warn!("the settings could not be saved: {error}");
        }
    }

    /// The shown state.
    pub fn shown(&self) -> (Shown, Duration) {
        let view = lock(&self.status).clone();
        let consent = lock(&self.details).needs_consent;
        let shown = match consent {
            true => Shown::NeedsConsent,
            false => Shown::Core(view.status),
        };
        (shown, view.since.elapsed())
    }

    /// Back-dates the shown state (self-test of the 20 s escalations).
    pub fn age_status(&self, by: Duration) {
        let mut view = lock(&self.status);
        if let Some(earlier) = view.since.checked_sub(by) {
            view.since = earlier;
        }
    }

    fn set_status(&self, status: AppStatus) -> bool {
        let mut view = lock(&self.status);
        if view.status == status {
            return false;
        }
        view.status = status;
        view.since = Instant::now();
        true
    }

    /// The dashboard port, while the server runs.
    pub fn port(&self) -> Option<u16> {
        *lock(&self.port)
    }

    /// True once Quit was asked for.
    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    /// Marks the app as quitting; false when it already was.
    pub fn begin_quit(&self) -> bool {
        !self.quitting.swap(true, Ordering::SeqCst)
    }

    /// Takes the running workers out (for the shutdown).
    pub fn take_running(&self) -> Option<Running> {
        *lock(&self.port) = None;
        *lock(&self.phone_tx) = None;
        lock(&self.running).take()
    }

    /// Sends a command to the phone loop; false when none runs.
    pub fn phone(&self, command: PhoneCommand) -> bool {
        match lock(&self.phone_tx).as_ref() {
            Some(sender) => sender.send(command).is_ok(),
            None => false,
        }
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.paths.data_dir.join(name)
    }

    /// True when the marker file exists.
    pub fn has_marker(&self, name: &str) -> bool {
        self.marker(name).is_file()
    }

    /// Creates a marker file.
    pub fn set_marker(&self, name: &str) {
        let path = self.marker(name);
        let written =
            std::fs::create_dir_all(&self.paths.data_dir).and_then(|()| std::fs::write(&path, b""));
        if let Err(error) = written {
            log::warn!("{} could not be written: {error}", path.display());
        }
    }

    /// True while the window should show the setup checklist.
    pub fn in_setup(&self) -> bool {
        if let Some(scenario) = &self.scenario {
            return scenario.setup_view;
        }
        if lock(&self.details).seen_on_phone && !self.has_marker(SETUP_DONE) {
            self.set_marker(SETUP_DONE);
        }
        !self.has_marker(SETUP_DONE)
    }

    /// Leaves the setup view for good.
    pub fn finish_setup(&self) {
        self.set_marker(SETUP_DONE);
    }

    /// True when the "still running" hint was shown before.
    pub fn close_hint_seen(&self) -> bool {
        self.selftest.is_none() && self.has_marker(CLOSE_HINT_SHOWN)
    }

    /// Records that the "still running" hint was shown.
    pub fn close_hint_done(&self) {
        self.close_hint.store(false, Ordering::SeqCst);
        if self.selftest.is_none() {
            self.set_marker(CLOSE_HINT_SHOWN);
        }
    }

    /// Keeps the quit-channel registration for the life of the process.
    pub fn keep_registration(&self, registration: RunningInstance) {
        *lock(&self._quit_registration) = Some(registration);
    }
}

/// The phone loop of this run: the real one, or the scripted one of the self-test.
fn phone_service(core: &Arc<AppCore>, config: &Config) -> Box<dyn PhoneService> {
    if let Some(scenario) = &core.scenario {
        return Box::new(selftest::ScriptedPhone::new(
            scenario.clone(),
            Arc::clone(&core.details),
        ));
    }
    let (sender, commands) = mpsc::channel();
    *lock(&core.phone_tx) = Some(sender);
    let consent = match (pulso_adb::pin::compiled(), &config.adb_consent_version) {
        (Ok(pins), Some(accepted)) => pins.version == *accepted,
        _ => false,
    };
    let settings = PhoneSettings {
        serial: config.serial.clone(),
        browser: config.browser.clone(),
        keep_awake: config.keep_awake,
        keep_landscape: config.keep_landscape,
        keep_phone: config.keep_phone,
        consent,
        user_folder: None,
    };
    let weak: Weak<AppCore> = Arc::downgrade(core);
    let polls: PollSource = Arc::new(move || {
        let core = weak.upgrade()?;
        let running = lock(&core.running);
        running.as_ref().map(Running::polls)
    });
    Box::new(AdbPhoneLoop::new(
        settings,
        Places::in_data_dir(&core.paths.data_dir),
        commands,
        Arc::clone(&core.details),
        polls,
        pulso_install::listener_owner(),
        Box::new(pulso_adb::fetch::PinOnly),
    ))
}

/// Starts the server, the collector and the phone loop on a worker thread. While every
/// port is taken it tries again every minute.
pub fn start_services(core: &Arc<AppCore>) {
    if core.starting.swap(true, Ordering::SeqCst) {
        return;
    }
    let core = Arc::clone(core);
    let spawned = thread::Builder::new()
        .name("pulso-start".to_string())
        .spawn(move || {
            loop {
                if core.is_quitting() {
                    break;
                }
                let config = core.config();
                let parts = HeadlessParts {
                    sampler: cards::with_cards(
                        pulso_core::ai::with_reader(
                            pulso_metrics::system_sampler(&core.cards),
                            AiReader::new(core.paths.ai_dir())
                                .with_switches(Arc::clone(&core.ai.switches))
                                .with_codex(codex::home())
                                .with_kiro(pulso_install::kiro_homes),
                        ),
                        Arc::clone(&core.cards),
                    ),
                    phone: Some(phone_service(&core, &config)),
                    status: core.status_tx.clone(),
                    stop: Arc::new(AtomicBool::new(false)),
                    config: config.clone(),
                };
                match headless::start(parts) {
                    Ok(running) => {
                        let port = running.port();
                        *lock(&core.port) = Some(port);
                        *lock(&core.running) = Some(running);
                        if config.port == PortSetting::Auto && config.last_port != Some(port) {
                            core.update_config(|stored| stored.last_port = Some(port));
                        }
                        if core.is_quitting()
                            && let Some(running) = core.take_running()
                        {
                            running.shutdown();
                        }
                        break;
                    }
                    Err(error) => {
                        log::error!("the dashboard could not start: {error}");
                        thread::sleep(PORTS_RETRY);
                    }
                }
            }
            core.starting.store(false, Ordering::SeqCst);
        });
    if let Err(error) = spawned {
        log::error!("the workers could not be started: {error}");
    }
}

/// Stops the workers and starts them again with the current settings (port change).
pub fn restart_services(core: &Arc<AppCore>) {
    let core = Arc::clone(core);
    let spawned = thread::Builder::new()
        .name("pulso-restart".to_string())
        .spawn(move || {
            if let Some(running) = core.take_running() {
                running.shutdown();
            }
            start_services(&core);
        });
    if let Err(error) = spawned {
        log::error!("the workers could not be restarted: {error}");
    }
}

/// Carries every status message to the tray (the window polls `get_state`). The tray is
/// refreshed on every message, not only when the `AppStatus` changes: some changes live only
/// in `PhoneDetails` (consent missing while the status is still `Starting`). `Reporter`
/// already drops duplicate messages, so this is one main-thread closure per real change.
fn status_bridge(app: AppHandle, statuses: StatusReceiver) {
    let spawned = thread::Builder::new()
        .name("pulso-status".to_string())
        .spawn(move || {
            for status in statuses {
                let core = app.state::<Arc<AppCore>>();
                let _ = core.set_status(status);
                tray::refresh(&app);
            }
        });
    if let Err(error) = spawned {
        log::error!("the status bridge could not start: {error}");
    }
}

/// Builds the Tauri application and runs it until Quit. `quit_only` (`pulso --quit` without
/// the quit channel) only hands `--quit` to a running Pulso through the single-instance
/// plugin; when none runs, it ends at once.
pub fn run(
    paths: AppPaths,
    start: Start,
    overrides: Overrides,
    selftest_options: Option<SelftestOptions>,
    scenario: Option<Scenario>,
    quit_only: bool,
) -> u8 {
    let (status_tx, statuses) = status_channel();
    let core = Arc::new(AppCore::new(
        paths,
        start,
        overrides,
        selftest_options,
        scenario,
        status_tx,
    ));
    let setup_core = Arc::clone(&core);
    let builder = tauri::Builder::<Wry>::default()
        // Registered first: a second launch hands its arguments to this callback (in the
        // first instance) and exits before it creates anything.
        .plugin(tauri_plugin_single_instance::init(
            lifecycle::on_second_launch,
        ))
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&core))
        .invoke_handler(tauri::generate_handler![
            ipc::get_texts,
            ipc::get_state,
            ipc::run_action,
            ipc::report_rendered
        ])
        .setup(move |app| {
            if quit_only {
                log::info!("lifecycle: --quit found no running Pulso");
                log::logger().flush();
                std::process::exit(i32::from(crate::mode::EXIT_OK));
            }
            setup(app, &setup_core, statuses);
            Ok(())
        });
    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(error) => {
            log::error!("the application could not start: {error}");
            return crate::mode::EXIT_FAILURE;
        }
    };
    // `App::run` never returns (it ends the process with `std::process::exit`); `run_return`
    // hands back the code given to `AppHandle::exit`, so `main` can log and flush the log.
    let code = app.run_return(on_run_event);
    log::info!("lifecycle: exit {code}");
    u8::try_from(code).unwrap_or(1)
}

fn setup(app: &mut tauri::App, core: &Arc<AppCore>, statuses: StatusReceiver) {
    // A tray app: no Dock icon on macOS.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    let handle = app.handle().clone();
    lifecycle::register_quit_channel(&handle, core);
    let tray = match tray::build(app) {
        Ok(()) => "ok".to_string(),
        Err(error) => {
            log::error!("the tray icon could not be created: {error}");
            error.to_string()
        }
    };
    log::info!("lifecycle: tray {tray}");
    status_bridge(handle.clone(), statuses);
    start_services(core);

    if let Some(options) = core.selftest.clone() {
        selftest::spawn(handle, options, tray);
        return;
    }
    let first_run = !core.has_marker(SETUP_DONE);
    let show = match core.start {
        Start::ShowWindow => true,
        Start::Autostart => false,
        Start::Normal => first_run,
    };
    if show {
        window::show(&handle);
    }
}

fn on_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        // `code` is None when the last window was destroyed: stay in the tray. An explicit
        // `AppHandle::exit` carries a code and goes through.
        RunEvent::ExitRequested { code, api, .. } => match code {
            None => api.prevent_exit(),
            Some(code) => {
                log::info!("lifecycle: exit requested ({code})");
                lifecycle::on_exit_taken();
            }
        },
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } => log::info!("lifecycle: window {label} destroyed"),
        RunEvent::Exit => lifecycle::on_exit(app),
        _ => {}
    }
}

//! The phone loop of the app: the `PhoneService` that `pulso_core::headless` runs on its
//! `pulso-phone` thread, built from the pieces of `pulso-adb` behind its `AdbBackend` trait.
//!
//! 1. A usable adb server: one that already listens is used as it is; otherwise Pulso's own
//!    copy, a trusted copy on this PC, or (after the user accepted Google's terms) the pinned
//!    download is started (plan 5.1 - 5.3).
//! 2. Once a second: the device list, the phone to use (5.4), and the phone state machine of
//!    `pulso_adb::phone` (reverse, stay awake, landscape, open the page; re-checked every
//!    30 s).
//! 3. On stop (Quit, quit channel, uninstall): what the journal says Pulso changed is put back,
//!    bounded by [`RESTORE_BUDGET`], and Pulso's own adb server is stopped (5.3, 5.5).
//!
//! The window and the tray talk to it through [`PhoneCommand`]s; what it knows beyond
//! `AppStatus` (devices, model, whether Google's terms are needed) is in [`PhoneDetails`].
//! A panic in the loop is caught and the loop restarts (3 quick failures, then once a minute).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pulso_adb::backend::{AdbBackend, DeviceInfo, DeviceState};
use pulso_adb::devices::{self, Selection};
use pulso_adb::fetch::{self, FetchError, SignerCheck, Source};
use pulso_adb::journal::{self, Journal};
use pulso_adb::locate::{self, LocateEnv};
use pulso_adb::owner::{ListenerOwner, PortOwner};
use pulso_adb::phone::{self, Phone, PhoneError, PhoneOptions, PhoneState, RestoreOutcome};
use pulso_adb::pin::{self, HostOs};
use pulso_adb::server::{self, ServerError, ServerManager};
use pulso_adb::wire::{self, WireClient};
use pulso_core::headless::{PhoneService, StopFlag};
use pulso_core::http::PollStats;
use pulso_core::status::{AppStatus, StatusSender};

/// Longest time the restore on quit may take (plan 3.3: 10 s in total, quit included).
pub const RESTORE_BUDGET: Duration = Duration::from_secs(8);

/// How often the device list is read.
const TICK: Duration = Duration::from_secs(1);

/// How often the stop flag is looked at while waiting.
const STOP_POLL: Duration = Duration::from_millis(100);

/// Re-check of the reverse rule, stay awake and landscape (plan 5.5).
const RECHECK: Duration = Duration::from_secs(30);

/// Wait after a (re)connect before a tab is opened: a page left open retries by itself
/// (plan 4.6).
const RECONNECT_GRACE: Duration = Duration::from_secs(5);

/// A poll younger than this means the page is open.
const POLL_FRESH: Duration = Duration::from_secs(5);

/// Polls from a non-Android browser count this long after `am start` (desktop-site mode).
const AFTER_SHOW: Duration = Duration::from_secs(30);

/// Without a poll this long after `am start`, the page is "not polling".
const SHOW_PATIENCE: Duration = Duration::from_secs(15);

/// Retry of a server that is in the way (plan 4.5).
const CONFLICT_RETRY: Duration = Duration::from_secs(30);

/// Wait for the user when only they can fix it.
const USER_WAIT: Duration = Duration::from_secs(300);

/// Back-off of the automatic download retries: 1, 5, 15, then every 60 minutes.
const DOWNLOAD_BACKOFF: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(60 * 60),
];

/// Restarts after a panic: this many quickly, then once a minute.
const QUICK_RESTARTS: u32 = 3;

/// What the window and the tray ask of the phone loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneCommand {
    /// Open the dashboard on the phone now.
    Show,
    /// Try again whatever failed (server in the way, download, ...).
    Retry,
    /// The user accepted Google's terms: download if needed.
    ConsentGiven,
    /// Download the tools again (after "removed" or "could not be verified").
    DownloadTools,
    /// Look for the tools in this folder too.
    UseFolder(PathBuf),
    /// Stop Pulso's own adb server and delete the tools Pulso downloaded.
    RemoveTools,
    /// Use this phone (`None` = automatic).
    Choose(Option<String>),
    /// "Keep the phone screen on while plugged in".
    SetKeepAwake(bool),
    /// "Keep the phone in landscape".
    SetKeepLandscape(bool),
    /// "Leave the phone as it is when Pulso quits".
    SetKeepPhone(bool),
}

/// What the loop knows beyond `AppStatus`, for the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneDetails {
    /// No adb exists and Google's terms were not accepted yet.
    pub needs_consent: bool,
    /// The devices of the last device list (validated by `pulso-adb`).
    pub devices: Vec<DeviceInfo>,
    /// Serial of the phone in use.
    pub serial: Option<String>,
    /// Model of the phone in use.
    pub model: Option<String>,
    /// Serial of the one other phone offered when the chosen one is absent.
    pub candidate: Option<String>,
    /// The dashboard was seen polling from the phone at least once.
    pub seen_on_phone: bool,
}

/// The details, shared with the window.
pub type SharedDetails = Arc<Mutex<PhoneDetails>>;

/// Reads the poll statistics of the running HTTP server.
pub type PollSource = Arc<dyn Fn() -> Option<PollStats> + Send + Sync>;

/// The phone settings the loop starts with (from `config.json` and the command line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneSettings {
    /// Chosen phone; `None` = automatic.
    pub serial: Option<String>,
    /// Browser package; `None` = automatic.
    pub browser: Option<String>,
    /// Keep the screen on while plugged in.
    pub keep_awake: bool,
    /// Keep the phone in landscape.
    pub keep_landscape: bool,
    /// Leave the phone as it is on quit.
    pub keep_phone: bool,
    /// Google's terms were accepted for the pinned version.
    pub consent: bool,
    /// A folder the user picked that may hold the tools.
    pub user_folder: Option<PathBuf>,
}

/// Where the loop keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// `<data>/platform-tools`.
    pub tools_root: PathBuf,
    /// `<data>/phone-journal.json`.
    pub journal: PathBuf,
}

impl Places {
    /// The files below Pulso's data folder.
    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self {
            tools_root: data_dir.join("platform-tools"),
            journal: data_dir.join(journal::JOURNAL_FILE),
        }
    }
}

/// Sends a status only when it changed.
struct Reporter<'a> {
    sender: &'a StatusSender,
    last: Option<AppStatus>,
}

impl<'a> Reporter<'a> {
    fn new(sender: &'a StatusSender) -> Self {
        Self { sender, last: None }
    }

    fn send(&mut self, status: AppStatus) {
        if self.last.as_ref() == Some(&status) {
            return;
        }
        log::info!("status: {status:?}");
        let _ = self.sender.send(status.clone());
        self.last = Some(status);
    }
}

/// Why the loop is waiting before it looks for a server again.
enum NotReady {
    /// Retry after this long, or earlier on a command.
    RetryAfter(Duration),
}

/// What a command means for the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Nothing more to do.
    Nothing,
    /// Open the page now.
    Show,
    /// Leave the device loop and look for a server again.
    Restart,
    /// The phone choice changed.
    Reselect,
    /// Keep awake was switched.
    KeepAwake(bool),
    /// Keep in landscape was switched.
    KeepLandscape(bool),
}

/// The real phone loop.
pub struct AdbPhoneLoop {
    settings: PhoneSettings,
    places: Places,
    commands: Receiver<PhoneCommand>,
    details: SharedDetails,
    polls: PollSource,
    owner: Box<dyn ListenerOwner>,
    signer: Box<dyn SignerCheck>,
    download_attempts: usize,
    removed_by_user: bool,
}

/// Per-connection state of the device loop.
#[derive(Default)]
struct Connection {
    phone: Option<Phone>,
    connected_at: Option<Instant>,
    shown_at: Option<Instant>,
    show_failed: bool,
    polled: bool,
    next_check: Option<Instant>,
    show_requested: bool,
}

fn stopped(stop: &StopFlag) -> bool {
    stop.load(Ordering::SeqCst)
}

fn port_owner_name(owner: &PortOwner) -> Option<String> {
    match owner {
        PortOwner::Process {
            path: Some(path), ..
        } => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| pulso_core::validate::clean_model_name(name).is_some()),
        _ => None,
    }
}

/// When the last `am start` worked, the time it was sent; a failed one gives `None`, so a
/// desktop-browser poll (Preview on this PC) is not taken for the phone (see [`is_polling`]).
fn worked_show(shown_at: Option<Instant>, show_failed: bool) -> Option<Instant> {
    shown_at.filter(|_| !show_failed)
}

/// True when the page on the phone polled recently (plan 3.4: a hint, never proof).
fn is_polling(polls: Option<PollStats>, shown_at: Option<Instant>, now: Instant) -> bool {
    let Some(polls) = polls else {
        return false;
    };
    let fresh =
        |at: Option<Instant>| at.is_some_and(|at| now.saturating_duration_since(at) <= POLL_FRESH);
    let after_show = shown_at.is_some_and(|at| now.saturating_duration_since(at) <= AFTER_SHOW);
    fresh(polls.last_android) || (after_show && fresh(polls.last))
}

impl AdbPhoneLoop {
    /// A loop with the given settings; `commands` comes from the window and the tray.
    pub fn new(
        settings: PhoneSettings,
        places: Places,
        commands: Receiver<PhoneCommand>,
        details: SharedDetails,
        polls: PollSource,
        owner: Box<dyn ListenerOwner>,
        signer: Box<dyn SignerCheck>,
    ) -> Self {
        Self {
            settings,
            places,
            commands,
            details,
            polls,
            owner,
            signer,
            download_attempts: 0,
            removed_by_user: false,
        }
    }

    fn details(&self) -> std::sync::MutexGuard<'_, PhoneDetails> {
        self.details
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits up to `limit`, returning early with a command or when `stop` is set.
    fn wait(&self, limit: Duration, stop: &StopFlag) -> Option<PhoneCommand> {
        let deadline = Instant::now() + limit;
        loop {
            if stopped(stop) {
                return None;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.commands.recv_timeout(left.min(STOP_POLL)) {
                Ok(command) => return Some(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    thread::sleep(left.min(STOP_POLL));
                }
            }
        }
    }

    /// Applies a command to the settings and says what it means for the loop.
    fn apply(&mut self, command: PhoneCommand) -> Effect {
        // No full serial and no folder path (it holds the user name) in the log (plan 4.3).
        match &command {
            PhoneCommand::Choose(Some(serial)) => {
                log::info!("phone command: Choose({})", tail(serial));
            }
            PhoneCommand::UseFolder(_) => log::info!("phone command: UseFolder"),
            other => log::info!("phone command: {other:?}"),
        }
        match command {
            PhoneCommand::Show => Effect::Show,
            PhoneCommand::Retry => {
                self.download_attempts = 0;
                Effect::Restart
            }
            PhoneCommand::ConsentGiven => {
                self.settings.consent = true;
                self.removed_by_user = false;
                self.download_attempts = 0;
                self.details().needs_consent = false;
                Effect::Restart
            }
            // Not consent: without it, `ensure_server` lands in "needs consent" (plan 3.6
            // item 12); with it, the download starts at once.
            PhoneCommand::DownloadTools => {
                self.removed_by_user = false;
                self.download_attempts = 0;
                Effect::Restart
            }
            PhoneCommand::UseFolder(folder) => {
                self.settings.user_folder = Some(folder);
                self.download_attempts = 0;
                Effect::Restart
            }
            PhoneCommand::RemoveTools => {
                self.remove_tools();
                Effect::Restart
            }
            PhoneCommand::Choose(serial) => {
                self.settings.serial = serial;
                Effect::Reselect
            }
            PhoneCommand::SetKeepAwake(on) => {
                self.settings.keep_awake = on;
                Effect::KeepAwake(on)
            }
            PhoneCommand::SetKeepLandscape(on) => {
                self.settings.keep_landscape = on;
                Effect::KeepLandscape(on)
            }
            PhoneCommand::SetKeepPhone(on) => {
                self.settings.keep_phone = on;
                Effect::Nothing
            }
        }
    }

    fn manager(&self, adb_port: u16) -> ServerManager<'_> {
        ServerManager::new(
            adb_port,
            &self.places.tools_root,
            self.owner.as_ref(),
            self.signer.as_ref(),
        )
    }

    fn remove_tools(&mut self) {
        let adb_port = server::port_from_env();
        let stopped_ours = self.manager(adb_port).stop_if_ours();
        if let Err(error) = stopped_ours {
            log::warn!("Pulso's adb server could not be stopped: {error}");
        }
        match std::fs::remove_dir_all(&self.places.tools_root) {
            Ok(()) => log::info!("the Android tools were removed"),
            Err(error) => log::warn!("the Android tools could not be removed: {error}"),
        }
        self.removed_by_user = true;
    }

    fn server_failed(&self, error: ServerError, out: &mut Reporter<'_>) -> NotReady {
        log::warn!("no usable adb server: {error}");
        match error {
            ServerError::Conflict { owner } => {
                let owner = port_owner_name(&owner);
                out.send(AppStatus::AdbServerConflict { owner });
                NotReady::RetryAfter(CONFLICT_RETRY)
            }
            ServerError::Adb(_) => {
                out.send(AppStatus::AdbServerConflict { owner: None });
                NotReady::RetryAfter(CONFLICT_RETRY)
            }
            ServerError::Untrusted => {
                out.send(AppStatus::ToolsUnverified);
                NotReady::RetryAfter(USER_WAIT)
            }
            ServerError::NoBinary
            | ServerError::Spawn(_)
            | ServerError::StartTimeout
            | ServerError::StartFailed => {
                out.send(AppStatus::ToolsRemoved);
                NotReady::RetryAfter(USER_WAIT)
            }
        }
    }

    fn download_failed(&mut self, error: &FetchError, out: &mut Reporter<'_>) -> NotReady {
        log::warn!("the Android tools could not be installed: {error}");
        out.send(error.status());
        let index = self.download_attempts.min(DOWNLOAD_BACKOFF.len() - 1);
        self.download_attempts += 1;
        match error {
            FetchError::Network(_) | FetchError::Status(_) => {
                NotReady::RetryAfter(DOWNLOAD_BACKOFF[index])
            }
            _ => NotReady::RetryAfter(USER_WAIT),
        }
    }

    /// Makes sure a usable adb server listens on `adb_port`.
    fn ensure_server(&mut self, adb_port: u16, out: &mut Reporter<'_>) -> Result<(), NotReady> {
        let listening = self.manager(adb_port).ensure(None);
        match listening {
            Ok(protocol) => {
                log::info!("adb server answers (protocol {protocol})");
                return Ok(());
            }
            Err(ServerError::NoBinary) => {}
            Err(error) => return Err(self.server_failed(error, out)),
        }
        let Some(os) = HostOs::current() else {
            out.send(AppStatus::PcOnly);
            return Err(NotReady::RetryAfter(USER_WAIT));
        };
        let version = match pin::compiled() {
            Ok(pins) => pins.version,
            Err(error) => {
                log::error!("the compiled platform-tools pin is invalid: {error:?}");
                out.send(AppStatus::ToolsDownloadFailed);
                return Err(NotReady::RetryAfter(USER_WAIT));
            }
        };
        let root = self.places.tools_root.clone();
        let env = LocateEnv::from_process(&root, self.settings.user_folder.as_deref());
        let found = locate::locate(&env, os, &version, self.signer.as_ref());
        let adb = match found {
            Some(candidate) => {
                log::info!("using adb at {}", candidate.adb.display());
                candidate.adb
            }
            None if self.removed_by_user => {
                out.send(AppStatus::ToolsRemoved);
                return Err(NotReady::RetryAfter(USER_WAIT));
            }
            None if !self.settings.consent => {
                self.details().needs_consent = true;
                out.send(AppStatus::Starting);
                return Err(NotReady::RetryAfter(USER_WAIT));
            }
            None => match self.download(os, out) {
                Ok(installed) => installed.adb,
                Err(error) => return Err(self.download_failed(&error, out)),
            },
        };
        let started = self.manager(adb_port).ensure(Some(&adb));
        match started {
            Ok(protocol) => {
                log::info!("adb server started (protocol {protocol})");
                self.download_attempts = 0;
                let removed = locate::remove_other_versions(&root, &version_folder(&adb, &version));
                if removed > 0 {
                    log::info!("{removed} older Android tools folder(s) removed");
                }
                Ok(())
            }
            Err(error) => Err(self.server_failed(error, out)),
        }
    }

    fn download(&self, os: HostOs, out: &mut Reporter<'_>) -> Result<fetch::Installed, FetchError> {
        let source = Source::production(os)?;
        out.send(AppStatus::ToolsDownloading { percent: 0 });
        let mut progress = |percent: u8| out.send(AppStatus::ToolsDownloading { percent });
        let installed = fetch::install(
            &source,
            self.signer.as_ref(),
            &self.places.tools_root,
            &mut progress,
        )?;
        log::info!("Android tools {} installed", installed.version);
        Ok(installed)
    }

    fn options(&self, port: u16) -> PhoneOptions {
        PhoneOptions {
            port,
            keep_awake: self.settings.keep_awake,
            keep_landscape: self.settings.keep_landscape,
            browser: self.settings.browser.clone(),
        }
    }

    fn set_devices(&self, devices: &[DeviceInfo]) {
        self.details().devices = devices.to_vec();
    }

    /// Drives the phone until the server goes away, a command asks for a restart or `stop`.
    fn drive(
        &mut self,
        port: u16,
        adb_port: u16,
        journal: &mut Journal,
        out: &mut Reporter<'_>,
        stop: &StopFlag,
    ) {
        let mut client = WireClient::new(adb_port).with_stop_flag(Arc::clone(stop));
        let mut link = Connection::default();
        loop {
            if stopped(stop) {
                return;
            }
            let list = match client.devices() {
                Ok(list) => list,
                Err(error) => {
                    log::warn!("the adb server stopped answering: {error}");
                    return;
                }
            };
            self.set_devices(&list);
            let selection = devices::select(&list, self.settings.serial.as_deref(), false);
            self.step(selection, port, &mut client, journal, &mut link, out);

            if let Some(command) = self.wait(TICK, stop) {
                // Put the phone back before the tools go: without them nothing can restore
                // stay awake or the rotation, not even Quit.
                if command == PhoneCommand::RemoveTools
                    && let Some(mut old) = link.phone.take()
                {
                    let outcome = old.restore(&mut client, journal);
                    log::info!("tools removed; restore: {outcome:?}");
                }
                match self.apply(command) {
                    Effect::Nothing => {}
                    Effect::Show => link.show_requested = true,
                    Effect::Restart => return,
                    Effect::Reselect => {
                        if let Some(mut old) = link.phone.take() {
                            let outcome = old.restore(&mut client, journal);
                            log::info!("phone choice changed; restore: {outcome:?}");
                        }
                        link = Connection::default();
                    }
                    Effect::KeepAwake(on) => {
                        if let Some(phone) = link.phone.as_mut() {
                            let now = journal::unix_now();
                            match phone.set_keep_awake(on, &mut client, journal, now) {
                                Ok(RestoreOutcome::StayAwakeStuck) => {
                                    out.send(AppStatus::RestoreFailed)
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    log::warn!("keep awake could not be changed: {error}")
                                }
                            }
                        }
                    }
                    Effect::KeepLandscape(on) => {
                        if let Some(phone) = link.phone.as_mut() {
                            let now = journal::unix_now();
                            match phone.set_keep_landscape(on, &mut client, journal, now) {
                                // The next look at the phone (every 30 s) tries again.
                                Ok(RestoreOutcome::RotationStuck) => {
                                    log::warn!("the phone did not take its rotation back yet")
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    log::warn!("landscape could not be changed: {error}")
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// One look at the devices.
    fn step(
        &mut self,
        selection: Selection,
        port: u16,
        client: &mut WireClient,
        journal: &mut Journal,
        link: &mut Connection,
        out: &mut Reporter<'_>,
    ) {
        let device = match selection {
            Selection::Use(device) | Selection::NotReady(device) => device,
            Selection::NoDevice => {
                let pending = self.lost(link, journal);
                if pending && !self.settings.keep_phone {
                    out.send(AppStatus::UnpluggedBeforeRestore);
                } else {
                    out.send(AppStatus::NoPhone);
                }
                return;
            }
            Selection::Choose(_) => {
                self.lost(link, journal);
                out.send(AppStatus::ChoosePhone);
                return;
            }
            Selection::ConfiguredAbsent { candidate } => {
                self.lost(link, journal);
                let model = candidate
                    .as_ref()
                    .map(|device| device.model.clone().unwrap_or_else(|| tail(&device.serial)));
                self.details().candidate = candidate.map(|device| device.serial);
                out.send(AppStatus::ChosenPhoneAbsent { candidate: model });
                return;
            }
        };
        {
            let mut details = self.details();
            details.serial = Some(device.serial.clone());
            details.model = device.model.clone();
            details.candidate = None;
        }
        let same = link
            .phone
            .as_ref()
            .is_some_and(|phone| phone.serial() == device.serial);
        if !same {
            *link = Connection {
                phone: Phone::new(&device.serial, self.options(port)),
                ..Connection::default()
            };
        }
        let Some(phone) = link.phone.as_mut() else {
            out.send(AppStatus::NoPhone);
            return;
        };
        let was_up = phone.state() >= PhoneState::Ready;
        phone.observe(Some(device.state));
        match device.state {
            DeviceState::Device => {}
            DeviceState::Unauthorized => return out.send(AppStatus::Unauthorized),
            DeviceState::Offline => return out.send(AppStatus::Offline),
            DeviceState::Other => return out.send(AppStatus::NoPhone),
        }
        let now = Instant::now();
        if !was_up {
            link.connected_at = Some(now);
            link.next_check = None;
        }
        if link.next_check.is_none_or(|at| now >= at) {
            match phone.configure(client, journal, journal::unix_now()) {
                Ok(()) => link.next_check = Some(now + RECHECK),
                Err(PhoneError::PortTaken) => {
                    link.next_check = Some(now + RECHECK);
                    return out.send(AppStatus::PhonePortTaken);
                }
                Err(PhoneError::Journal(error)) => {
                    log::warn!("the phone journal could not be written: {error}");
                    link.next_check = Some(now + RECHECK);
                    return out.send(AppStatus::CannotWrite);
                }
                Err(error) => {
                    log::warn!("the phone could not be set up: {error}");
                    // Retry after a pause, not on every tick.
                    link.next_check = Some(now + RECONNECT_GRACE);
                    return;
                }
            }
        }
        self.page(client, link, now, out);
    }

    /// Decides whether to open the page, and what the status line says about it.
    fn page(
        &self,
        client: &mut WireClient,
        link: &mut Connection,
        now: Instant,
        out: &mut Reporter<'_>,
    ) {
        // A poll from a desktop browser (Preview on this PC) counts only after a show that
        // worked: after a failed one, the page that polls is not on the phone.
        let opened_at = worked_show(link.shown_at, link.show_failed);
        if is_polling((self.polls)(), opened_at, now) {
            link.polled = true;
            link.show_failed = false;
            self.details().seen_on_phone = true;
            if !link.show_requested {
                return out.send(AppStatus::Showing);
            }
        }
        let grace_over = link
            .connected_at
            .is_none_or(|at| now.saturating_duration_since(at) >= RECONNECT_GRACE);
        let first_show = link.shown_at.is_none() && !link.polled && grace_over;
        let retry_failed = link.show_failed
            && link
                .shown_at
                .is_none_or(|at| now.saturating_duration_since(at) >= RECHECK);
        if link.show_requested || first_show || retry_failed {
            link.show_requested = false;
            link.shown_at = Some(now);
            let shown = match link.phone.as_mut() {
                Some(phone) => phone.show(client),
                None => Err(PhoneError::NotReady),
            };
            link.show_failed = match shown {
                Ok(()) => false,
                Err(error) => {
                    log::warn!("the dashboard could not be opened on the phone: {error}");
                    true
                }
            };
        }
        if link.show_failed {
            return out.send(AppStatus::PageNotOpened);
        }
        if link.polled {
            return out.send(AppStatus::ConnectedPageClosed);
        }
        let waited = link
            .shown_at
            .is_some_and(|at| now.saturating_duration_since(at) >= SHOW_PATIENCE);
        if waited {
            out.send(AppStatus::PageNotPolling);
        }
    }

    /// The phone in use went away; true when one of its settings (stay awake, the rotation)
    /// still has to be put back.
    fn lost(&self, link: &mut Connection, journal: &Journal) -> bool {
        let serial = link.phone.as_ref().map(|phone| phone.serial().to_string());
        if let Some(phone) = link.phone.as_mut() {
            phone.observe(None);
        }
        link.connected_at = None;
        link.shown_at = None;
        link.polled = false;
        link.show_failed = false;
        {
            let mut details = self.details();
            details.serial = None;
            details.model = None;
            details.candidate = None;
        }
        serial
            .as_deref()
            .and_then(|serial| journal.get(serial))
            .is_some_and(|entry| entry.has_setting_to_restore())
    }

    /// Puts back what the journal says Pulso changed, within [`RESTORE_BUDGET`].
    fn finish(&self, adb_port: u16, journal: &mut Journal, out: &mut Reporter<'_>) {
        if self.settings.keep_phone {
            match journal.clear() {
                Ok(()) => log::info!("quit: the phone is left as it is (keep phone)"),
                Err(error) => log::warn!("quit: the phone journal could not be cleared: {error}"),
            }
        } else if !journal.is_empty() {
            let path = journal.path().to_path_buf();
            let (done, outcome) = mpsc::channel();
            let spawned = thread::Builder::new()
                .name("pulso-restore".to_string())
                .spawn(move || {
                    let mut client = WireClient::with_timeout(adb_port, wire::CLEANUP_TIMEOUT);
                    let mut journal = Journal::load(&path, journal::unix_now());
                    let devices = client.devices().unwrap_or_default();
                    let backend: &mut dyn AdbBackend = &mut client;
                    let _ = done.send(phone::restore_all(backend, &mut journal, &devices));
                });
            if let Err(error) = spawned {
                log::warn!("quit: the restore could not start: {error}");
            }
            match outcome.recv_timeout(RESTORE_BUDGET) {
                Ok(outcomes) => {
                    for (serial, result) in &outcomes {
                        log::info!("quit: restore of {}: {result:?}", tail(serial));
                    }
                    let stuck = outcomes
                        .iter()
                        .any(|(_, result)| *result == RestoreOutcome::StayAwakeStuck);
                    if stuck {
                        out.send(AppStatus::RestoreFailed);
                    }
                    let turned = outcomes
                        .iter()
                        .any(|(_, result)| *result == RestoreOutcome::RotationStuck);
                    if turned {
                        log::warn!(
                            "quit: a phone did not take its rotation back; the journal keeps it"
                        );
                    }
                }
                Err(_) => log::warn!(
                    "quit: the phone restore did not finish in time; the journal keeps it"
                ),
            }
        }
        match self.manager(adb_port).stop_if_ours() {
            Ok(true) => log::info!("quit: Pulso's own adb server was stopped"),
            Ok(false) => {}
            Err(error) => log::warn!("quit: Pulso's adb server could not be stopped: {error}"),
        }
    }

    fn session(&mut self, port: u16, status: &StatusSender, stop: &StopFlag) {
        let mut out = Reporter::new(status);
        let adb_port = server::port_from_env();
        let mut journal = Journal::load(&self.places.journal, journal::unix_now());
        while !stopped(stop) {
            match self.ensure_server(adb_port, &mut out) {
                Ok(()) => {
                    self.details().needs_consent = false;
                    self.drive(port, adb_port, &mut journal, &mut out, stop);
                }
                Err(NotReady::RetryAfter(delay)) => {
                    if let Some(command) = self.wait(delay, stop) {
                        let _ = self.apply(command);
                    }
                }
            }
        }
        self.finish(adb_port, &mut journal, &mut out);
    }
}

/// The version folder `adb` lives in, or the pinned version when it lives elsewhere.
fn version_folder(adb: &Path, pinned: &str) -> String {
    let folder = adb.parent().and_then(Path::file_name);
    let name = folder.map(|name| name.to_string_lossy().into_owned());
    match name {
        Some(name) if pin::parse_version(&name).is_some() => name,
        _ => pinned.to_string(),
    }
}

/// All but the last four characters of a serial hidden, for the log.
pub fn tail(serial: &str) -> String {
    let count = serial.chars().count();
    let shown: String = serial.chars().skip(count.saturating_sub(4)).collect();
    format!("...{shown}")
}

impl PhoneService for AdbPhoneLoop {
    fn run(&mut self, port: u16, status: &StatusSender, stop: &StopFlag) {
        let mut quick = 0;
        while !stopped(stop) {
            let started = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| self.session(port, status, stop)));
            if result.is_ok() {
                return;
            }
            log::error!("the phone loop failed; it restarts");
            quick = match started.elapsed() < Duration::from_secs(60) {
                true => quick + 1,
                false => 1,
            };
            let delay = match quick > QUICK_RESTARTS {
                true => Duration::from_secs(60),
                false => Duration::from_secs(1),
            };
            let _ = self.wait(delay, stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_tails() {
        assert_eq!(tail("a1b2c3d4"), "...c3d4");
        assert_eq!(tail("ab"), "...ab");
        assert_eq!(tail(""), "...");
    }

    #[test]
    fn polling_is_a_recent_android_poll() {
        let now = Instant::now();
        let old = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        let mut polls = PollStats::default();
        assert!(!is_polling(None, None, now));
        assert!(!is_polling(Some(polls), None, now));
        polls.last_android = Some(now);
        assert!(is_polling(Some(polls), None, now));
        polls.last_android = Some(old);
        assert!(!is_polling(Some(polls), None, now));
        // A desktop-site poll counts only right after Pulso opened the page.
        polls.last = Some(now);
        assert!(!is_polling(Some(polls), None, now));
        assert!(is_polling(Some(polls), Some(now), now));
        assert!(!is_polling(Some(polls), Some(old), now));
        // After a failed `am start`, Preview on this PC does not make the phone "showing".
        assert!(!is_polling(Some(polls), worked_show(Some(now), true), now));
        assert!(is_polling(Some(polls), worked_show(Some(now), false), now));
    }

    #[test]
    fn version_folders() {
        let adb = Path::new("tools").join("37.0.3").join("adb");
        assert_eq!(version_folder(&adb, "37.0.3"), "37.0.3");
        let elsewhere = Path::new("sdk").join("platform-tools").join("adb");
        assert_eq!(version_folder(&elsewhere, "37.0.3"), "37.0.3");
    }

    #[test]
    fn port_owner_names() {
        let named = PortOwner::Process {
            pid: 1,
            path: Some(PathBuf::from("studio64.exe")),
        };
        assert_eq!(port_owner_name(&named), Some("studio64.exe".to_string()));
        assert_eq!(port_owner_name(&PortOwner::Unknown), None);
        let nameless = PortOwner::Process { pid: 1, path: None };
        assert_eq!(port_owner_name(&nameless), None);
    }

    #[test]
    fn places_live_in_the_data_folder() {
        let places = Places::in_data_dir(Path::new("data"));
        assert_eq!(places.tools_root, Path::new("data").join("platform-tools"));
        assert!(places.journal.ends_with("phone-journal.json"));
    }
}

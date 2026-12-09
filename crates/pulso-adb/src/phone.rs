//! Per-phone state machine: reverse, stay awake, open page, restore (plan 5.5).
//!
//! `Absent -> Unauthorized | Offline -> Ready -> Configured -> Showing`.
//!
//! Pulso changes exactly three things on a phone, and each change is written to the journal
//! before it is applied:
//!
//! - the reverse rule `tcp:P -> tcp:P`, removed again only if Pulso created it;
//! - `stay_on_while_plugged_in` (USB bit), put back only if the phone still holds the value
//!   Pulso left there; a value the user changed in the meantime is theirs;
//! - a browser tab, which needs no undo.
//!
//! Nothing here sleeps or reads the clock: the caller passes the time and decides when to
//! call, so every path can be tested against a mock adb server.

use std::fmt;

use crate::backend::{AdbBackend, DeviceInfo, DeviceState, ShellOutput};
use crate::browser;
use crate::commands::{self, SvcStayOn};
use crate::error::AdbError;
use crate::journal::{Journal, JournalEntry};

/// Bit of `stay_on_while_plugged_in` that keeps the screen on while charging over USB.
pub const USB_BIT: u8 = 2;

/// How old a journal entry may get before `configure` writes a new date into it. Entries
/// expire 30 days after their date; a phone in regular use must never reach that.
const REFRESH_SECS: u64 = 24 * 60 * 60;

/// Where one phone is on its way to showing the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PhoneState {
    /// Not connected.
    Absent,
    /// Connected, but the phone has not allowed this PC yet.
    Unauthorized,
    /// Connected but not answering.
    Offline,
    /// Ready for commands; nothing applied yet.
    Ready,
    /// The reverse rule exists and stay awake was handled.
    Configured,
    /// `am start` opened the dashboard.
    Showing,
}

/// Why a step of the state machine failed.
#[derive(Debug)]
pub enum PhoneError {
    /// The adb server or the phone did not do what was asked.
    Adb(AdbError),
    /// The journal could not be written, so the change was not applied.
    Journal(std::io::Error),
    /// The phone is not in the state this step needs.
    NotReady,
    /// `tcp:<port>` on the phone is forwarded somewhere else by another tool.
    PortTaken,
    /// `am start` did not open the page.
    PageNotOpened,
}

impl fmt::Display for PhoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adb(error) => write!(f, "{error}"),
            Self::Journal(error) => write!(f, "the phone journal could not be written: {error}"),
            Self::NotReady => write!(f, "the phone is not ready for this step"),
            Self::PortTaken => write!(f, "the port on the phone is used by another tool"),
            Self::PageNotOpened => write!(f, "the page could not be opened on the phone"),
        }
    }
}

impl std::error::Error for PhoneError {}

impl From<AdbError> for PhoneError {
    fn from(error: AdbError) -> Self {
        Self::Adb(error)
    }
}

/// What Pulso should do on a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneOptions {
    /// Port of the dashboard, the same number on the PC and on the phone.
    pub port: u16,
    /// "Keep the phone screen on".
    pub keep_awake: bool,
    /// Browser package from the settings; `None` = automatic.
    pub browser: Option<String>,
}

/// How "keep the phone screen on" ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StayAwake {
    /// The option is off, or the phone was not configured yet.
    NotRequested,
    /// The phone already stays awake on USB; nothing was changed.
    AlreadyOn,
    /// Pulso turned it on.
    Applied,
    /// The setting could not be read or changed; it was left alone.
    Unavailable,
    /// The option is off, but the value Pulso wrote earlier could not be put back yet. It
    /// is tried again every time the phone is configured.
    RestorePending,
}

/// How undoing Pulso's changes on one phone ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The journal has nothing for this phone.
    Nothing,
    /// Everything Pulso changed is undone (or was given up because the user changed it).
    Restored,
    /// The phone could not be reached; the entry stays in the journal for the next time.
    Pending,
    /// The phone refused to take the stay-awake value back; the entry stays in the journal.
    StayAwakeStuck,
}

/// Reads `stay_on_while_plugged_in` from the answer of `settings get`: a value from 0 to 7
/// with exit status 0. Anything else (`null`, an error text, a missing marker) is `None`.
pub fn parse_stay_on(output: &ShellOutput) -> Option<u8> {
    if output.exit_code != Some(0) {
        return None;
    }
    let text = output.stdout.trim();
    if text.len() != 1 {
        return None;
    }
    text.parse::<u8>().ok().filter(|value| *value <= 7)
}

fn read_stay_on(backend: &mut dyn AdbBackend, serial: &str) -> Result<Option<u8>, AdbError> {
    let output = backend.shell(serial, commands::get_stay_on().as_str())?;
    Ok(parse_stay_on(&output))
}

/// Removes the rule `tcp:<port> -> tcp:<port>` if it is still there. A rule that is gone,
/// or that now points somewhere else, is not Pulso's any more and counts as removed.
fn remove_rule(backend: &mut dyn AdbBackend, serial: &str, port: u16) -> Result<(), AdbError> {
    let wanted = format!("tcp:{port}");
    let rules = backend.reverse_list(serial)?;
    let present = rules
        .iter()
        .any(|rule| rule.remote == wanted && rule.local == wanted);
    if !present {
        return Ok(());
    }
    backend.reverse_remove(serial, port)
}

/// Puts the journaled stay-awake value back. `Ok(true)` = nothing left to undo.
fn undo_stay_on(
    backend: &mut dyn AdbBackend,
    serial: &str,
    entry: &JournalEntry,
) -> Result<bool, AdbError> {
    let (Some(original), Some(written)) = (entry.original_stayon, entry.written_stayon) else {
        return Ok(true);
    };
    let Some(current) = read_stay_on(backend, serial)? else {
        log::warn!("restore: stay awake could not be read");
        return Ok(false);
    };
    if current != written {
        log::info!("restore: stay awake was changed on the phone and is left as it is");
        return Ok(true);
    }
    let command = match original {
        0 => commands::svc_stay_on(SvcStayOn::Off),
        1 => commands::svc_stay_on(SvcStayOn::Ac),
        4 => commands::svc_stay_on(SvcStayOn::Wireless),
        other => match commands::put_stay_on(other) {
            Some(command) => command,
            None => return Ok(true),
        },
    };
    backend.shell(serial, command.as_str())?;
    Ok(read_stay_on(backend, serial)? == Some(original))
}

fn restore_parts(
    backend: &mut dyn AdbBackend,
    journal: &mut Journal,
    serial: &str,
    with_reverse: bool,
) -> RestoreOutcome {
    let Some(mut entry) = journal.get(serial).cloned() else {
        return RestoreOutcome::Nothing;
    };
    let mut outcome = RestoreOutcome::Restored;
    if with_reverse && entry.reverse_created {
        match remove_rule(backend, serial, entry.port) {
            Ok(()) => entry.reverse_created = false,
            Err(error) => {
                log::warn!("restore: the reverse rule could not be removed: {error}");
                outcome = RestoreOutcome::Pending;
            }
        }
    }
    if entry.written_stayon.is_some() {
        match undo_stay_on(backend, serial, &entry) {
            Ok(true) => {
                entry.original_stayon = None;
                entry.written_stayon = None;
            }
            Ok(false) => outcome = RestoreOutcome::StayAwakeStuck,
            Err(error) => {
                log::warn!("restore: stay awake could not be put back: {error}");
                outcome = RestoreOutcome::Pending;
            }
        }
    }
    let saved = if entry.is_empty() {
        journal.remove(serial)
    } else {
        journal.set(serial, entry)
    };
    if let Err(error) = saved {
        log::warn!("restore: the phone journal could not be written: {error}");
    }
    outcome
}

/// Undoes what the journal says Pulso changed on the phone `serial`, which must be
/// connected and ready. What cannot be undone now stays in the journal.
pub fn restore_entry(
    backend: &mut dyn AdbBackend,
    journal: &mut Journal,
    serial: &str,
) -> RestoreOutcome {
    restore_parts(backend, journal, serial, true)
}

/// Undoes Pulso's changes on every phone in the journal (Quit, uninstall, upgrade).
/// Phones that are not in `connected` as ready stay pending.
pub fn restore_all(
    backend: &mut dyn AdbBackend,
    journal: &mut Journal,
    connected: &[DeviceInfo],
) -> Vec<(String, RestoreOutcome)> {
    let mut outcomes = Vec::new();
    for serial in journal.serials() {
        let ready = connected
            .iter()
            .any(|d| d.serial == serial && d.state == DeviceState::Device);
        let outcome = if ready {
            restore_entry(backend, journal, &serial)
        } else {
            RestoreOutcome::Pending
        };
        outcomes.push((serial, outcome));
    }
    outcomes
}

/// What a restore of the stay-awake value alone means for "keep the phone screen on" = off.
fn after_undo(outcome: RestoreOutcome) -> StayAwake {
    match outcome {
        RestoreOutcome::Nothing | RestoreOutcome::Restored => StayAwake::NotRequested,
        RestoreOutcome::Pending | RestoreOutcome::StayAwakeStuck => StayAwake::RestorePending,
    }
}

fn verdict(value: u8) -> StayAwake {
    if (value & USB_BIT) != 0 {
        StayAwake::Applied
    } else {
        StayAwake::Unavailable
    }
}

/// One phone Pulso shows the dashboard on.
#[derive(Debug)]
pub struct Phone {
    serial: String,
    options: PhoneOptions,
    state: PhoneState,
    stay_awake: StayAwake,
}

impl Phone {
    /// A phone that has not been seen yet. `None` when the serial fails its grammar or the
    /// port is 0.
    pub fn new(serial: &str, options: PhoneOptions) -> Option<Self> {
        if !commands::is_valid_serial(serial) || options.port == 0 {
            return None;
        }
        Some(Self {
            serial: serial.to_owned(),
            options,
            state: PhoneState::Absent,
            stay_awake: StayAwake::NotRequested,
        })
    }

    /// The serial number.
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// The current state.
    pub fn state(&self) -> PhoneState {
        self.state
    }

    /// How "keep the phone screen on" ended the last time it was applied or undone.
    pub fn stay_awake(&self) -> StayAwake {
        self.stay_awake
    }

    /// Feeds the connection state from the device tracker (`None` = not in the list).
    /// Losing the phone keeps its journal entry: the changes are undone when it is back.
    pub fn observe(&mut self, seen: Option<DeviceState>) {
        let was_up = self.state >= PhoneState::Ready;
        self.state = match seen {
            None | Some(DeviceState::Other) => PhoneState::Absent,
            Some(DeviceState::Unauthorized) => PhoneState::Unauthorized,
            Some(DeviceState::Offline) => PhoneState::Offline,
            Some(DeviceState::Device) if was_up => self.state,
            Some(DeviceState::Device) => PhoneState::Ready,
        };
    }

    fn entry(&self, journal: &Journal, now: u64) -> JournalEntry {
        match journal.get(&self.serial) {
            Some(entry) => entry.clone(),
            None => JournalEntry::new(self.options.port, now),
        }
    }

    fn store(&self, journal: &mut Journal, entry: JournalEntry) -> Result<(), PhoneError> {
        let result = if entry.is_empty() {
            journal.remove(&self.serial)
        } else {
            journal.set(&self.serial, entry)
        };
        result.map_err(PhoneError::Journal)
    }

    /// `Ready -> Configured`: makes sure the reverse rule exists and handles stay awake.
    /// Safe to call again at any time (every device event, every 30 s).
    pub fn configure(
        &mut self,
        backend: &mut dyn AdbBackend,
        journal: &mut Journal,
        now: u64,
    ) -> Result<(), PhoneError> {
        if self.state < PhoneState::Ready {
            return Err(PhoneError::NotReady);
        }
        self.ensure_reverse(backend, journal, now)?;
        self.stay_awake = self.apply_stay_awake(backend, journal, now)?;
        self.refresh(journal, now);
        if self.state == PhoneState::Ready {
            self.state = PhoneState::Configured;
        }
        Ok(())
    }

    /// Gives the entry of a phone in use a new date, at most once a day, so that only the
    /// entry of a phone that stayed away for 30 days expires.
    fn refresh(&self, journal: &mut Journal, now: u64) {
        let Some(entry) = journal.get(&self.serial) else {
            return;
        };
        if entry.is_empty() || now.saturating_sub(entry.applied_at) < REFRESH_SECS {
            return;
        }
        let mut entry = entry.clone();
        entry.applied_at = now;
        if let Err(error) = journal.set(&self.serial, entry) {
            log::warn!("the phone journal could not be given a new date: {error}");
        }
    }

    fn ensure_reverse(
        &self,
        backend: &mut dyn AdbBackend,
        journal: &mut Journal,
        now: u64,
    ) -> Result<(), PhoneError> {
        let port = self.options.port;
        let mut entry = self.entry(journal, now);
        if entry.port != port {
            // The dashboard moved to another port since the journal was written.
            if entry.reverse_created {
                remove_rule(backend, &self.serial, entry.port)?;
            }
            entry.port = port;
            entry.reverse_created = false;
        }
        let wanted = format!("tcp:{port}");
        let rules = backend.reverse_list(&self.serial)?;
        let existing = rules.iter().find(|rule| rule.remote == wanted);
        match existing {
            // Already there: Pulso's only if the journal says Pulso created it.
            Some(rule) if rule.local == wanted => self.store(journal, entry),
            Some(_) => Err(PhoneError::PortTaken),
            None => {
                entry.reverse_created = true;
                entry.applied_at = now;
                self.store(journal, entry.clone())?;
                match backend.reverse_add(&self.serial, port) {
                    Ok(()) => Ok(()),
                    Err(AdbError::Refused(message)) => {
                        // A clear "no": no rule was created, so none is Pulso's to remove.
                        // (After a timeout or a cut connection nobody knows, and the entry
                        // stays as it is.)
                        entry.reverse_created = false;
                        if let Err(error) = self.store(journal, entry) {
                            log::warn!("{error}");
                        }
                        self.why_refused(backend, &wanted, message)
                    }
                    Err(error) => Err(PhoneError::Adb(error)),
                }
            }
        }
    }

    /// The phone refused the rule. Pulso never rebinds a port, so the usual reason is that
    /// another tool took `tcp:<port>` between the look at the list and the request.
    fn why_refused(
        &self,
        backend: &mut dyn AdbBackend,
        wanted: &str,
        message: String,
    ) -> Result<(), PhoneError> {
        let rules = backend.reverse_list(&self.serial)?;
        match rules.iter().find(|rule| rule.remote == wanted) {
            // The same mapping, made by someone else: usable, and not Pulso's.
            Some(rule) if rule.local == wanted => Ok(()),
            Some(_) => Err(PhoneError::PortTaken),
            None => Err(PhoneError::Adb(AdbError::Refused(message))),
        }
    }

    fn apply_stay_awake(
        &self,
        backend: &mut dyn AdbBackend,
        journal: &mut Journal,
        now: u64,
    ) -> Result<StayAwake, PhoneError> {
        if !self.options.keep_awake {
            // A value Pulso wrote in an earlier session and could not put back then (the
            // phone was away) is put back now; the reverse rule stays.
            let entry = journal.get(&self.serial);
            if entry.is_none_or(|entry| entry.written_stayon.is_none()) {
                return Ok(StayAwake::NotRequested);
            }
            let outcome = restore_parts(backend, journal, &self.serial, false);
            return Ok(after_undo(outcome));
        }
        let serial = self.serial.clone();
        let Some(current) = read_stay_on(backend, &serial)? else {
            log::warn!("stay awake: the setting could not be read and is left alone");
            return Ok(StayAwake::Unavailable);
        };
        let mut entry = self.entry(journal, now);
        if let Some(written) = entry.written_stayon {
            if written == current {
                // Applied earlier: the journaled original is kept, not read again.
                return Ok(verdict(current));
            }
            // The user changed it while Pulso was away: it is theirs now.
            entry.original_stayon = None;
            entry.written_stayon = None;
        }
        if (current & USB_BIT) != 0 {
            self.store(journal, entry)?;
            return Ok(StayAwake::AlreadyOn);
        }

        let target = current | USB_BIT;
        entry.original_stayon = Some(current);
        entry.written_stayon = Some(target);
        entry.applied_at = now;
        self.store(journal, entry.clone())?;

        let mut found = None;
        if current != 0 {
            // AC or wireless is already on: add the USB bit and keep the others.
            if let Some(command) = commands::put_stay_on(target) {
                backend.shell(&serial, command.as_str())?;
            }
            found = read_stay_on(backend, &serial)?;
        }
        if found != Some(target) {
            // From 0, or `settings put` was refused (MIUI): the form proven on real phones.
            backend.shell(&serial, commands::svc_stay_on(SvcStayOn::Usb).as_str())?;
            found = read_stay_on(backend, &serial)?;
        }
        match found {
            Some(value) if value == current => {
                // Nothing changed, so there is nothing to undo.
                entry.original_stayon = None;
                entry.written_stayon = None;
                self.store(journal, entry)?;
                Ok(StayAwake::Unavailable)
            }
            Some(value) => {
                entry.written_stayon = Some(value);
                self.store(journal, entry)?;
                Ok(verdict(value))
            }
            // It cannot be read back: the journal keeps what was asked for.
            None => Ok(StayAwake::Unavailable),
        }
    }

    /// `Configured -> Showing`: wakes the screen and opens the dashboard in a browser.
    /// Safe to call again (reconnect, every 30 s, "Show on phone").
    pub fn show(&mut self, backend: &mut dyn AdbBackend) -> Result<(), PhoneError> {
        if self.state < PhoneState::Configured {
            return Err(PhoneError::NotReady);
        }
        let serial = self.serial.clone();
        // Waking the screen is best effort: MIUI may refuse `input`.
        let _ = backend.shell(&serial, commands::wake_up().as_str());
        let listing = backend.shell(&serial, commands::list_enabled_packages().as_str())?;
        let enabled = match listing.exit_code {
            Some(0) => Some(browser::parse_enabled_packages(&listing.stdout)),
            _ => None,
        };
        let package = browser::resolve(self.options.browser.as_deref(), enabled.as_deref());
        let command = commands::open_page(self.options.port, package.as_deref());
        let command = command.ok_or(PhoneError::PageNotOpened)?;
        let output = backend.shell(&serial, command.as_str())?;
        if !browser::open_succeeded(&output) {
            self.state = PhoneState::Configured;
            return Err(PhoneError::PageNotOpened);
        }
        self.state = PhoneState::Showing;
        Ok(())
    }

    /// Turns "keep the phone screen on" on or off while the phone is in use. Turning it
    /// off puts the journaled value back; the reverse rule stays. While the phone is not
    /// configured nothing is sent: the next `configure` applies the new choice, including
    /// the undo of a value left on the phone earlier.
    pub fn set_keep_awake(
        &mut self,
        on: bool,
        backend: &mut dyn AdbBackend,
        journal: &mut Journal,
        now: u64,
    ) -> Result<RestoreOutcome, PhoneError> {
        self.options.keep_awake = on;
        if self.state < PhoneState::Configured {
            return Ok(RestoreOutcome::Nothing);
        }
        if on {
            self.stay_awake = self.apply_stay_awake(backend, journal, now)?;
            return Ok(RestoreOutcome::Nothing);
        }
        let outcome = restore_parts(backend, journal, &self.serial, false);
        self.stay_awake = after_undo(outcome);
        Ok(outcome)
    }

    /// Undoes everything Pulso changed on this phone (target switch, Quit).
    pub fn restore(
        &mut self,
        backend: &mut dyn AdbBackend,
        journal: &mut Journal,
    ) -> RestoreOutcome {
        let outcome = restore_entry(backend, journal, &self.serial);
        if self.state >= PhoneState::Configured {
            self.state = PhoneState::Ready;
        }
        self.stay_awake = StayAwake::NotRequested;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(stdout: &str, exit_code: Option<i32>) -> ShellOutput {
        ShellOutput {
            stdout: stdout.to_owned(),
            exit_code,
        }
    }

    fn options() -> PhoneOptions {
        PhoneOptions {
            port: 8080,
            keep_awake: true,
            browser: None,
        }
    }

    #[test]
    fn stay_on_values() {
        assert_eq!(parse_stay_on(&output("0\n", Some(0))), Some(0));
        assert_eq!(parse_stay_on(&output("7\r\n", Some(0))), Some(7));
        assert_eq!(parse_stay_on(&output("2", Some(0))), Some(2));
        assert_eq!(parse_stay_on(&output("8\n", Some(0))), None);
        assert_eq!(parse_stay_on(&output("null\n", Some(0))), None);
        assert_eq!(parse_stay_on(&output("", Some(0))), None);
        assert_eq!(parse_stay_on(&output("-1\n", Some(0))), None);
        assert_eq!(parse_stay_on(&output("+2\n", Some(0))), None);
        assert_eq!(parse_stay_on(&output("2\n", Some(1))), None);
        assert_eq!(parse_stay_on(&output("2\n", None)), None);
    }

    #[test]
    fn invalid_phones_are_not_created() {
        assert!(Phone::new("a1b2c3d4", options()).is_some());
        assert!(Phone::new("bad serial", options()).is_none());
        let mut no_port = options();
        no_port.port = 0;
        assert!(Phone::new("a1b2c3d4", no_port).is_none());
    }

    #[test]
    fn observed_states() {
        let mut phone = Phone::new("a1b2c3d4", options()).expect("valid");
        assert_eq!(phone.state(), PhoneState::Absent);
        phone.observe(Some(DeviceState::Unauthorized));
        assert_eq!(phone.state(), PhoneState::Unauthorized);
        phone.observe(Some(DeviceState::Offline));
        assert_eq!(phone.state(), PhoneState::Offline);
        phone.observe(Some(DeviceState::Device));
        assert_eq!(phone.state(), PhoneState::Ready);

        // A repeated "device" event does not throw away progress.
        phone.state = PhoneState::Showing;
        phone.observe(Some(DeviceState::Device));
        assert_eq!(phone.state(), PhoneState::Showing);

        phone.observe(Some(DeviceState::Other));
        assert_eq!(phone.state(), PhoneState::Absent);
        phone.state = PhoneState::Configured;
        phone.observe(None);
        assert_eq!(phone.state(), PhoneState::Absent);
    }

    #[test]
    fn undo_outcomes_for_the_switched_off_option() {
        let done = StayAwake::NotRequested;
        assert_eq!(after_undo(RestoreOutcome::Nothing), done);
        assert_eq!(after_undo(RestoreOutcome::Restored), done);
        let waiting = StayAwake::RestorePending;
        assert_eq!(after_undo(RestoreOutcome::Pending), waiting);
        assert_eq!(after_undo(RestoreOutcome::StayAwakeStuck), waiting);
    }

    #[test]
    fn the_states_are_ordered() {
        assert!(PhoneState::Absent < PhoneState::Unauthorized);
        assert!(PhoneState::Offline < PhoneState::Ready);
        assert!(PhoneState::Ready < PhoneState::Configured);
        assert!(PhoneState::Configured < PhoneState::Showing);
    }
}

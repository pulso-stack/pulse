//! `AppStatus`: what Pulso is doing, as states (plan section 4.5). The words shown to the
//! user live in `pulso-app/src/status.rs`; this enum carries no user-facing text.

use std::sync::mpsc;

/// One state of the application, reported by the workers and shown by the tray and window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AppStatus {
    /// Workers are starting.
    Starting,
    /// The Android tools are being downloaded; `percent` is 0..=100.
    ToolsDownloading {
        /// Download progress.
        percent: u8,
    },
    /// The download failed (no internet, connection cut).
    ToolsDownloadFailed,
    /// The downloaded file did not match the pinned hash or size.
    ToolsMismatch,
    /// The pinned file no longer exists at Google.
    ToolsGone,
    /// Files could not be written on this PC.
    CannotWrite,
    /// The Android tools were removed or blocked after being installed.
    ToolsRemoved,
    /// An existing adb could not be verified and is not used.
    ToolsUnverified,
    /// No phone is connected.
    NoPhone,
    /// The phone has not allowed this PC yet.
    Unauthorized,
    /// The phone is connected but not answering.
    Offline,
    /// Another adb server is in the way; `owner` is its image name when known.
    AdbServerConflict {
        /// Image name of the process that owns the adb port.
        owner: Option<String>,
    },
    /// More than one phone is connected and none is chosen.
    ChoosePhone,
    /// The chosen phone is absent; `candidate` is the single other phone, if exactly one.
    ChosenPhoneAbsent {
        /// Model of the one other eligible phone.
        candidate: Option<String>,
    },
    /// The dashboard could not be opened on the phone.
    PageNotOpened,
    /// The phone is connected but the page is not polling.
    PageNotPolling,
    /// The port on the phone is owned by another tool.
    PhonePortTaken,
    /// Every candidate port on the PC is taken.
    PcPortsTaken,
    /// A v0 (PowerShell/Perl) Pulso is running.
    OldPulsoRunning,
    /// The phone was unplugged before its settings were restored.
    UnpluggedBeforeRestore,
    /// Stay-awake could not be restored on the phone.
    RestoreFailed,
    /// The collector cannot read this PC's activity.
    CollectorFailing,
    /// The phone is connected and the page is polling.
    Showing,
    /// The phone is connected and the page is closed.
    ConnectedPageClosed,
    /// The dashboard is served on this PC only (no adb, or the user skipped the phone).
    PcOnly,
}

/// Sending half of the status bus.
pub type StatusSender = mpsc::Sender<AppStatus>;

/// Receiving half of the status bus (the status bridge in `pulso-app`).
pub type StatusReceiver = mpsc::Receiver<AppStatus>;

/// Creates the status bus.
pub fn status_channel() -> (StatusSender, StatusReceiver) {
    mpsc::channel()
}

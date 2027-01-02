//! Every user-facing string of the app (plan 4): one sentence, one action, no codes, English.
//!
//! `AppStatus` (pulso-core) carries no text; this module turns it into the status line of
//! the window, the tray tooltip, the buttons of the state and the setup checklist. The labels
//! of the window itself are in [`TEXTS`], which the window reads once (`get_texts`) and writes
//! with `textContent`. Nothing user-visible is written anywhere else, so pt-BR can be added
//! later by translating this file.

use serde::Serialize;

use pulso_core::status::AppStatus;

use crate::commands::ActionId;

/// After this long in "no phone" the help panel opens; after this long in "unauthorized"
/// the longer hint is shown (plan 4.3, 4.5).
pub const ESCALATE_AFTER_SECS: u64 = 20;

/// Longest tray tooltip Windows shows (plan 4.4).
#[cfg(test)]
const MAX_TOOLTIP: usize = 63;

/// Colour of the dot beside the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Dot {
    /// Everything works.
    Ok,
    /// Waiting for the user or for something to finish.
    Waiting,
    /// Something needs the user.
    Attention,
}

/// The state shown by the window and the tray: a core state, or one only the app knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// A state reported by the workers.
    Core(AppStatus),
    /// No Android tools exist yet and the user has not accepted Google's terms.
    NeedsConsent,
}

/// Values that fill the placeholders of a message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    /// Seconds since the state began.
    pub age_secs: u64,
    /// The dashboard port, when the server runs.
    pub port: Option<u16>,
}

/// A button offered by a state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Button {
    /// Wire name of the action (`commands::ACTIONS`).
    pub action: &'static str,
    /// Value sent with the action (a serial for "Use this phone").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Button text.
    pub label: String,
}

/// A state in words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Described {
    /// Stable key of the state (self-tests and screenshots use it).
    pub key: &'static str,
    /// The status line.
    pub text: String,
    /// The tray tooltip.
    pub tray: &'static str,
    /// Colour of the dot.
    pub dot: Dot,
    /// Buttons of this state.
    pub buttons: Vec<Button>,
}

// Tray tooltips (plan 4.4).
const TRAY_STARTING: &str = "Pulso: starting";
const TRAY_PLUG_IN: &str = "Pulso: plug in your phone";
const TRAY_ALLOW: &str = "Pulso: allow this PC on your phone";
const TRAY_SHOWING: &str = "Pulso: showing on your phone";
const TRAY_PAGE_CLOSED: &str = "Pulso: phone connected, page closed";
const TRAY_ATTENTION: &str = "Pulso: needs attention";
const TRAY_PC_ONLY: &str = "Pulso: running on this PC only";

/// Every tooltip, for the length test.
#[cfg(test)]
const TOOLTIPS: [&str; 7] = [
    TRAY_STARTING,
    TRAY_PLUG_IN,
    TRAY_ALLOW,
    TRAY_SHOWING,
    TRAY_PAGE_CLOSED,
    TRAY_ATTENTION,
    TRAY_PC_ONLY,
];

/// Tooltip while Pulso puts the phone back and quits.
pub const TRAY_QUITTING: &str = "Pulso: quitting";

/// Tray menu labels (plan 4.4).
pub const MENU_OPEN: &str = "Open Pulso";
/// Tray menu: open the dashboard on the phone.
pub const MENU_SHOW_ON_PHONE: &str = "Show on phone";
/// Tray menu: open the dashboard in the PC's browser.
pub const MENU_PREVIEW: &str = "Preview on this PC";
/// Tray menu: start at sign-in.
pub const MENU_AUTOSTART: &str = "Start when I sign in";
/// Tray menu: quit.
pub const MENU_QUIT: &str = "Quit Pulso";

/// Native message when the window cannot be shown because WebView2 is missing (Windows).
pub const NO_WEBVIEW: &str = "Pulso needs a Windows component (WebView2) to show its window. The tray icon still works. Open Microsoft's download page?";
/// Native message after a crash, when the phone settings could not be put back.
pub const CRASHED: &str = "Pulso had a problem and closed. Your phone's screen setting will be put back the next time Pulso starts.";
/// Title of the folder picker of "Use Android tools from a folder...".
pub const PICK_FOLDER_TITLE: &str = "Choose the folder with the Android tools (adb)";
/// Title of the window. It ends with the version, so the user can read it at any time.
pub const WINDOW_TITLE: &str = concat!("Pulso ", env!("CARGO_PKG_VERSION"));
/// Button that picks one of the phones offered by the state.
pub const USE_THIS_PHONE: &str = "Use this phone";
/// Title of native message boxes.
pub const MESSAGE_TITLE: &str = "Pulso";

fn button(action: ActionId, label: &'static str) -> Button {
    Button {
        action: action.as_str(),
        value: None,
        label: label.to_string(),
    }
}

const TRY_AGAIN: &str = "Try again";

fn described(
    key: &'static str,
    text: impl Into<String>,
    tray: &'static str,
    dot: Dot,
    buttons: Vec<Button>,
) -> Described {
    Described {
        key,
        text: text.into(),
        tray,
        dot,
        buttons,
    }
}

/// Image name shown for the program in the way, or "another program".
fn owner_name(owner: Option<&str>) -> String {
    match owner {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "another program".to_string(),
    }
}

/// Puts a state into words.
pub fn describe(shown: &Shown, context: &Context) -> Described {
    let status = match shown {
        Shown::NeedsConsent => {
            return described(
                "needs_consent",
                "Pulso needs Google's Android connection tools (8 MB) to talk to your phone. By pressing Get started you accept the Android SDK terms.",
                TRAY_ATTENTION,
                Dot::Attention,
                vec![
                    button(ActionId::AcceptTerms, "Get started"),
                    button(ActionId::ViewTerms, "View terms"),
                    button(
                        ActionId::UseToolsFolder,
                        "Use Android tools from a folder...",
                    ),
                ],
            );
        }
        Shown::Core(status) => status,
    };
    let late = context.age_secs >= ESCALATE_AFTER_SECS;
    let port = context.port.map_or_else(
        || "the port shown in Advanced".to_string(),
        |p| p.to_string(),
    );
    match status {
        AppStatus::Starting => described(
            "starting",
            "Starting...",
            TRAY_STARTING,
            Dot::Waiting,
            vec![],
        ),
        AppStatus::ToolsDownloading { percent } => described(
            "tools_downloading",
            format!("Downloading the Android connection tools ({percent}%)..."),
            TRAY_STARTING,
            Dot::Waiting,
            vec![],
        ),
        AppStatus::ToolsDownloadFailed => described(
            "tools_download_failed",
            "Could not download the Android tools. Check your internet connection.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![
                button(ActionId::TryAgain, TRY_AGAIN),
                button(
                    ActionId::UseToolsFolder,
                    "Use Android tools from a folder...",
                ),
            ],
        ),
        AppStatus::ToolsMismatch => described(
            "tools_mismatch",
            "The downloaded file was not what Pulso expected, so nothing was installed.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![
                button(ActionId::TryAgain, TRY_AGAIN),
                button(ActionId::OpenLogFolder, "Open log folder"),
            ],
        ),
        AppStatus::ToolsGone => described(
            "tools_gone",
            "Google no longer offers this version of the Android tools. Install a newer Pulso.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::OpenDownloadPage, "Open download page")],
        ),
        AppStatus::CannotWrite => described(
            "cannot_write",
            "Pulso could not save files on this PC (disk full?).",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::TryAgain, TRY_AGAIN)],
        ),
        AppStatus::ToolsRemoved => described(
            "tools_removed",
            "The Android tools were removed from this PC. Download them again?",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::DownloadTools, "Download")],
        ),
        AppStatus::ToolsUnverified => described(
            "tools_unverified",
            "The Android tools on this PC could not be verified, so Pulso will not use them.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::DownloadTools, "Download a fresh copy")],
        ),
        AppStatus::NoPhone => described(
            "no_phone",
            "Plug your phone into this PC with a USB cable.",
            TRAY_PLUG_IN,
            Dot::Waiting,
            vec![],
        ),
        AppStatus::Unauthorized if late => described(
            "unauthorized",
            "No question on the phone? Unplug and plug the cable again. Still nothing: Developer options > Revoke USB debugging authorisations, then plug in again.",
            TRAY_ALLOW,
            Dot::Attention,
            vec![],
        ),
        AppStatus::Unauthorized => described(
            "unauthorized",
            "Unlock your phone and tap Allow.",
            TRAY_ALLOW,
            Dot::Waiting,
            vec![],
        ),
        AppStatus::Offline => described(
            "offline",
            "Your phone is connected but not answering. Unplug the cable and plug it in again.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![],
        ),
        AppStatus::AdbServerConflict { owner } => described(
            "adb_server_conflict",
            format!(
                "Another phone program on this PC ({}) is in the way. Close it and press Try again.",
                owner_name(owner.as_deref())
            ),
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::TryAgain, TRY_AGAIN)],
        ),
        AppStatus::ChoosePhone => described(
            "choose_phone",
            "Two phones are connected. Which one should show the dashboard?",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![],
        ),
        AppStatus::ChosenPhoneAbsent {
            candidate: Some(model),
        } => described(
            "chosen_phone_absent",
            format!("Your usual phone is not connected. Use {model} instead?"),
            TRAY_ATTENTION,
            Dot::Attention,
            vec![],
        ),
        AppStatus::ChosenPhoneAbsent { candidate: None } => described(
            "chosen_phone_absent",
            "The phone you chose is not connected. Plug it in or choose Automatic.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::UseAutomaticPhone, "Choose Automatic")],
        ),
        AppStatus::PageNotOpened => described(
            "page_not_opened",
            format!(
                "Pulso could not open the dashboard on your phone. Open a browser on the phone and go to localhost:{port}, or enable Chrome."
            ),
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::ShowOnPhone, "Show on phone")],
        ),
        AppStatus::PageNotPolling => described(
            "page_not_polling",
            "Unlock your phone and finish the browser's welcome screen if it shows one. If the dashboard is not on screen, press Show on phone.",
            TRAY_PAGE_CLOSED,
            Dot::Waiting,
            vec![button(ActionId::ShowOnPhone, "Show on phone")],
        ),
        AppStatus::PhonePortTaken => described(
            "phone_port_taken",
            "Another tool is already using this connection to the phone. Pulso left it alone.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::UseAnotherPort, "Use another port")],
        ),
        AppStatus::PcPortsTaken => described(
            "pc_ports_taken",
            "Another program is using the connection Pulso needs. Restart the PC or see Help.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::OpenHelp, "Help")],
        ),
        AppStatus::OldPulsoRunning => described(
            "old_pulso_running",
            "An older Pulso is running. Quit it from its icon next to the clock, then press Try again.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::TryAgain, TRY_AGAIN)],
        ),
        AppStatus::UnpluggedBeforeRestore => described(
            "unplugged_before_restore",
            "The phone was unplugged. Pulso will put its screen setting back the next time you plug it in.",
            TRAY_PLUG_IN,
            Dot::Waiting,
            vec![],
        ),
        AppStatus::RestoreFailed => described(
            "restore_failed",
            "Pulso could not turn off 'Stay awake' on the phone. You can turn it off in Developer options.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![],
        ),
        AppStatus::CollectorFailing => described(
            "collector_failing",
            "Pulso cannot read this PC's activity right now.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::CopyReport, "Copy report for support")],
        ),
        AppStatus::Showing => described(
            "showing",
            "The dashboard is showing on your phone.",
            TRAY_SHOWING,
            Dot::Ok,
            vec![],
        ),
        AppStatus::ConnectedPageClosed => described(
            "connected_page_closed",
            "Your phone is connected, but the dashboard is not open on it.",
            TRAY_PAGE_CLOSED,
            Dot::Waiting,
            vec![button(ActionId::ShowOnPhone, "Show on phone")],
        ),
        AppStatus::PcOnly => described(
            "pc_only",
            "Pulso is running on this PC only. Press Preview on this PC to see the dashboard.",
            TRAY_PC_ONLY,
            Dot::Ok,
            vec![button(ActionId::PreviewOnPc, "Preview on this PC")],
        ),
        // AppStatus is non-exhaustive: a state added later is at least visible.
        _ => described(
            "unknown",
            "Pulso needs attention. Open Help for the support report.",
            TRAY_ATTENTION,
            Dot::Attention,
            vec![button(ActionId::CopyReport, "Copy report for support")],
        ),
    }
}

/// State of one row of the setup checklist (plan 4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RowState {
    /// Not reached yet.
    Waiting,
    /// In progress.
    Working,
    /// Done.
    Done,
    /// Needs the user.
    Attention,
}

/// One row of the setup checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// Stable id: `tools`, `cable`, `allow`, `page`.
    pub id: &'static str,
    /// Row text.
    pub text: &'static str,
    /// Row state.
    pub state: RowState,
    /// Extra line under the row, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<&'static str>,
}

fn row(id: &'static str, text: &'static str, state: RowState) -> Row {
    Row {
        id,
        text,
        state,
        detail: None,
    }
}

/// How far along the phone is, for the checklist: 0 = nothing, 1 = tools ready, 2 = phone
/// plugged in, 3 = phone allowed this PC, 4 = dashboard on the phone.
fn progress(status: &AppStatus) -> u8 {
    match status {
        AppStatus::Showing => 4,
        AppStatus::ConnectedPageClosed
        | AppStatus::PageNotOpened
        | AppStatus::PageNotPolling
        | AppStatus::PhonePortTaken
        | AppStatus::RestoreFailed => 3,
        AppStatus::Unauthorized | AppStatus::Offline | AppStatus::ChoosePhone => 2,
        AppStatus::NoPhone
        | AppStatus::ChosenPhoneAbsent { .. }
        | AppStatus::UnpluggedBeforeRestore
        | AppStatus::OldPulsoRunning
        | AppStatus::CollectorFailing => 1,
        _ => 0,
    }
}

/// The four rows of the setup checklist for a state.
pub fn checklist(shown: &Shown, context: &Context) -> [Row; 4] {
    let mut tools = row("tools", "Connection tools ready", RowState::Waiting);
    let mut cable = row(
        "cable",
        "Plug your phone into this PC with a USB cable.",
        RowState::Waiting,
    );
    let mut allow = row("allow", "Allow this PC on your phone", RowState::Waiting);
    let mut page = row("page", "Dashboard on your phone", RowState::Waiting);
    let status = match shown {
        Shown::NeedsConsent => {
            tools.state = RowState::Attention;
            return [tools, cable, allow, page];
        }
        Shown::Core(status) => status,
    };
    let reached = progress(status);
    let done = |step: u8| match reached >= step {
        true => RowState::Done,
        false => RowState::Waiting,
    };
    tools.state = done(1);
    cable.state = done(2);
    allow.state = done(3);
    page.state = done(4);
    match status {
        AppStatus::ToolsDownloading { .. } => tools.state = RowState::Working,
        AppStatus::ToolsDownloadFailed
        | AppStatus::ToolsMismatch
        | AppStatus::ToolsGone
        | AppStatus::CannotWrite
        | AppStatus::ToolsRemoved
        | AppStatus::ToolsUnverified
        | AppStatus::AdbServerConflict { .. } => tools.state = RowState::Attention,
        AppStatus::NoPhone if context.age_secs >= ESCALATE_AFTER_SECS => {
            cable.state = RowState::Attention;
        }
        AppStatus::ChosenPhoneAbsent { .. } => cable.state = RowState::Attention,
        AppStatus::Unauthorized => {
            allow.state = RowState::Attention;
            allow.detail =
                Some("Unlock the phone and tap Allow. Tick 'Always allow from this computer'.");
        }
        AppStatus::Offline | AppStatus::ChoosePhone => allow.state = RowState::Attention,
        AppStatus::PageNotOpened | AppStatus::PageNotPolling | AppStatus::PhonePortTaken => {
            page.state = RowState::Attention;
        }
        AppStatus::ConnectedPageClosed => page.state = RowState::Working,
        AppStatus::Showing => page.detail = Some("Tap the phone screen once for full screen."),
        _ => {}
    }
    [tools, cable, allow, page]
}

/// Whether the "My phone does not show up" panel is open by itself (plan 4.3).
pub fn help_panel_open(shown: &Shown, context: &Context) -> bool {
    let waiting = matches!(shown, Shown::Core(AppStatus::NoPhone));
    waiting && context.age_secs >= ESCALATE_AFTER_SECS
}

/// The labels of the window, by key (`data-text` attributes in `ui/index.html`).
pub const TEXTS: &[(&str, &str)] = &[
    ("title", "Pulso"),
    ("footer.preview", "Preview on this PC"),
    ("footer.advanced", "Advanced"),
    ("footer.help", "Help"),
    ("footer.quit", "Quit Pulso"),
    ("setup.heading", "Set up your phone"),
    ("setup.skip", "Skip, use on this PC only"),
    (
        "setup.note",
        "Pulso keeps the phone screen on while the cable is plugged in and opens one browser tab. It puts the screen setting back when you quit.",
    ),
    ("help.panel.title", "My phone does not show up"),
    (
        "help.panel.1",
        "Try another cable or USB port. Some cables only charge.",
    ),
    (
        "help.panel.2",
        "On the phone: Settings > About phone > tap \"Build number\" 7 times (Xiaomi: \"MIUI version\").",
    ),
    (
        "help.panel.3",
        "Settings > System > Developer options (Xiaomi: Additional settings > Developer options) > turn on \"USB debugging\".",
    ),
    (
        "help.panel.4",
        "Unplug and plug the cable again, then tap Allow on the phone.",
    ),
    (
        "help.panel.5",
        "If the phone asks what USB is for, choose \"File transfer\". Let Windows Update finish installing the phone's driver, then plug in again.",
    ),
    ("status.show", "Show on phone"),
    ("status.autostart", "Start Pulso when I sign in"),
    (
        "status.keepAwake",
        "Keep the phone screen on while plugged in",
    ),
    ("status.keepLandscape", "Keep the phone in landscape"),
    ("advanced.phone", "Phone to use"),
    ("advanced.automatic", "Automatic"),
    ("advanced.browser", "Browser on the phone"),
    ("advanced.port", "Port"),
    (
        "advanced.keepPhone",
        "Leave the phone as it is when Pulso quits",
    ),
    ("advanced.lookAgain", "Look for tools again"),
    ("advanced.useFolder", "Use Android tools from a folder..."),
    ("advanced.removeTools", "Remove the Android tools"),
    ("advanced.anotherPort", "Use another port"),
    ("help.copyReport", "Copy report for support"),
    (
        "help.reportNote",
        "The report hides this PC's name, your user name and most of the phone's serial number.",
    ),
    (
        "help.copied",
        "The report was copied. Paste it into your message.",
    ),
    ("help.copyFailed", "Select the text below and copy it."),
    ("help.openLogs", "Open log folder"),
    ("help.version", "Version"),
    ("help.licence", "Licence: MIT"),
    ("help.signing", "Code signing policy"),
    ("help.page", "Help page"),
    ("help.uninstall", "Uninstall Pulso"),
    ("help.terms", "Android SDK terms"),
    ("themes.title", "Themes"),
    (
        "themes.about",
        "Choose a look for this window and the dashboard. Changes are saved automatically.",
    ),
    ("themes.classic", "Classic"),
    ("themes.aurora", "Aurora"),
    ("themes.orbita", "Órbita"),
    ("themes.serra", "Serra"),
    ("themes.terminal", "Terminal"),
    ("themes.blocos", "Blocos"),
    ("themes.blueprint", "Blueprint"),
    ("themes.transit", "Swiss Transit"),
    ("themes.hifi", "Hi-Fi"),
    ("themes.riso", "Riso"),
    ("cards.title", "Dashboard cards"),
    (
        "cards.about",
        "Choose what the dashboard shows. While a card is off, Pulso does not send its numbers to the page (with the clock off: not the computer name). The AI agents card appears only while something under AI coding tools is turned on and has something to show. Top processes shows the names of the programs that use the most CPU and memory; it is off until you turn it on, and while it is off Pulso does not look at them.",
    ),
    (
        "cards.order.about",
        "To change the order, hold a card and drag it up or down. With the keyboard, go to the handle on the right and press the up or down arrow. With the phone on its side, the clock and the AI agents card are Tall (at the left or right edge, whichever is nearer in the list) or Wide (across the screen, in their place).",
    ),
    ("cards.side", "Direction of the phone"),
    ("cards.side.landscape", "On its side"),
    ("cards.side.portrait", "Upright"),
    ("cards.boxes.automatic", "Automatic layout"),
    (
        "cards.boxes.about",
        "Drag a card to move it, and its borders or corners to change its size. The others make room. Esc cancels, and Alt turns the snapping off.",
    ),
    (
        "cards.boxes.list",
        "The cards are where you put them. The list turns them on and off; Automatic layout brings its order back.",
    ),
    (
        "cards.box.keys",
        "The arrow keys move it, Shift and the arrow keys change its size.",
    ),
    ("cards.order.reset", "Original order"),
    ("cards.shape.clock", "Clock with the phone on its side"),
    ("cards.shape.ai", "AI agents with the phone on its side"),
    ("cards.shape.tall", "Tall"),
    ("cards.shape.wide", "Wide"),
    ("cards.move", "Move"),
    ("cards.clock", "Clock and PC name"),
    ("cards.ai", "AI agents"),
    ("cards.cpu", "CPU"),
    ("cards.ram", "Memory"),
    ("cards.gpu", "GPU"),
    ("cards.net", "Network"),
    ("cards.processes", "Top processes"),
    ("cards.disks", "Disks"),
    ("cards.weather", "Weather"),
    ("cards.weather.off", "Weather (choose the city below)"),
    ("weather.title", "Weather"),
    (
        "weather.about",
        "Shows the weather of a city with the clock, over a photo of the sky. For a card of its own, turn on Weather in Dashboard cards. It is off at first, because it uses the internet: while it is on, this PC asks Open-Meteo for the weather of the city every 30 minutes, and once for each search. Open-Meteo sees the city and the internet address of this PC, and deletes its logs after 90 days. Your own location is not used, and the phone asks nothing.",
    ),
    ("weather.on", "Show the weather"),
    ("weather.photo", "Photo of the sky behind the clock"),
    ("weather.off", "Off"),
    ("weather.city", "City"),
    ("weather.search", "Search"),
    ("weather.searching", "Searching..."),
    ("weather.pick", "Choose the city:"),
    (
        "weather.none",
        "No city has this name. Try it without the state or the country.",
    ),
    (
        "weather.failed",
        "The search did not work. Check the internet connection and try again.",
    ),
    (
        "weather.failing",
        "Open-Meteo does not answer. Pulso tries again by itself.",
    ),
    ("weather.noCity", "Search for a city to see its weather."),
    ("weather.chosen", "City:"),
    ("weather.side", "In a wide clock"),
    ("weather.side.date", "Beside the date"),
    ("weather.side.right", "On the right"),
    ("weather.by", "Weather data by"),
    ("weather.site", "Open-Meteo.com"),
    ("ai.title", "AI coding tools"),
    (
        "ai.waiting.label",
        "Show on the phone when Claude Code is waiting for you",
    ),
    (
        "ai.waiting.about",
        "Pulso adds hooks to .claude/settings.json in each location shown above. It keeps the session state and when it began on this computer. To tell a question from a finished task, it checks the last paragraph of Claude's answer. Pulso saves nothing from your conversations. Turn off removes only Pulso's entries.",
    ),
    (
        "ai.usage.label",
        "Show Claude Code's usage limits (5 hours and week)",
    ),
    (
        "ai.usage.about",
        "Pulso updates the status line in .claude/settings.json in each location shown above. Claude Code sends limits only in a terminal. Pulso keeps only the percentages, reset times and model name. If you have a status line, it still runs with the same input. Turn off restores it.",
    ),
    (
        "ai.codex.label",
        "Show Codex's usage limits (5 hours and week)",
    ),
    (
        "ai.codex.about",
        "Codex CLI writes its limits into its own session logs on this PC (.codex in your user folder). Turning this on lets Pulso read the end of the newest logs every 15 seconds; it keeps only the percentages and the reset times. Nothing is read for this while it is off.",
    ),
    ("ai.codex.turnOn", "Turn on"),
    (
        "ai.codexSessions.label",
        "Show on the phone when Codex is working, done or waiting for you",
    ),
    (
        "ai.codexSessions.about",
        "Codex notes in its own session logs on this PC when a task starts and ends. Turning this on lets Pulso follow the newest logs; it keeps only the state, when it began and a short part of the session id. To tell a question from a finished task it looks at whether the last paragraph of Codex's last answer asks a question. Codex does not note that it waits for a permission. Nothing is written to Codex's files, and nothing is read for this while it is off.",
    ),
    (
        "ai.kiro.label",
        "Show Kiro CLI and IDE sessions and credits",
    ),
    (
        "ai.kiro.about",
        if cfg!(windows) {
            "Pulso reads recent Kiro CLI v3 and IDE 1.x session logs on this PC and in running WSL distributions. The phone shows a short ID, activity, time and credits from the latest reported turn. Pulso saves no chat text and leaves Kiro's files unchanged."
        } else {
            "Pulso reads recent Kiro CLI v3 and IDE 1.x session logs on this Mac. The phone shows a short ID, activity, time and credits from the latest reported turn. Pulso saves no chat text and leaves Kiro's files unchanged."
        },
    ),
    ("ai.on", "On."),
    ("ai.off", "Off."),
    (
        "ai.outdated",
        "Pulso's entries in Claude Code's settings come from an older version of Pulso, start another copy of it, or are missing in one of the places where Claude Code is. Update them to keep this working.",
    ),
    ("ai.update", "Update"),
    (
        "ai.leftover",
        "Off, but Pulso's entries are still in Claude Code's settings. Remove them, or turn this on again.",
    ),
    ("ai.remove", "Remove entries"),
    (
        "ai.notFound",
        if cfg!(windows) {
            "Claude Code was not found on this PC or in a running WSL distribution."
        } else {
            "Claude Code was not found on this Mac."
        },
    ),
    ("ai.places", "Claude Code found in:"),
    ("ai.turnOn", "Allow and turn on"),
    ("ai.turnOff", "Turn off"),
    (
        "close.hint.windows",
        "Pulso is still running. Find it next to the clock (click the ^ arrow if you do not see it).",
    ),
    (
        "close.hint.macos",
        "Pulso is still running. Find it in the menu bar at the top of the screen.",
    ),
    ("close.ok", "OK"),
    ("value.automatic", "Automatic"),
    ("value.unknown", "Not known yet"),
    ("value.none", "None"),
];

/// Looks up a window label.
#[cfg(test)]
fn text(key: &str) -> Option<&'static str> {
    TEXTS
        .iter()
        .find(|(known, _)| *known == key)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(status: AppStatus) -> Shown {
        Shown::Core(status)
    }

    fn every_state() -> Vec<Shown> {
        let mut states = vec![
            Shown::NeedsConsent,
            core(AppStatus::Starting),
            core(AppStatus::ToolsDownloading { percent: 42 }),
            core(AppStatus::ToolsDownloadFailed),
            core(AppStatus::ToolsMismatch),
            core(AppStatus::ToolsGone),
            core(AppStatus::CannotWrite),
            core(AppStatus::ToolsRemoved),
            core(AppStatus::ToolsUnverified),
            core(AppStatus::NoPhone),
            core(AppStatus::Unauthorized),
            core(AppStatus::Offline),
            core(AppStatus::AdbServerConflict { owner: None }),
            core(AppStatus::ChoosePhone),
            core(AppStatus::ChosenPhoneAbsent { candidate: None }),
            core(AppStatus::PageNotOpened),
            core(AppStatus::PageNotPolling),
            core(AppStatus::PhonePortTaken),
            core(AppStatus::PcPortsTaken),
            core(AppStatus::OldPulsoRunning),
            core(AppStatus::UnpluggedBeforeRestore),
            core(AppStatus::RestoreFailed),
            core(AppStatus::CollectorFailing),
            core(AppStatus::Showing),
            core(AppStatus::ConnectedPageClosed),
            core(AppStatus::PcOnly),
        ];
        let owner = Some("studio64.exe".to_string());
        states.push(core(AppStatus::AdbServerConflict { owner }));
        let candidate = Some("Pixel 7".to_string());
        states.push(core(AppStatus::ChosenPhoneAbsent { candidate }));
        states
    }

    #[test]
    fn every_state_has_words_and_no_unknown_key() {
        let context = Context::default();
        for shown in every_state() {
            let words = describe(&shown, &context);
            assert_ne!(words.key, "unknown", "{shown:?}");
            assert!(!words.text.is_empty());
            assert!(
                !words.text.contains('{'),
                "unfilled placeholder in {}",
                words.text
            );
            assert!(TOOLTIPS.contains(&words.tray));
            for button in &words.buttons {
                assert!(ActionId::from_name(button.action).is_some());
            }
        }
    }

    #[test]
    fn tooltips_fit_the_tray() {
        for tooltip in TOOLTIPS.iter().chain([&TRAY_QUITTING]) {
            assert!(tooltip.len() <= MAX_TOOLTIP, "{tooltip}");
        }
    }

    #[test]
    fn placeholders_are_filled() {
        let context = Context {
            age_secs: 0,
            port: Some(8081),
        };
        let page = describe(&core(AppStatus::PageNotOpened), &context);
        assert!(page.text.contains("localhost:8081"));
        let conflict = AppStatus::AdbServerConflict {
            owner: Some("studio64.exe".to_string()),
        };
        let words = describe(&core(conflict), &context);
        assert!(words.text.contains("(studio64.exe)"));
        let nameless = describe(
            &core(AppStatus::AdbServerConflict { owner: None }),
            &context,
        );
        assert!(nameless.text.contains("(another program)"));
    }

    #[test]
    fn unauthorized_escalates_after_20_seconds() {
        let early = describe(&core(AppStatus::Unauthorized), &Context::default());
        let context = Context {
            age_secs: ESCALATE_AFTER_SECS,
            port: None,
        };
        let late = describe(&core(AppStatus::Unauthorized), &context);
        assert_eq!(early.text, "Unlock your phone and tap Allow.");
        assert!(late.text.starts_with("No question on the phone?"));
        assert!(!help_panel_open(
            &core(AppStatus::NoPhone),
            &Context::default()
        ));
        assert!(help_panel_open(&core(AppStatus::NoPhone), &context));
    }

    #[test]
    fn checklist_follows_the_phone() {
        let context = Context::default();
        let states = |shown: Shown| checklist(&shown, &context).map(|row| row.state);
        use RowState::{Attention, Done, Waiting, Working};
        assert_eq!(states(core(AppStatus::Starting)), [Waiting; 4]);
        assert_eq!(
            states(core(AppStatus::ToolsDownloading { percent: 3 })),
            [Working, Waiting, Waiting, Waiting]
        );
        assert_eq!(
            states(Shown::NeedsConsent),
            [Attention, Waiting, Waiting, Waiting]
        );
        assert_eq!(
            states(core(AppStatus::NoPhone)),
            [Done, Waiting, Waiting, Waiting]
        );
        assert_eq!(
            states(core(AppStatus::Unauthorized)),
            [Done, Done, Attention, Waiting]
        );
        assert_eq!(
            states(core(AppStatus::PageNotPolling)),
            [Done, Done, Done, Attention]
        );
        assert_eq!(states(core(AppStatus::Showing)), [Done; 4]);
        let ids = checklist(&core(AppStatus::Showing), &context).map(|row| row.id);
        assert_eq!(ids, ["tools", "cable", "allow", "page"]);
    }

    #[test]
    fn text_keys_are_unique() {
        for (index, (key, value)) in TEXTS.iter().enumerate() {
            assert!(!value.is_empty());
            assert!(
                TEXTS[index + 1..].iter().all(|(other, _)| other != key),
                "{key}"
            );
            assert_eq!(text(key), Some(*value));
        }
        assert_eq!(text("missing"), None);
    }

    #[test]
    fn every_ui_text_key_exists() {
        let html = include_str!("../ui/index.html");
        let mut rest = html;
        let mut found = 0;
        while let Some(start) = rest.find("data-text=\"") {
            rest = &rest[start + "data-text=\"".len()..];
            let end = rest.find('"').expect("closing quote");
            let key = &rest[..end];
            assert!(
                text(key).is_some(),
                "ui/index.html uses an unknown text key {key}"
            );
            found += 1;
        }
        assert!(found > 20);
    }

    #[test]
    fn window_labels_are_not_repeated() {
        // Advanced and Help are panels of their own: the footer must not repeat them.
        let html = include_str!("../ui/index.html");
        for key in [
            "footer.advanced",
            "footer.help",
            "footer.preview",
            "footer.quit",
        ] {
            let attribute = format!("data-text=\"{key}\"");
            assert_eq!(html.matches(attribute.as_str()).count(), 1, "{key}");
        }
        assert!(!html.contains("data-toggle"));
        // A fixed view button is hidden while the state offers the same action.
        let script = include_str!("../ui/app.js");
        assert!(script.contains("var focused = hideRepeatedButtons(buttons);"));
        assert!(script.contains(".footer button[data-action]"));
    }
}

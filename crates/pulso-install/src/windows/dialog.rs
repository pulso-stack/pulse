//! Native dialogs of the installer and uninstaller (they work without WebView2).
//!
//! `TaskDialogIndirect` (checkbox, "View terms" link, buttons named after their action) when
//! comctl32 version 6 is available, which the application manifest written by `tauri-build`
//! provides; otherwise the same question as a `MessageBoxW`. The function is looked up at
//! run time (see `ffi.rs` for why it is not imported). Every text a user sees during install
//! and uninstall lives in this file.

use std::ffi::c_void;
use std::sync::OnceLock;

use super::ffi::{self, TaskDialogButton, TaskDialogConfig, TaskDialogIndirectFn, wide};
use crate::trace;

/// The Android SDK terms the adb download is subject to (plan 2, "adb consent").
pub const TERMS_URL: &str = "https://developer.android.com/studio/terms";

const TITLE: &str = "Pulso";
const FIRST_BUTTON: i32 = 100;
const SECOND_BUTTON: i32 = 101;

/// Answer to the install question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallChoice {
    /// Install; `autostart` is the "Start Pulso when I sign in" checkbox.
    Install { autostart: bool },
    /// Cancel or the dialog was closed.
    Cancel,
}

/// One question.
struct Spec<'a> {
    instruction: &'a str,
    /// May contain `<a href="...">` links (task dialog only).
    content: &'a str,
    /// The same text without markup, for the message-box fallback.
    plain: &'a str,
    first: &'a str,
    /// A second named button; `None` gives a standard Cancel button.
    second: Option<&'a str>,
    checkbox: Option<&'a str>,
    /// Initial state of the checkbox (also the answer of the message-box fallback, which has
    /// no checkbox).
    checked: bool,
    warning: bool,
}

/// What the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    First {
        checked: bool,
    },
    /// The second named button.
    Second,
    /// Cancel, or the dialog was closed (X, Esc, Alt+F4).
    Other,
}

/// Answer to "Your phone's screen setting was not put back yet."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneRestoreChoice {
    /// Start Pulso so it finds the phone, then ask again.
    TryAgain,
    /// Uninstall without putting the phone back.
    ContinueAnyway,
    /// The dialog was closed: stop the uninstall (nothing was removed yet).
    Cancel,
}

fn task_dialog_fn() -> Option<TaskDialogIndirectFn> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    let address = *FOUND.get_or_init(|| {
        let name = wide("comctl32.dll");
        // SAFETY: `name` is NUL-terminated; the module handle is only used for
        // GetProcAddress with a NUL-terminated ASCII name. A module loaded here stays loaded
        // for the life of the process, so the address stays valid.
        unsafe {
            let mut module = ffi::GetModuleHandleW(name.as_ptr());
            if module.is_null() {
                module = ffi::LoadLibraryExW(
                    name.as_ptr(),
                    std::ptr::null_mut(),
                    ffi::LOAD_LIBRARY_SEARCH_SYSTEM32,
                );
            }
            if module.is_null() {
                return None;
            }
            let address = ffi::GetProcAddress(module, c"TaskDialogIndirect".as_ptr().cast());
            (!address.is_null()).then_some(address as usize)
        }
    });
    // SAFETY: the address is the export `TaskDialogIndirect` of comctl32, whose C signature
    // is the one `TaskDialogIndirectFn` declares.
    address.map(|address| unsafe {
        std::mem::transmute::<*const c_void, TaskDialogIndirectFn>(address as *const c_void)
    })
}

fn open_terms() {
    let operation = wide("open");
    let file = wide(TERMS_URL);
    // SAFETY: NUL-terminated buffers that outlive the call; the URL is a constant.
    let result = unsafe {
        ffi::ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            ffi::SW_SHOWNORMAL,
        )
    };
    if result <= 32 {
        log::warn!("the terms page could not be opened (ShellExecuteW {result})");
    }
}

/// Task dialog callback: only the terms link is ever opened.
extern "system" fn on_notify(
    _hwnd: *mut c_void,
    notification: u32,
    _wparam: usize,
    lparam: isize,
    _data: isize,
) -> i32 {
    if notification != ffi::TDN_HYPERLINK_CLICKED || lparam == 0 {
        return 0;
    }
    let pointer = lparam as *const u16;
    let mut href = Vec::new();
    // SAFETY: for TDN_HYPERLINK_CLICKED, `lparam` is the NUL-terminated href of the clicked
    // link, owned by the dialog for the duration of the callback; at most 512 units are read
    // and reading stops at the terminator.
    unsafe {
        for index in 0..512 {
            let unit = *pointer.add(index);
            if unit == 0 {
                break;
            }
            href.push(unit);
        }
    }
    if String::from_utf16_lossy(&href) == TERMS_URL {
        open_terms();
    }
    0
}

fn show_task_dialog(function: TaskDialogIndirectFn, spec: &Spec<'_>) -> Option<Answer> {
    let title = wide(TITLE);
    let instruction = wide(spec.instruction);
    let content = wide(spec.content);
    let first = wide(spec.first);
    let second = spec.second.map(wide);
    let checkbox = spec.checkbox.map(wide);
    let mut buttons = vec![TaskDialogButton {
        id: FIRST_BUTTON,
        text: first.as_ptr(),
    }];
    if let Some(second) = &second {
        buttons.push(TaskDialogButton {
            id: SECOND_BUTTON,
            text: second.as_ptr(),
        });
    }
    let mut flags = ffi::TDF_ENABLE_HYPERLINKS | ffi::TDF_ALLOW_DIALOG_CANCELLATION;
    if checkbox.is_some() && spec.checked {
        flags |= ffi::TDF_VERIFICATION_FLAG_CHECKED;
    }
    let common = if second.is_some() {
        0
    } else {
        ffi::TDCBF_CANCEL_BUTTON
    };
    let icon = match spec.warning {
        true => ffi::TD_WARNING_ICON,
        false => ffi::TD_INFORMATION_ICON,
    };
    let config = TaskDialogConfig {
        size: u32::try_from(std::mem::size_of::<TaskDialogConfig>()).ok()?,
        parent: std::ptr::null_mut(),
        instance: std::ptr::null_mut(),
        flags,
        common_buttons: common,
        window_title: title.as_ptr(),
        main_icon: icon as *const u16,
        main_instruction: instruction.as_ptr(),
        content: content.as_ptr(),
        button_count: u32::try_from(buttons.len()).ok()?,
        buttons: buttons.as_ptr(),
        default_button: FIRST_BUTTON,
        radio_count: 0,
        radios: std::ptr::null(),
        default_radio: 0,
        verification_text: checkbox
            .as_ref()
            .map_or(std::ptr::null(), |text| text.as_ptr()),
        expanded_information: std::ptr::null(),
        expanded_control_text: std::ptr::null(),
        collapsed_control_text: std::ptr::null(),
        footer_icon: std::ptr::null(),
        footer: std::ptr::null(),
        callback: Some(on_notify as ffi::TaskDialogCallback),
        callback_data: 0,
        width: 0,
    };
    let mut pressed = 0i32;
    let mut checked = 0i32;
    // SAFETY: `config` and every buffer it points to (title, texts, buttons) live until the
    // call returns; the out pointers are valid i32s; the radio-button out pointer is null,
    // which the API allows.
    let result = unsafe { function(&config, &mut pressed, std::ptr::null_mut(), &mut checked) };
    if result < 0 {
        log::warn!("the task dialog failed (HRESULT {result:#x}); using a message box");
        return None;
    }
    Some(match pressed {
        FIRST_BUTTON => Answer::First {
            checked: checked != 0,
        },
        SECOND_BUTTON if second.is_some() => Answer::Second,
        _ => Answer::Other,
    })
}

fn message_box(text: &str, kind: u32) -> i32 {
    let text = wide(text);
    let title = wide(TITLE);
    // SAFETY: both buffers are NUL-terminated UTF-16 and outlive the call.
    unsafe {
        ffi::MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            kind | ffi::MB_SETFOREGROUND,
        )
    }
}

fn ask(spec: &Spec<'_>) -> Answer {
    if let Some(function) = task_dialog_fn() {
        trace::line("dialog: task dialog");
        if let Some(answer) = show_task_dialog(function, spec) {
            return answer;
        }
    }
    trace::line("dialog: message box");
    let icon = match spec.warning {
        true => ffi::MB_ICONWARNING,
        false => ffi::MB_ICONINFORMATION,
    };
    // Closing the box answers IDCANCEL, which is never one of the named choices.
    let (text, kind, yes) = match spec.second {
        None => (
            format!("{}\n\n{}", spec.instruction, spec.plain),
            ffi::MB_OKCANCEL,
            ffi::IDOK,
        ),
        Some(second) => (
            format!(
                "{}\n\n{}\n\nYes = {}, No = {}, Cancel = stop here",
                spec.instruction, spec.plain, spec.first, second
            ),
            ffi::MB_YESNOCANCEL,
            ffi::IDYES,
        ),
    };
    match message_box(&text, kind | icon) {
        answer if answer == yes => Answer::First {
            checked: spec.checkbox.is_some() && spec.checked,
        },
        ffi::IDNO if spec.second.is_some() => Answer::Second,
        _ => Answer::Other,
    }
}

/// The one install dialog (plan 4.1). `upgrade` when another build is installed;
/// `autostart` is the initial state of the "Start Pulso when I sign in" checkbox (an update
/// shows the current choice).
pub fn install_prompt(upgrade: bool, autostart: bool) -> InstallChoice {
    let instruction = match upgrade {
        true => "Update Pulso on this PC?",
        false => "Install Pulso on this PC?",
    };
    let content = format!(
        "Pulso shows this PC's activity on an Android phone connected by USB. If needed, it \
         downloads Google's Android connection tools (8 MB). By installing you accept the \
         Android SDK terms. <a href=\"{TERMS_URL}\">View terms</a>\n\n\
         Pulso adds a Start Menu shortcut and a start-with-Windows entry (you can turn this \
         off), and keeps your phone screen on while it is plugged in: the phone's Stay awake \
         setting is changed while connected and put back when Pulso stops."
    );
    let plain = format!(
        "Pulso shows this PC's activity on an Android phone connected by USB. If needed, it \
         downloads Google's Android connection tools (8 MB). By installing you accept the \
         Android SDK terms: {TERMS_URL}\n\n\
         Pulso adds a Start Menu shortcut and starts with Windows (you can turn this off in \
         its window), and keeps your phone screen on while it is plugged in: the phone's Stay \
         awake setting is changed while connected and put back when Pulso stops."
    );
    let spec = Spec {
        instruction,
        content: &content,
        plain: &plain,
        first: "Install",
        second: None,
        checkbox: Some("Start Pulso when I sign in"),
        checked: autostart,
        warning: false,
    };
    match ask(&spec) {
        Answer::First { checked } => InstallChoice::Install { autostart: checked },
        Answer::Second | Answer::Other => InstallChoice::Cancel,
    }
}

/// v0 is running (plan section 7): true for Try again, false for Cancel.
pub fn older_pulso_running() -> bool {
    let text = "Quit it from its icon next to the clock, then press Try again.";
    let spec = Spec {
        instruction: "An older Pulso is running.",
        content: text,
        plain: text,
        first: "Try again",
        second: None,
        checkbox: None,
        checked: false,
        warning: true,
    };
    matches!(ask(&spec), Answer::First { .. })
}

/// Confirms the uninstall (plan 4.7).
pub fn confirm_uninstall() -> bool {
    let text = "This removes the app, the Android tools Pulso downloaded, its settings and logs, \
                the Start Menu shortcut and the start-with-Windows entry. Pulso is closed \
                first and puts your phone's settings back.";
    let spec = Spec {
        instruction: "Remove Pulso from this PC?",
        content: text,
        plain: text,
        first: "Remove",
        second: None,
        checkbox: None,
        checked: false,
        warning: false,
    };
    matches!(ask(&spec), Answer::First { .. })
}

/// A phone setting is still to be put back (plan 4.7). Closing the dialog cancels the
/// uninstall instead of continuing it.
pub fn pending_phone_restore() -> PhoneRestoreChoice {
    let text = "Plug in your phone so Pulso can put its screen setting back, or turn off Stay \
                awake in Developer options yourself. If you used \"Keep the phone in \
                landscape\", also turn auto-rotate back on yourself.";
    let spec = Spec {
        instruction: "Your phone's screen setting was not put back yet.",
        content: text,
        plain: text,
        first: "Try again",
        second: Some("Continue anyway"),
        checkbox: None,
        checked: false,
        warning: true,
    };
    match ask(&spec) {
        Answer::First { .. } => PhoneRestoreChoice::TryAgain,
        Answer::Second => PhoneRestoreChoice::ContinueAnyway,
        Answer::Other => PhoneRestoreChoice::Cancel,
    }
}

/// A plain information message.
pub fn info(text: &str) {
    message_box(text, ffi::MB_OK | ffi::MB_ICONINFORMATION);
}

/// A plain error message.
pub fn error(text: &str) {
    message_box(text, ffi::MB_OK | ffi::MB_ICONERROR);
}

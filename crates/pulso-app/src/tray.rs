//! The tray icon (plan 4.4): tooltip = the state in a few words; menu = status line
//! (disabled), Open Pulso, Show on phone, Preview on this PC, Start when I sign in, Quit Pulso.
//!
//! Windows: left click or double click opens the window, right click shows the menu.
//! macOS: a template image in the menu bar; a click shows the menu.

use std::sync::Arc;

use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::actions;
use crate::app::AppCore;
use crate::lifecycle;
use crate::opener::{self, Target};
use crate::phone_loop::PhoneCommand;
use crate::status::{self, Context};
use crate::window;

/// Id of the one tray icon.
const TRAY_ID: &str = "main";

const ID_STATUS: &str = "status";
const ID_OPEN: &str = "open";
const ID_SHOW: &str = "show-on-phone";
const ID_PREVIEW: &str = "preview";
const ID_AUTOSTART: &str = "autostart";
const ID_QUIT: &str = "quit";

/// The menu items whose text or check mark changes.
#[derive(Clone)]
pub struct TrayHandles {
    status: MenuItem<Wry>,
    autostart: CheckMenuItem<Wry>,
}

fn core_of(app: &AppHandle) -> Arc<AppCore> {
    app.state::<Arc<AppCore>>().inner().clone()
}

/// Creates the tray icon and its menu.
pub fn build(app: &tauri::App) -> tauri::Result<()> {
    let core = core_of(app.handle());
    let autostart_on = actions::autostart_enabled(&core.config());
    let first = status::describe(
        &status::Shown::Core(pulso_core::AppStatus::Starting),
        &Context::default(),
    );

    let status_item = MenuItem::with_id(app, ID_STATUS, first.tray, false, None::<&str>)?;
    let open = MenuItem::with_id(app, ID_OPEN, status::MENU_OPEN, true, None::<&str>)?;
    let show = MenuItem::with_id(app, ID_SHOW, status::MENU_SHOW_ON_PHONE, true, None::<&str>)?;
    let preview = MenuItem::with_id(app, ID_PREVIEW, status::MENU_PREVIEW, true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        ID_AUTOSTART,
        status::MENU_AUTOSTART,
        true,
        autostart_on,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, ID_QUIT, status::MENU_QUIT, true, None::<&str>)?;
    let line_1 = PredefinedMenuItem::separator(app)?;
    let line_2 = PredefinedMenuItem::separator(app)?;
    let line_3 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &line_1,
            &open,
            &show,
            &preview,
            &line_2,
            &autostart,
            &line_3,
            &quit,
        ],
    )?;

    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(first.tray)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(on_tray_icon_event);
    #[cfg(windows)]
    let builder = builder
        .icon(tauri::include_image!("../../assets/brand/png/tray-16.png"))
        .show_menu_on_left_click(false);
    #[cfg(target_os = "macos")]
    let builder = builder
        .icon_templated(tauri::include_image!(
            "../../assets/brand/png/tray-template-mac@2x.png"
        ))
        .show_menu_on_left_click(true);
    builder.build(app)?;

    if let Ok(mut handles) = core.tray.lock() {
        *handles = Some(TrayHandles {
            status: status_item,
            autostart,
        });
    }
    Ok(())
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let core = core_of(app);
    match event.id().as_ref() {
        ID_OPEN => window::show(app),
        ID_SHOW => {
            if !core.phone(PhoneCommand::Show) {
                log::info!("tray: no phone loop is running");
            }
        }
        ID_PREVIEW => match core.port() {
            Some(port) => opener::open(Target::Preview(port)),
            None => log::warn!("tray: the server is not running"),
        },
        ID_AUTOSTART => {
            let on = !actions::autostart_enabled(&core.config());
            actions::set_autostart(&core, on);
            refresh(app);
        }
        ID_QUIT => lifecycle::quit(app),
        _ => {}
    }
}

#[cfg(windows)]
fn on_tray_icon_event(tray: &TrayIcon, event: TrayIconEvent) {
    use tauri::tray::{MouseButton, MouseButtonState};
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    }
    | TrayIconEvent::DoubleClick {
        button: MouseButton::Left,
        ..
    } = event
    {
        window::show(tray.app_handle());
    }
}

#[cfg(target_os = "macos")]
fn on_tray_icon_event(_tray: &TrayIcon, _event: TrayIconEvent) {
    // The menu opens on click; "Open Pulso" shows the window.
}

/// Brings the tooltip, the status line and the check mark up to date.
pub fn refresh(app: &AppHandle) {
    let core = core_of(app);
    let (shown, age) = core.shown();
    let context = Context {
        age_secs: age.as_secs(),
        port: core.port(),
    };
    let words = status::describe(&shown, &context);
    let tooltip = match core.is_quitting() {
        true => status::TRAY_QUITTING,
        false => words.tray,
    };
    let autostart_on = actions::autostart_enabled(&core.config());
    let handles = core.tray.lock().ok().and_then(|handles| handles.clone());
    let handle = app.clone();
    let queued = app.run_on_main_thread(move || {
        if let Some(tray) = handle.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(tooltip));
        }
        if let Some(handles) = handles {
            let _ = handles.status.set_text(tooltip);
            let _ = handles.autostart.set_checked(autostart_on);
        }
    });
    if let Err(error) = queued {
        log::warn!("tray: could not be updated: {error}");
    }
}

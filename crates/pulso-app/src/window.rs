//! The one window (plan 4.3): created lazily, destroyed (not hidden) when it closes, so an
//! idle Pulso has no webview process. A second launch shows it. Navigation is locked to the
//! bundled `ui/` assets and new windows are refused (plan 3.6 item 10).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::app::AppCore;
use crate::commands::MAIN_WINDOW;
use crate::native;
use crate::opener::{self, Target};
use crate::status;

/// Size of the window when it is shown for the first time (plan 4.3: about 420 x 580).
const SIZE: (f64, f64) = (420.0, 580.0);
/// The user can make it larger, to arrange the cards with more room, but not smaller than this.
const MIN_SIZE: (f64, f64) = (380.0, 420.0);

/// Arguments for the WebView2 browser process (Windows; ignored elsewhere). Setting them
/// replaces wry's defaults, so the first switch repeats them (no mini menu, no PDF menu, no
/// SmartScreen: the window loads only bundled pages). The rest stop the runtime's own
/// background traffic to Microsoft (component updates, domain reliability reports, pings),
/// which a network measurement on a clean PC showed (issue #8). Every webview of the app must
/// use the same string: WebView2 refuses a second environment with other arguments on the
/// same data folder.
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --disable-background-networking --disable-component-update --disable-domain-reliability \
     --no-pings";

/// Serialises window creation: two quick launches must not build two windows.
static WINDOW_LOCK: Mutex<()> = Mutex::new(());

/// True for the origin `custom-protocol` builds serve `ui/` from on this OS:
/// `http(s)://tauri.localhost` on Windows, `tauri://localhost` elsewhere (macOS). Only the
/// origin of this OS is accepted: on macOS `http://tauri.localhost` is an ordinary network
/// URL (loopback port 80), and on Windows `tauri://` is not the bundled scheme.
#[cfg(windows)]
pub fn is_bundled_origin(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str() == Some("tauri.localhost")
}

/// See the Windows variant.
#[cfg(not(windows))]
pub fn is_bundled_origin(url: &tauri::Url) -> bool {
    url.scheme() == "tauri" && url.host_str() == Some("localhost")
}

/// Shows the window, creating it when needed, on a worker thread: building a webview from
/// an event handler on the main thread can deadlock on Windows (wry issue 583).
pub fn show(app: &AppHandle) {
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("pulso-window".to_string())
        .spawn(move || {
            if let Err(error) = show_now(&app) {
                log::error!("the window could not be shown: {error}");
            }
        });
    if let Err(error) = spawned {
        log::error!("the window thread could not start: {error}");
    }
}

/// Shows the window, creating it when needed. Must not run on the main thread.
pub fn show_now(app: &AppHandle) -> Result<(), String> {
    let _guard = WINDOW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        log::info!("lifecycle: window shown");
        return Ok(());
    }
    log::info!("lifecycle: creating the window");
    #[cfg(feature = "ci-hooks")]
    ci_hold_event_loop(app);
    let (width, height) = first_size(app.state::<Arc<AppCore>>().config().window_size);
    let built = WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title(status::WINDOW_TITLE)
        .inner_size(width, height)
        .min_inner_size(MIN_SIZE.0, MIN_SIZE.1)
        .resizable(true)
        .center()
        .devtools(false)
        .additional_browser_args(BROWSER_ARGS)
        .on_navigation(|url| {
            let allowed = is_bundled_origin(url);
            if !allowed {
                log::warn!("window: navigation away from the bundled page was blocked");
            }
            allowed
        })
        .on_new_window(|_url, _features| {
            log::warn!("window: a new window was refused");
            NewWindowResponse::Deny
        })
        .build();
    match built {
        Ok(window) => {
            watch_close(app, &window);
            let _ = window.set_focus();
            log::info!("lifecycle: window created");
            Ok(())
        }
        Err(error) => {
            if tauri::webview_version().is_err() {
                log::error!("window: the WebView2 runtime is missing");
                if native::ask(status::NO_WEBVIEW) {
                    opener::open(Target::WebViewDownload);
                }
            }
            Err(error.to_string())
        }
    }
}

/// `ci-hooks` builds only: `PULSO_CI_HOLD_WINDOW_MS` keeps the event loop busy that long
/// before the window is built, as a slow WebView2 start does (install test "quit while the
/// window is being created").
#[cfg(feature = "ci-hooks")]
fn ci_hold_event_loop(app: &AppHandle) {
    let held = std::env::var("PULSO_CI_HOLD_WINDOW_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok());
    if let Some(millis) = held {
        log::info!("ci-hooks: the event loop is held for {millis} ms");
        let _ = app.run_on_main_thread(move || thread::sleep(Duration::from_millis(millis)));
    }
}

/// The size the window had when it was closed, or the usual one. A size no screen has is not used.
fn first_size(kept: Option<[u16; 2]>) -> (f64, f64) {
    let Some([width, height]) = kept.map(|size| size.map(f64::from)) else {
        return SIZE;
    };
    let usable = (MIN_SIZE.0..=8000.0).contains(&width) && (MIN_SIZE.1..=8000.0).contains(&height);
    if usable { (width, height) } else { SIZE }
}

/// Remembers the size of the window, unless it is maximized or still the usual one.
fn keep_size(core: &AppCore, window: &WebviewWindow) {
    let another = window.is_maximized().unwrap_or(true) || window.is_minimized().unwrap_or(true);
    if another || core.selftest.is_some() {
        return;
    }
    let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) else {
        return;
    };
    let size = size.to_logical::<u16>(scale);
    let kept = Some([size.width, size.height]);
    let now = first_size(core.config().window_size);
    if first_size(kept) != now {
        core.update_config(|config| config.window_size = kept);
    }
}

/// The first close shows the "still running" hint inside the window instead of closing it.
fn watch_close(app: &AppHandle, window: &WebviewWindow) {
    let core: Arc<AppCore> = app.state::<Arc<AppCore>>().inner().clone();
    let closing = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            keep_size(&core, &closing);
            // The hint is already on screen: a second X counts as its OK and closes.
            if core.close_hint.load(Ordering::SeqCst) {
                core.close_hint_done();
                return;
            }
            if !core.close_hint_seen() && !core.is_quitting() {
                api.prevent_close();
                core.close_hint.store(true, Ordering::SeqCst);
                log::info!("lifecycle: close hint shown");
            }
        }
        // However the window went away, the next one starts without the hint.
        WindowEvent::Destroyed => core.close_hint.store(false, Ordering::SeqCst),
        _ => {}
    });
}

/// Destroys the window (after the hint's OK). Runs a moment later on a worker thread, so the
/// command that asked for it can still answer.
pub fn close(app: &AppHandle) {
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("pulso-window-close".to_string())
        .spawn(move || {
            thread::sleep(Duration::from_millis(50));
            if let Some(window) = app.get_webview_window(MAIN_WINDOW)
                && let Err(error) = window.destroy()
            {
                log::warn!("the window could not be closed: {error}");
            }
        });
    if let Err(error) = spawned {
        log::warn!("the window could not be closed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_opens_with_the_size_it_was_closed_with() {
        assert_eq!(first_size(None), SIZE);
        assert_eq!(first_size(Some([900, 700])), (900.0, 700.0));
        for odd in [[0, 0], [379, 700], [900, 419], [8001, 700], [900, u16::MAX]] {
            assert_eq!(first_size(Some(odd)), SIZE, "{odd:?}");
        }
    }

    #[test]
    fn browser_args_keep_wry_defaults_and_stop_background_traffic() {
        let args: Vec<&str> = BROWSER_ARGS.split_whitespace().collect();
        // wry's own default, which an explicit argument string replaces.
        assert!(
            args.contains(&"--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"),
            "{args:?}"
        );
        for switch in [
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-domain-reliability",
            "--no-pings",
        ] {
            assert!(args.contains(&switch), "{switch} missing from {args:?}");
        }
        // One --disable-features only: a second one would override the first.
        let features = args
            .iter()
            .filter(|arg| arg.starts_with("--disable-features="))
            .count();
        assert_eq!(features, 1, "{args:?}");
    }

    #[test]
    fn bundled_origins() {
        #[cfg(windows)]
        let (bundled, other_os) = (
            [
                "http://tauri.localhost/index.html",
                "https://tauri.localhost/index.html",
            ],
            "tauri://localhost/index.html",
        );
        #[cfg(not(windows))]
        let (bundled, other_os) = (
            ["tauri://localhost/index.html", "tauri://localhost/"],
            "http://tauri.localhost/index.html",
        );
        for url in bundled {
            assert!(is_bundled_origin(&url.parse().expect("url")), "{url}");
        }
        let foreign = [
            other_os,
            "http://localhost:8080/",
            "https://tauri.localhost.example.com/",
            "tauri://evil/",
            "file:///C:/Windows/",
        ];
        for url in foreign {
            assert!(!is_bundled_origin(&url.parse().expect("url")), "{url}");
        }
    }
}

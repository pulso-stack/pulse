//! Opens a web page or a folder with the OS (plan 2, "Small OS services"): `ShellExecuteW`
//! on Windows, `/usr/bin/open` on macOS. Only the fixed targets of [`Target`] exist: the
//! dashboard on this PC, a folder of Pulso's, and six fixed web pages.

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;

/// The Android SDK terms the adb download is subject to.
const ANDROID_TERMS: &str = "https://developer.android.com/studio/terms";

/// Pulso's code signing policy.
const SIGNING_POLICY: &str = "https://github.com/pulso-stack/pulse/blob/main/CODE_SIGNING.md";

/// Pulso's help page.
const HELP: &str = "https://github.com/pulso-stack/pulse#readme";

/// Where a newer Pulso is downloaded.
const RELEASES: &str = "https://github.com/pulso-stack/pulse/releases/latest";

/// Microsoft's WebView2 runtime download page (plan 4.5, "WebView2 missing").
const WEBVIEW_DOWNLOAD: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

/// Where the weather comes from.
const WEATHER: &str = "https://open-meteo.com/";

/// Something Pulso may open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// "Preview on this PC": `http://localhost:<port>/`.
    Preview(u16),
    /// One of Pulso's folders (log folder); created when missing.
    Folder(PathBuf),
    /// The Android SDK terms.
    AndroidTerms,
    /// The code signing policy.
    SigningPolicy,
    /// The help page.
    Help,
    /// The latest release.
    Releases,
    /// Microsoft's WebView2 download page.
    WebViewDownload,
    /// The site of the weather service.
    Weather,
}

impl Target {
    /// The one argument handed to the OS, or `None` when the target is not acceptable.
    fn argument(&self) -> Option<OsString> {
        let url = match self {
            Self::Preview(port) if *port >= 1024 => format!("http://localhost:{port}/"),
            Self::Preview(_) => return None,
            Self::Folder(path) => {
                if !path.is_absolute() {
                    return None;
                }
                if let Err(error) = std::fs::create_dir_all(path) {
                    log::warn!("{} could not be created: {error}", path.display());
                }
                return path.is_dir().then(|| path.as_os_str().to_owned());
            }
            Self::AndroidTerms => ANDROID_TERMS.to_string(),
            Self::SigningPolicy => SIGNING_POLICY.to_string(),
            Self::Help => HELP.to_string(),
            Self::Releases => RELEASES.to_string(),
            Self::WebViewDownload => WEBVIEW_DOWNLOAD.to_string(),
            Self::Weather => WEATHER.to_string(),
        };
        Some(OsString::from(url))
    }
}

/// Opens `target` on a worker thread; failures are logged.
pub fn open(target: Target) {
    let spawned = thread::Builder::new()
        .name("pulso-open".to_string())
        .spawn(move || {
            let Some(argument) = target.argument() else {
                log::warn!("open: refused {target:?}");
                return;
            };
            if os::open(&argument) {
                log::info!("open: {target:?}");
            } else {
                log::warn!("open: the OS could not open {target:?}");
            }
        });
    if let Err(error) = spawned {
        log::warn!("open: no thread: {error}");
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const SW_SHOWNORMAL: i32 = 1;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> *mut c_void;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *const c_void, coinit: u32) -> i32;
        fn CoUninitialize();
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    /// `ShellExecuteW(NULL, "open", target, NULL, NULL, SW_SHOWNORMAL)` on a COM thread, as
    /// the Shell documentation asks.
    pub fn open(target: &OsStr) -> bool {
        let verb = wide(OsStr::new("open"));
        let file = wide(target);
        let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        // SAFETY: the reserved argument must be null; this worker thread is new and owns
        // its COM apartment; a failure is only remembered so that it is not uninitialized.
        let initialized = unsafe { CoInitializeEx(ptr::null(), flags) } >= 0;
        // SAFETY: `verb` and `file` are NUL-terminated UTF-16 buffers that outlive the call;
        // the window, parameters and directory may be null.
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if initialized {
            // SAFETY: paired with the successful CoInitializeEx above, on the same thread.
            unsafe { CoUninitialize() };
        }
        // Values above 32 mean success (ShellExecuteW documentation).
        result as usize > 32
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::OsStr;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const OPEN: &str = "/usr/bin/open";
    const TIMEOUT: Duration = Duration::from_secs(10);

    /// `/usr/bin/open <target>`: absolute path, no shell, one argument, with a timeout. The
    /// argument is an `http(s)://` URL or an absolute path, so it is never read as an option.
    pub fn open(target: &OsStr) -> bool {
        let spawned = Command::new(OPEN)
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = spawned else {
            return false;
        };
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_arguments() {
        let preview = Target::Preview(8080).argument();
        assert_eq!(preview, Some(OsString::from("http://localhost:8080/")));
        assert_eq!(Target::Preview(80).argument(), None);
        assert_eq!(Target::Folder(PathBuf::from("relative")).argument(), None);
        let pages = [
            Target::AndroidTerms,
            Target::SigningPolicy,
            Target::Help,
            Target::Releases,
            Target::WebViewDownload,
        ];
        for page in pages {
            let url = page.argument().expect("fixed page");
            assert!(url.to_string_lossy().starts_with("https://"));
        }
        let folder = std::env::temp_dir();
        assert_eq!(
            Target::Folder(folder.clone()).argument(),
            Some(folder.into_os_string())
        );
    }
}

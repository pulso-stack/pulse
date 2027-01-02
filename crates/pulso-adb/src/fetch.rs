//! Download of the pinned platform-tools zip. The only file here using ureq (plan 3.6 item 12); the other is pulso-weather/src/http.rs.
//!
//! One host, one file, after consent. The zip is streamed to a temporary file with a hard
//! cap equal to the pinned size and hashed on the way; size, then SHA-256, must match the
//! pin before anything is extracted. Redirects are never followed, so the request cannot
//! leave `dl.google.com`. Integrity never depends on TLS.
//!
//! Test seams (plan 5.2): [`Source::production`] is the only constructor in a normal build.
//! [`Source::fixture`] (a local HTTP server and its own pin) and [`Source::google`] (the
//! real server with a pin the caller supplies) exist only in tests and with the
//! `test-seams` feature, which is off in the shipped app.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pulso_core::status::AppStatus;
use sha2::{Digest, Sha256};

use crate::extract::{self, ExtractError};
use crate::pin::{self, HostOs, Pin};

/// Longest wait for the connection to the download server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Longest wait for the response headers.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest time the whole download may take.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(600);

/// How often a rename is tried while another program (a virus scanner looking at the fresh
/// files, mostly) still holds something in the directory.
const RENAME_TRIES: u32 = 5;

/// Pause between two tries of a rename.
const RENAME_PAUSE: Duration = Duration::from_millis(200);

/// Windows error code of a sharing violation.
const SHARING_VIOLATION: i32 = 32;

/// Longest host name kept from a `Location` header for the log.
const MAX_LOGGED_HOST: usize = 80;

/// What a signer check says about one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignerVerdict {
    /// Signed by the expected publisher, chain and signature valid.
    Trusted,
    /// The file carries no signature.
    Unsigned,
    /// The signature is broken, or the signer is not the expected publisher.
    Invalid,
}

/// Checks the code signature of a file. The Windows implementation (`WinVerifyTrust`) lives
/// with the other OS code; tests use a fake.
pub trait SignerCheck: Send + Sync {
    /// Judges the signature of `file`.
    fn verdict(&self, file: &Path) -> SignerVerdict;
}

/// The signer check of platforms without one (macOS): the pinned SHA-256 is the only
/// trust decision, so every file counts as unsigned.
#[derive(Debug, Clone, Copy, Default)]
pub struct PinOnly;

impl SignerCheck for PinOnly {
    fn verdict(&self, _file: &Path) -> SignerVerdict {
        SignerVerdict::Unsigned
    }
}

/// Where the zip comes from and what it must be.
#[derive(Debug, Clone)]
pub struct Source {
    base_url: String,
    pin: Pin,
    os: HostOs,
    https_only: bool,
}

impl Source {
    /// The real download for `os`: Google's server and the pin compiled into this build.
    ///
    /// Fails with [`FetchError::PinIncomplete`] while the pin has no SHA-256.
    pub fn production(os: HostOs) -> Result<Self, FetchError> {
        let pins = pin::compiled().map_err(|_| FetchError::PinIncomplete)?;
        let pin = pins.for_os(os).clone();
        if !pin.is_complete() {
            return Err(FetchError::PinIncomplete);
        }
        Ok(Self {
            base_url: pin::GOOGLE_BASE_URL.to_owned(),
            pin,
            os,
            https_only: true,
        })
    }

    /// Google's server over HTTPS, exactly as in production, but with a pin supplied by the
    /// caller: the `adb-pin` job measures the SHA-256 before it is committed and runs the
    /// real download path with it.
    #[cfg(any(test, feature = "test-seams"))]
    pub fn google(pin: Pin, os: HostOs) -> Self {
        Self {
            base_url: pin::GOOGLE_BASE_URL.to_owned(),
            pin,
            os,
            https_only: true,
        }
    }

    /// A test download: any base URL (plain HTTP allowed, no proxy) and its own pin.
    #[cfg(any(test, feature = "test-seams"))]
    pub fn fixture(base_url: &str, pin: Pin, os: HostOs) -> Self {
        Self {
            base_url: base_url.to_owned(),
            pin,
            os,
            https_only: false,
        }
    }

    /// The pin this source must satisfy.
    pub fn pin(&self) -> &Pin {
        &self.pin
    }

    /// The OS whose files are extracted.
    pub fn os(&self) -> HostOs {
        self.os
    }

    fn url(&self) -> String {
        format!("{}{}", self.base_url, self.pin.file_name)
    }
}

/// Why the Android tools could not be downloaded and installed.
#[derive(Debug)]
pub enum FetchError {
    /// The pin has no SHA-256 yet, so nothing may be downloaded.
    PinIncomplete,
    /// No connection, a timeout, or the connection was cut.
    Network(String),
    /// The pinned file no longer exists on the server (404 or 410).
    Gone,
    /// The server answered with this unexpected status.
    Status(u16),
    /// The server tried to redirect the download; redirects are never followed.
    Redirect,
    /// The download is not exactly as long as the pin says.
    WrongSize,
    /// The server sent more bytes than the pin allows.
    TooLarge,
    /// The SHA-256 of the download differs from the pin.
    WrongHash,
    /// The named extracted file has a broken or foreign signature.
    Signer(String),
    /// The zip could not be extracted.
    Extract(ExtractError),
    /// A file could not be written on this PC.
    Io(io::Error),
}

impl FetchError {
    /// The state shown to the user for this failure (plan 4.5).
    pub fn status(&self) -> AppStatus {
        match self {
            Self::PinIncomplete | Self::Network(_) | Self::Status(_) | Self::Redirect => {
                AppStatus::ToolsDownloadFailed
            }
            Self::Gone => AppStatus::ToolsGone,
            Self::WrongSize | Self::TooLarge | Self::WrongHash | Self::Signer(_) => {
                AppStatus::ToolsMismatch
            }
            Self::Extract(ExtractError::Io(_)) | Self::Io(_) => AppStatus::CannotWrite,
            Self::Extract(_) => AppStatus::ToolsMismatch,
        }
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PinIncomplete => write!(f, "the Android tools pin has no SHA-256 yet"),
            Self::Network(detail) => write!(f, "download failed: {detail}"),
            Self::Gone => write!(f, "the pinned file is no longer on the server"),
            Self::Status(code) => write!(f, "the server answered with status {code}"),
            Self::Redirect => write!(f, "the server tried to redirect the download"),
            Self::WrongSize => write!(f, "the download has the wrong size"),
            Self::TooLarge => write!(f, "the download is larger than the pin allows"),
            Self::WrongHash => write!(f, "the download does not match the pinned SHA-256"),
            Self::Signer(name) => write!(f, "{name} has an invalid signature"),
            Self::Extract(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "could not write the Android tools: {error}"),
        }
    }
}

impl std::error::Error for FetchError {}

impl From<io::Error> for FetchError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ExtractError> for FetchError {
    fn from(error: ExtractError) -> Self {
        Self::Extract(error)
    }
}

/// The Android tools as installed by [`install`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// `<tools root>/<version>`.
    pub dir: PathBuf,
    /// The adb binary inside `dir`.
    pub adb: PathBuf,
    /// The platform-tools version.
    pub version: String,
}

/// Temporary paths of one install attempt, all inside the tools root.
struct Work {
    root: PathBuf,
    zip: PathBuf,
    staging: PathBuf,
    /// Where the installed copy waits while the new one takes its place.
    old: PathBuf,
}

fn status_error(status: u16) -> FetchError {
    match status {
        404 | 410 => FetchError::Gone,
        300..=399 => FetchError::Redirect,
        other => FetchError::Status(other),
    }
}

fn request_error(error: ureq::Error) -> FetchError {
    match error {
        ureq::Error::StatusCode(code) => status_error(code),
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => FetchError::Redirect,
        other => FetchError::Network(other.to_string()),
    }
}

fn build_agent(source: &Source) -> ureq::Agent {
    // ring is the only crypto provider in the tree; handing it over explicitly avoids a
    // process-wide default. Certificates are judged by the OS trust store.
    // rustls deprecates ring's default_provider only because ring has no post-quantum key
    // exchange; the download's integrity comes from the pinned SHA-256, not from TLS, and
    // aws-lc-rs would add a C/CMake build to the tree.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let mut builder = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(source.https_only)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        .timeout_global(Some(TOTAL_TIMEOUT));
    if !source.https_only {
        // Test fixtures are local: never send them through a proxy from the environment.
        builder = builder.proxy(None);
    }
    ureq::Agent::new_with_config(builder.build())
}

/// The host of a `Location` header, reduced to what is safe to log.
fn redirect_host(location: &[u8]) -> String {
    let text = String::from_utf8_lossy(location);
    let text: &str = &text;
    let rest = match text.split_once("://") {
        Some((_scheme, rest)) => rest,
        None => text,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':');
    host.chars().filter(safe).take(MAX_LOGGED_HOST).collect()
}

fn percent(done: u64, total: u64) -> u8 {
    let value = u128::from(done.min(total)) * 100 / u128::from(total.max(1));
    u8::try_from(value).unwrap_or(100)
}

/// Streams the zip to `zip_path`, capped at the pinned size, and checks size and hash.
fn download(
    source: &Source,
    expected: &str,
    zip_path: &Path,
    progress: &mut dyn FnMut(u8),
) -> Result<(), FetchError> {
    let size = source.pin.size;
    let url = source.url();
    let agent = build_agent(source);
    // `identity`: the pinned size and hash are those of the bytes as stored at Google.
    let request = agent.get(url.as_str());
    let request = request.header("Accept-Encoding", "identity");
    let response = request.call().map_err(request_error)?;
    let status = response.status().as_u16();
    if (300..=399).contains(&status) {
        // Never followed (the pinned host is the only one); logged so that a mirror
        // redirect in some network can be diagnosed.
        let location = response.headers().get("location");
        let host = location.map(|value| redirect_host(value.as_bytes()));
        let host = host.unwrap_or_default();
        log::warn!("the download server answered {status} with a redirect to \"{host}\"");
    }
    if status != 200 {
        return Err(status_error(status));
    }
    let declared = response.body().content_length();
    if declared.is_some_and(|length| length > size) {
        return Err(FetchError::TooLarge);
    }
    if declared.is_some_and(|length| length < size) {
        return Err(FetchError::WrongSize);
    }
    let mut reader = response.into_body().into_reader();
    let mut file = File::create(zip_path)?;
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut shown: u8 = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    progress(0);
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(FetchError::Network(error.to_string())),
        };
        total += count as u64;
        if total > size {
            return Err(FetchError::TooLarge);
        }
        hasher.update(&chunk[..count]);
        file.write_all(&chunk[..count])?;
        let now = percent(total, size);
        if now != shown {
            shown = now;
            progress(now);
        }
    }
    file.sync_all()?;
    drop(file);
    if total != size {
        return Err(FetchError::WrongSize);
    }
    let actual = pin::to_hex(hasher.finalize().as_slice());
    if actual != expected {
        return Err(FetchError::WrongHash);
    }
    Ok(())
}

fn is_pe_file(file: &Path) -> bool {
    let extension = file.extension();
    extension.is_some_and(|ext| ext == "exe" || ext == "dll")
}

/// Windows only: defence in depth after the hash check. A missing signature is logged, an
/// invalid or foreign one refuses the install.
fn check_signer(signer: &dyn SignerCheck, os: HostOs, file: &Path) -> Result<(), FetchError> {
    if os != HostOs::Windows || !is_pe_file(file) {
        return Ok(());
    }
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match signer.verdict(file) {
        SignerVerdict::Trusted => Ok(()),
        SignerVerdict::Unsigned => {
            log::warn!("{name} is not signed; the pinned SHA-256 is the trust decision");
            Ok(())
        }
        SignerVerdict::Invalid => Err(FetchError::Signer(name)),
    }
}

fn is_held(error: &io::Error) -> bool {
    let sharing = cfg!(windows) && error.raw_os_error() == Some(SHARING_VIOLATION);
    let kind = error.kind();
    let denied = kind == io::ErrorKind::PermissionDenied;
    sharing || denied || kind == io::ErrorKind::ResourceBusy
}

/// `fs::rename` that waits a moment and tries again while the source is held by another
/// program (Windows: a scanner that still reads freshly written `.exe` and `.dll` files).
fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 1;
    loop {
        match fs::rename(from, to) {
            Err(error) if is_held(&error) && tries < RENAME_TRIES => {
                tries += 1;
                thread::sleep(RENAME_PAUSE);
            }
            other => return other,
        }
    }
}

/// Puts the staged directory at `dir`. A copy that is already there is moved aside first
/// and deleted last, so it is never left half deleted: when one of its files is in use (a
/// running `adb.exe`), moving it aside fails and nothing has changed.
pub(crate) fn replace_dir(staging: &Path, dir: &Path, old: &Path) -> io::Result<()> {
    let had_old = dir.exists();
    if had_old {
        rename_with_retry(dir, old)?;
    }
    if let Err(error) = rename_with_retry(staging, dir) {
        if had_old {
            // Back to how it was.
            let _ = fs::rename(old, dir);
        }
        return Err(error);
    }
    if had_old && let Err(error) = fs::remove_dir_all(old) {
        // The next install removes it.
        log::warn!("the replaced Android tools could not be removed yet: {error}");
    }
    Ok(())
}

fn is_leftover(name: &str) -> bool {
    let download = name.starts_with("download-") && name.ends_with(".zip.part");
    download || name.starts_with("staging-") || name.starts_with("old-")
}

/// Removes what earlier attempts left in the tools root, also those of a Pulso that was
/// killed half way (their names carry another process id).
fn remove_leftovers(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !is_leftover(&name.to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let removed = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(error) = removed {
            log::warn!("a leftover of an earlier download could not be removed: {error}");
        }
    }
}

/// Extracts the verified zip into the staging directory, checks the signatures and moves
/// the result to `<tools root>/<version>`.
fn unpack_zip(
    source: &Source,
    signer: &dyn SignerCheck,
    work: &Work,
) -> Result<Installed, FetchError> {
    let os = source.os;
    let files = extract::extract_file(&work.zip, os, &work.staging)?;
    for file in &files {
        check_signer(signer, os, file)?;
    }
    let version = source.pin.version.clone();
    let dir = work.root.join(&version);
    replace_dir(&work.staging, &dir, &work.old)?;
    Ok(Installed {
        adb: dir.join(os.adb_file_name()),
        dir,
        version,
    })
}

fn run(
    source: &Source,
    signer: &dyn SignerCheck,
    work: &Work,
    progress: &mut dyn FnMut(u8),
) -> Result<Installed, FetchError> {
    let Some(expected) = source.pin.sha256.as_deref() else {
        return Err(FetchError::PinIncomplete);
    };
    fs::create_dir_all(&work.root)?;
    remove_leftovers(&work.root);
    download(source, expected, &work.zip, progress)?;
    unpack_zip(source, signer, work)
}

/// Downloads the pinned zip of `source`, verifies it and installs the allowlisted files
/// into `<tools_root>/<version>/`. `progress` receives the download percentage (0..=100).
///
/// Nothing is left behind on failure: the partial download and the staging directory are
/// removed, and a previously installed version is only replaced after every check passed.
/// Leftovers of an attempt that was killed are removed by the next one.
///
/// Replacing a version that is installed already needs its files to be free: stop Pulso's
/// own adb server first (`ServerManager::stop_if_ours`). While they are in use the install
/// fails and the installed copy stays complete.
pub fn install(
    source: &Source,
    signer: &dyn SignerCheck,
    tools_root: &Path,
    progress: &mut dyn FnMut(u8),
) -> Result<Installed, FetchError> {
    let id = std::process::id();
    let work = Work {
        root: tools_root.to_path_buf(),
        zip: tools_root.join(format!("download-{id}.zip.part")),
        staging: tools_root.join(format!("staging-{id}")),
        old: tools_root.join(format!("old-{id}")),
    };
    let result = run(source, signer, &work, progress);
    let _ = fs::remove_file(&work.zip);
    let _ = fs::remove_dir_all(&work.staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert!(matches!(status_error(404), FetchError::Gone));
        assert!(matches!(status_error(410), FetchError::Gone));
        assert!(matches!(status_error(301), FetchError::Redirect));
        assert!(matches!(status_error(302), FetchError::Redirect));
        assert!(matches!(status_error(500), FetchError::Status(500)));
        assert!(matches!(status_error(206), FetchError::Status(206)));
    }

    #[test]
    fn user_facing_states() {
        assert_eq!(FetchError::Gone.status(), AppStatus::ToolsGone);
        assert_eq!(FetchError::WrongHash.status(), AppStatus::ToolsMismatch);
        let failed = AppStatus::ToolsDownloadFailed;
        assert_eq!(FetchError::Redirect.status(), failed);
        let unsafe_zip = FetchError::Extract(ExtractError::UnsafeEntry);
        assert_eq!(unsafe_zip.status(), AppStatus::ToolsMismatch);
        let disk = FetchError::Io(io::Error::other("disk full"));
        assert_eq!(disk.status(), AppStatus::CannotWrite);
    }

    #[test]
    fn percentages() {
        assert_eq!(percent(0, 200), 0);
        assert_eq!(percent(100, 200), 50);
        assert_eq!(percent(200, 200), 100);
        assert_eq!(percent(300, 200), 100);
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(u64::MAX, u64::MAX), 100);
    }

    #[test]
    fn redirect_hosts_are_cut_down_for_the_log() {
        let plain = redirect_host(b"https://redirector.gvt1.com/edgedl/android/x.zip?a=b");
        assert_eq!(plain, "redirector.gvt1.com");
        let with_user = redirect_host(b"http://user:secret@example.com:8080/x");
        assert_eq!(with_user, "example.com:8080");
        assert_eq!(redirect_host(b"//example.com/x"), "");
        assert_eq!(redirect_host(b"/relative/path"), "");
        assert_eq!(redirect_host(b"example.com#fragment"), "example.com");
        let escaped = redirect_host(b"https://ex\x1b[31mample.com\r\n/x");
        assert_eq!(escaped, "ex31mample.com");
        assert_eq!(redirect_host(&[0xff, b'a', b'/']), "a");
        let long = redirect_host(&[b'h'; 500]);
        assert_eq!(long.len(), MAX_LOGGED_HOST);
    }

    #[test]
    fn leftover_names() {
        assert!(is_leftover("download-4242.zip.part"));
        assert!(is_leftover("staging-4242"));
        assert!(is_leftover("staging-v0-4242"));
        assert!(is_leftover("old-4242"));
        assert!(!is_leftover("37.0.3"));
        assert!(!is_leftover("phone-journal.json"));
        assert!(!is_leftover("download-notes.txt"));
        assert!(!is_leftover("adb"));
    }

    #[test]
    fn a_directory_is_replaced_as_a_whole() {
        let root = std::env::temp_dir().join(format!("pulso-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (staging, dir, old) = (
            root.join("staging-1"),
            root.join("1.0.0"),
            root.join("old-1"),
        );

        // Nothing installed yet.
        fs::create_dir_all(&staging).expect("create");
        fs::write(staging.join("adb"), b"first").expect("write");
        replace_dir(&staging, &dir, &old).expect("installed");
        assert_eq!(fs::read(dir.join("adb")).expect("adb"), b"first");
        assert!(!staging.exists());

        // A second version takes its place; nothing of the first one stays.
        fs::write(dir.join("only-in-first.txt"), b"x").expect("write");
        fs::create_dir_all(&staging).expect("create");
        fs::write(staging.join("adb"), b"second").expect("write");
        replace_dir(&staging, &dir, &old).expect("replaced");
        assert_eq!(fs::read(dir.join("adb")).expect("adb"), b"second");
        assert!(!dir.join("only-in-first.txt").exists());
        assert!(!staging.exists());
        assert!(!old.exists());

        // A staging directory that is not there: the installed copy is put back.
        let result = replace_dir(&staging, &dir, &old);
        assert!(result.is_err());
        assert_eq!(fs::read(dir.join("adb")).expect("adb"), b"second");
        assert!(!old.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn google_sources_are_https_only() {
        let pins = pin::compiled().expect("valid pin");
        let mut pin = pins.windows.clone();
        pin.sha256 = Some("ab".repeat(32));
        let source = Source::google(pin, HostOs::Windows);
        assert!(source.https_only);
        assert!(source.url().starts_with(pin::GOOGLE_BASE_URL));
        assert!(source.pin().is_complete());
    }

    #[test]
    fn production_follows_the_compiled_pin() {
        let pins = pin::compiled().expect("valid pin");
        for os in [HostOs::Windows, HostOs::MacOs] {
            let complete = pins.for_os(os).is_complete();
            match Source::production(os) {
                Ok(source) => {
                    assert!(complete);
                    assert!(source.url().starts_with(pin::GOOGLE_BASE_URL));
                    assert!(source.https_only);
                    assert_eq!(source.os(), os);
                    assert_eq!(source.pin(), pins.for_os(os));
                }
                Err(error) => {
                    assert!(!complete);
                    assert!(matches!(error, FetchError::PinIncomplete));
                }
            }
        }
    }

    #[test]
    fn an_incomplete_pin_downloads_nothing() {
        let pin = Pin {
            version: "1.0.0".to_owned(),
            file_name: "tools.zip".to_owned(),
            size: 10,
            sha256: None,
            sha1: "0".repeat(40),
        };
        // Nothing listens on port 9 here; the pin check comes before any connection.
        let source = Source::fixture("http://127.0.0.1:9/", pin, HostOs::Windows);
        let root = std::env::temp_dir().join(format!("pulso-fetch-{}", std::process::id()));
        let result = install(&source, &PinOnly, &root, &mut |_| {});
        assert!(matches!(result, Err(FetchError::PinIncomplete)));
        assert!(!root.exists());
    }

    #[test]
    fn signer_rules() {
        struct Fixed(SignerVerdict);
        impl SignerCheck for Fixed {
            fn verdict(&self, _file: &Path) -> SignerVerdict {
                self.0
            }
        }
        let exe = Path::new("adb.exe");
        let windows = HostOs::Windows;
        assert!(check_signer(&Fixed(SignerVerdict::Trusted), windows, exe).is_ok());
        assert!(check_signer(&Fixed(SignerVerdict::Unsigned), windows, exe).is_ok());
        let refused = check_signer(&Fixed(SignerVerdict::Invalid), windows, exe);
        assert!(matches!(refused, Err(FetchError::Signer(name)) if name == "adb.exe"));

        // Only Windows PE files are checked.
        let text = Path::new("NOTICE.txt");
        assert!(check_signer(&Fixed(SignerVerdict::Invalid), windows, text).is_ok());
        let mac = HostOs::MacOs;
        assert!(check_signer(&Fixed(SignerVerdict::Invalid), mac, Path::new("adb")).is_ok());
    }
}

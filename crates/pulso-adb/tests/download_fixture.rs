//! The download, verification and extraction of the Android tools against a local HTTP
//! fixture (plan 5.2 and 6.5): good, wrong hash, truncated, oversized, zip-slip, redirect,
//! 404, and the signer rules with a fake signer.
//!
//! Uses the test seams of `fetch.rs` (`Source::fixture`), so the whole file only exists with
//! the `test-seams` feature: `cargo test -p pulso-adb --features test-seams`. The real URL,
//! pin and signatures are checked by the `adb-pin` job of `.github/workflows/adb.yml`, which
//! also runs the two ignored tests at the end of this file against Google's real zip.

#![cfg(feature = "test-seams")]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use pulso_adb::extract::ExtractError;
use pulso_adb::fetch::{self, FetchError, Installed, PinOnly, SignerCheck, SignerVerdict, Source};
use pulso_adb::pin::{self, HostOs, Pin};
use pulso_adb::testkit::{FakeSigner, build_zip};

const VERSION: &str = "9.9.9";
const FILE_NAME: &str = "tools.zip";

// ---------------------------------------------------------------------------------------
// The HTTP fixture
// ---------------------------------------------------------------------------------------

/// What the fixture answers to every request.
enum Reply {
    /// 200 with a `Content-Length` header and the whole body.
    Body(Vec<u8>),
    /// 200 without a length: the body ends when the connection closes.
    Stream(Vec<u8>),
    /// 200 that announces the whole body and sends half of it.
    Truncated(Vec<u8>),
    /// A status without a body.
    Status(&'static str),
    /// 302 to this location.
    Redirect(String),
}

struct Served {
    port: u16,
    reply: Mutex<Reply>,
    requests: Mutex<Vec<String>>,
    stop: AtomicBool,
}

fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 || stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head);
    text.lines().next().map(str::to_owned)
}

fn head(status: &str, length: Option<usize>, extra: &str) -> Vec<u8> {
    let mut text = format!("HTTP/1.1 {status}\r\nConnection: close\r\n{extra}");
    if let Some(length) = length {
        text.push_str(&format!("Content-Length: {length}\r\n"));
    }
    text.push_str("\r\n");
    text.into_bytes()
}

fn send(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes);
}

/// Writes the reply; returns false when the connection must simply be cut afterwards.
fn write_reply(stream: &mut TcpStream, reply: &Reply) -> bool {
    match reply {
        Reply::Body(body) => {
            send(stream, &head("200 OK", Some(body.len()), ""));
            send(stream, body);
        }
        Reply::Stream(body) => {
            send(stream, &head("200 OK", None, ""));
            send(stream, body);
        }
        Reply::Truncated(body) => {
            send(stream, &head("200 OK", Some(body.len()), ""));
            send(stream, &body[..body.len() / 2]);
            return false;
        }
        Reply::Status(status) => send(stream, &head(status, Some(0), "")),
        Reply::Redirect(location) => {
            let extra = format!("Location: {location}\r\n");
            send(stream, &head("302 Found", Some(0), &extra));
        }
    }
    true
}

fn respond(mut stream: TcpStream, served: &Served) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some(request_line) = read_head(&mut stream) else {
        return;
    };
    served.requests.lock().expect("lock").push(request_line);
    let polite = {
        let reply = served.reply.lock().expect("lock");
        write_reply(&mut stream, &reply)
    };
    if polite {
        let _ = stream.shutdown(Shutdown::Write);
        let mut sink = [0u8; 64];
        while matches!(stream.read(&mut sink), Ok(count) if count > 0) {}
    }
}

fn accept_loop(listener: &TcpListener, served: &Arc<Served>) {
    for stream in listener.incoming() {
        if served.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(stream) = stream {
            let served = Arc::clone(served);
            thread::spawn(move || respond(stream, &served));
        }
    }
}

/// A local HTTP server that gives the same reply to every request and records them.
struct Fixture {
    served: Arc<Served>,
}

impl Fixture {
    fn start(reply: Reply) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("address").port();
        let served = Arc::new(Served {
            port,
            reply: Mutex::new(reply),
            requests: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let for_thread = Arc::clone(&served);
        thread::spawn(move || accept_loop(&listener, &for_thread));
        Self { served }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.served.port)
    }

    fn requests(&self) -> Vec<String> {
        self.served.requests.lock().expect("lock").clone()
    }

    fn set_reply(&self, reply: Reply) {
        *self.served.reply.lock().expect("lock") = reply;
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.served.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.served.port));
    }
}

// ---------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh parent directory for one test; the tools root inside it does not exist yet.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let name = format!("pulso-download-{}-{tag}-{id}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the test directory");
        Self { path }
    }

    fn root(&self) -> PathBuf {
        self.path.join("platform-tools")
    }

    /// Names of everything in the tools root (empty when it does not exist).
    fn root_names(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.root()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A zip like Google's Windows one, with a filler so that it spans many reads.
fn windows_zip() -> Vec<u8> {
    let filler = vec![7u8; 300_000];
    let entries: [(&str, &[u8]); 7] = [
        ("platform-tools/", b""),
        ("platform-tools/adb.exe", b"MZ adb"),
        ("platform-tools/AdbWinApi.dll", b"MZ api"),
        ("platform-tools/AdbWinUsbApi.dll", b"MZ usb"),
        ("platform-tools/NOTICE.txt", b"notice"),
        ("platform-tools/fastboot.exe", b"MZ fastboot"),
        ("platform-tools/filler.bin", &filler),
    ];
    build_zip(&entries, true)
}

fn pin_for(zip: &[u8]) -> Pin {
    Pin {
        version: VERSION.to_owned(),
        file_name: FILE_NAME.to_owned(),
        size: zip.len() as u64,
        sha256: Some(pin::sha256_hex(zip)),
        sha1: "0".repeat(40),
    }
}

fn trusted() -> FakeSigner {
    FakeSigner::all(SignerVerdict::Trusted)
}

/// Runs one install against the fixture; returns the result and the progress reports.
fn install(
    fixture: &Fixture,
    pin: Pin,
    os: HostOs,
    signer: &dyn SignerCheck,
    root: &Path,
) -> (Result<Installed, FetchError>, Vec<u8>) {
    let source = Source::fixture(&fixture.base_url(), pin, os);
    let mut progress: Vec<u8> = Vec::new();
    let mut report = |percent: u8| progress.push(percent);
    let result = fetch::install(&source, signer, root, &mut report);
    (result, progress)
}

/// The usual case: a Windows source and a signer that trusts everything.
fn install_windows(fixture: &Fixture, pin: Pin, dir: &TempDir) -> Result<Installed, FetchError> {
    install(fixture, pin, HostOs::Windows, &trusted(), &dir.root()).0
}

// ---------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------

#[test]
fn a_good_download_is_installed() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("good");

    let (result, progress) = install(&fixture, pin, HostOs::Windows, &trusted(), &dir.root());
    let installed = result.expect("installed");
    assert_eq!(installed.version, VERSION);
    assert_eq!(installed.dir, dir.root().join(VERSION));
    assert_eq!(installed.adb, dir.root().join(VERSION).join("adb.exe"));
    let adb = std::fs::read(&installed.adb).expect("adb.exe");
    assert_eq!(adb, b"MZ adb");

    let mut files: Vec<String> = std::fs::read_dir(&installed.dir)
        .expect("the version directory")
        .map(|entry| entry.expect("entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    files.sort();
    let expected = "AdbWinApi.dll AdbWinUsbApi.dll NOTICE.txt adb.exe";
    assert_eq!(files.join(" "), expected);

    // Nothing but the version directory is left, and one request was made.
    assert_eq!(dir.root_names(), [VERSION]);
    assert_eq!(fixture.requests(), ["GET /tools.zip HTTP/1.1"]);
    assert_eq!(progress.first(), Some(&0));
    assert_eq!(progress.last(), Some(&100));
    assert!(progress.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn a_body_without_a_length_is_accepted_when_it_matches() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Stream(zip));
    let dir = TempDir::new("stream");
    install_windows(&fixture, pin, &dir).expect("installed");
    assert_eq!(dir.root_names(), [VERSION]);
}

#[test]
fn a_wrong_hash_is_refused_and_removed() {
    let zip = windows_zip();
    let mut pin = pin_for(&zip);
    pin.sha256 = Some(pin::sha256_hex(b"some other file"));
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("hash");
    let result = install_windows(&fixture, pin, &dir);
    assert!(matches!(result, Err(FetchError::WrongHash)), "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn a_truncated_download_is_refused_and_removed() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Truncated(zip));
    let dir = TempDir::new("truncated");
    let result = install_windows(&fixture, pin, &dir);
    let cut = matches!(result, Err(FetchError::Network(_) | FetchError::WrongSize));
    assert!(cut, "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn a_short_download_is_refused() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let short = zip[..zip.len() - 1].to_vec();
    let dir = TempDir::new("short");

    let fixture = Fixture::start(Reply::Body(short.clone()));
    let result = install_windows(&fixture, pin.clone(), &dir);
    assert!(matches!(result, Err(FetchError::WrongSize)), "{result:?}");

    fixture.set_reply(Reply::Stream(short));
    let result = install_windows(&fixture, pin, &dir);
    assert!(matches!(result, Err(FetchError::WrongSize)), "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn an_oversized_download_is_cut_off() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let mut large = zip;
    large.resize(large.len() + 500_000, 0);
    let dir = TempDir::new("oversized");

    // Announced: refused before a byte of the body is read.
    let fixture = Fixture::start(Reply::Body(large.clone()));
    let result = install_windows(&fixture, pin.clone(), &dir);
    assert!(matches!(result, Err(FetchError::TooLarge)), "{result:?}");

    // Not announced: the stream is cut at the pinned size.
    fixture.set_reply(Reply::Stream(large));
    let result = install_windows(&fixture, pin, &dir);
    assert!(matches!(result, Err(FetchError::TooLarge)), "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn zip_slip_is_refused_even_with_a_matching_pin() {
    let entries: [(&str, &[u8]); 5] = [
        ("platform-tools/adb.exe", b"MZ adb"),
        ("platform-tools/AdbWinApi.dll", b"MZ api"),
        ("platform-tools/AdbWinUsbApi.dll", b"MZ usb"),
        ("../evil.txt", b"evil"),
        ("platform-tools/../../evil.txt", b"evil"),
    ];
    let zip = build_zip(&entries, false);
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("slip");
    let result = install_windows(&fixture, pin, &dir);
    let unsafe_entry = matches!(result, Err(FetchError::Extract(ExtractError::UnsafeEntry)));
    assert!(unsafe_entry, "{result:?}");
    assert!(dir.root_names().is_empty());
    assert!(!dir.root().join("evil.txt").exists());
    assert!(!dir.path.join("evil.txt").exists());
    let above = dir.path.with_file_name("evil.txt");
    assert!(!above.exists());
}

#[test]
fn a_zip_without_adb_is_refused() {
    let entries: [(&str, &[u8]); 1] = [("platform-tools/NOTICE.txt", b"notice")];
    let zip = build_zip(&entries, false);
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("noadb");
    let result = install_windows(&fixture, pin, &dir);
    let missing = matches!(result, Err(FetchError::Extract(ExtractError::Missing(_))));
    assert!(missing, "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn a_redirect_is_never_followed() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    // Even a redirect to a server that has the right file is refused.
    let location = format!("{}{FILE_NAME}", fixture.base_url());
    let redirecting = Fixture::start(Reply::Redirect(location));
    let dir = TempDir::new("redirect");
    let result = install_windows(&redirecting, pin, &dir);
    assert!(matches!(result, Err(FetchError::Redirect)), "{result:?}");
    assert_eq!(redirecting.requests().len(), 1);
    assert!(fixture.requests().is_empty());
    assert!(dir.root_names().is_empty());
}

#[test]
fn a_missing_file_and_a_server_error_are_told_apart() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let dir = TempDir::new("status");

    let fixture = Fixture::start(Reply::Status("404 Not Found"));
    let result = install_windows(&fixture, pin.clone(), &dir);
    assert!(matches!(result, Err(FetchError::Gone)), "{result:?}");

    fixture.set_reply(Reply::Status("410 Gone"));
    let result = install_windows(&fixture, pin.clone(), &dir);
    assert!(matches!(result, Err(FetchError::Gone)), "{result:?}");

    fixture.set_reply(Reply::Status("500 Internal Server Error"));
    let result = install_windows(&fixture, pin, &dir);
    assert!(matches!(result, Err(FetchError::Status(500))));
    assert!(dir.root_names().is_empty());
}

#[test]
fn no_server_is_a_network_error() {
    let zip = windows_zip();
    // Port 1 is outside the range the OS hands out and nothing listens on it.
    let base = "http://127.0.0.1:1/";
    let source = Source::fixture(base, pin_for(&zip), HostOs::Windows);
    let dir = TempDir::new("offline");
    let result = fetch::install(&source, &trusted(), &dir.root(), &mut |_| {});
    assert!(matches!(result, Err(FetchError::Network(_))), "{result:?}");
    assert!(dir.root_names().is_empty());
}

#[test]
fn an_incomplete_pin_makes_no_request() {
    let zip = windows_zip();
    let mut pin = pin_for(&zip);
    pin.sha256 = None;
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("incomplete");
    let result = install_windows(&fixture, pin, &dir);
    assert!(matches!(result, Err(FetchError::PinIncomplete)));
    assert!(fixture.requests().is_empty());
    assert!(!dir.root().exists());
}

#[test]
fn an_invalid_signature_refuses_the_install() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("signer");

    let root = dir.root();
    let bad_dll = trusted().with("AdbWinUsbApi.dll", SignerVerdict::Invalid);
    let (result, _) = install(&fixture, pin.clone(), HostOs::Windows, &bad_dll, &root);
    let Err(FetchError::Signer(name)) = result else {
        panic!("an invalid signature must refuse the install");
    };
    assert_eq!(name, "AdbWinUsbApi.dll");
    assert!(dir.root_names().is_empty());

    // A missing signature is logged, not fatal: the pinned hash is the trust decision.
    let unsigned = FakeSigner::all(SignerVerdict::Unsigned);
    let (result, _) = install(&fixture, pin, HostOs::Windows, &unsigned, &root);
    result.expect("installed");
    assert_eq!(dir.root_names(), [VERSION]);
}

#[test]
fn a_failed_download_keeps_the_installed_version() {
    let zip = windows_zip();
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip.clone()));
    let dir = TempDir::new("keep");
    let installed = install_windows(&fixture, pin.clone(), &dir).expect("installed");
    let marker = installed.dir.join("marker.txt");
    std::fs::write(&marker, b"still here").expect("write");

    fixture.set_reply(Reply::Truncated(zip.clone()));
    assert!(install_windows(&fixture, pin.clone(), &dir).is_err());
    assert!(marker.exists());
    assert!(installed.adb.exists());
    assert_eq!(dir.root_names(), [VERSION]);

    // A good download replaces the directory as a whole.
    fixture.set_reply(Reply::Body(zip));
    install_windows(&fixture, pin, &dir).expect("installed");
    assert!(!marker.exists());
    assert!(installed.adb.exists());
}

#[test]
fn the_macos_files_are_installed_and_executable() {
    let entries: [(&str, &[u8]); 3] = [
        ("platform-tools/adb", b"adb for macOS"),
        ("platform-tools/NOTICE.txt", b"notice"),
        ("platform-tools/adb.exe", b"not for this OS"),
    ];
    let zip = build_zip(&entries, true);
    let pin = pin_for(&zip);
    let fixture = Fixture::start(Reply::Body(zip));
    let dir = TempDir::new("macos");
    // A signer that refuses everything: it is not consulted for macOS files.
    let refuse = FakeSigner::all(SignerVerdict::Invalid);
    let (result, _) = install(&fixture, pin, HostOs::MacOs, &refuse, &dir.root());
    let installed = result.expect("installed");
    assert_eq!(installed.adb, dir.root().join(VERSION).join("adb"));
    assert!(!installed.dir.join("adb.exe").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(&installed.adb).expect("adb");
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
    }
}

/// The OS whose pin the `adb-pin` job is checking.
fn real_os() -> HostOs {
    let os_name = std::env::var("PULSO_ADB_REAL_OS").expect("PULSO_ADB_REAL_OS");
    match os_name.as_str() {
        "windows" => HostOs::Windows,
        "macos" => HostOs::MacOs,
        other => panic!("unknown PULSO_ADB_REAL_OS: {other}"),
    }
}

/// Not run by default: the `adb-pin` job points it at Google's real zip, already checked
/// against the pin there, to prove that the real archive passes the allowlist extraction.
#[test]
#[ignore = "needs PULSO_ADB_REAL_ZIP and PULSO_ADB_REAL_OS (set by the adb-pin job)"]
fn the_real_zip_extracts() {
    let zip = std::env::var("PULSO_ADB_REAL_ZIP").expect("PULSO_ADB_REAL_ZIP");
    let os = real_os();
    let dir = TempDir::new("real");
    let dest = dir.path.join("extracted");
    let files = pulso_adb::extract::extract_file(Path::new(&zip), os, &dest).expect("extracts");
    let adb = dest.join(os.adb_file_name());
    assert!(files.contains(&adb));
    let size = std::fs::metadata(&adb).expect("adb").len();
    assert!(size > 1_000_000, "adb is only {size} bytes");
    for name in pulso_adb::extract::allowlist(os) {
        assert!(dest.join(name).is_file(), "{name} was not extracted");
    }
}

/// Not run by default: the `adb-pin` job runs the production download path against Google
/// itself (HTTPS only, the certificate judged by the OS trust store, no redirect followed,
/// size and SHA-256 checked) with the SHA-256 it has just measured. No other test reaches
/// that code over TLS, and this one runs even while the pin has no committed hash.
#[test]
#[ignore = "downloads from dl.google.com; needs PULSO_ADB_REAL_OS and PULSO_ADB_REAL_SHA256"]
fn the_real_download_installs() {
    let os = real_os();
    let measured = std::env::var("PULSO_ADB_REAL_SHA256").expect("PULSO_ADB_REAL_SHA256");
    let pins = pin::compiled().expect("valid pin");
    let mut pin = pins.for_os(os).clone();
    // A committed hash must be the measured one; a missing one is filled in for this run.
    if let Some(committed) = &pin.sha256 {
        assert_eq!(committed, &measured);
    }
    pin.sha256 = Some(measured);
    // The compiled pin as it is once it is complete; until then the same code path with
    // the measured hash.
    let source = Source::production(os).unwrap_or_else(|_| Source::google(pin, os));

    let dir = TempDir::new("google");
    let mut last = 0u8;
    let mut report = |percent: u8| last = percent;
    let result = fetch::install(&source, &PinOnly, &dir.root(), &mut report);
    let installed = result.expect("installed from dl.google.com");
    assert_eq!(last, 100);
    assert_eq!(installed.version, pins.version);
    assert_eq!(dir.root_names(), [pins.version.as_str()]);
    let size = std::fs::metadata(&installed.adb).expect("adb").len();
    assert!(size > 1_000_000, "adb is only {size} bytes");
    for name in pulso_adb::extract::allowlist(os) {
        assert!(installed.dir.join(name).is_file(), "{name} is missing");
    }
}

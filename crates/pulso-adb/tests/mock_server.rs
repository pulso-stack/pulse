//! The wire client, the phone state machine and the server lifecycle against a mock adb
//! server: a real TCP listener on `127.0.0.1` that speaks the smart-socket protocol and
//! simulates one phone (reverse rules, `stay_on_while_plugged_in`, the two rotation settings,
//! packages, `am start`).
//!
//! Nothing here needs adb, a phone or the network, so it runs on every CI platform.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use pulso_adb::backend::{AdbBackend, DeviceInfo, DeviceState};
use pulso_adb::backend::{DeviceListCallback, ReverseRule, ShellOutput};
use pulso_adb::commands::RotationSetting;
use pulso_adb::error::AdbError;
use pulso_adb::fetch::{PinOnly, SignerCheck, SignerVerdict};
use pulso_adb::journal::{self, Journal, JournalEntry};
use pulso_adb::owner::{ListenerOwner, PortOwner};
use pulso_adb::phone::{Landscape, RestoreOutcome, StayAwake, restore_all, restore_entry};
use pulso_adb::phone::{Phone, PhoneError, PhoneOptions, PhoneState};
use pulso_adb::server::{self, ServerError, ServerManager};
use pulso_adb::wire::WireClient;

const SERIAL: &str = "a1b2c3d4";
const PORT: u16 = 8080;
const SETTING: &str = "stay_on_while_plugged_in";
const AUTO_ROTATION: &str = "accelerometer_rotation";
const USER_ROTATION: &str = "user_rotation";
const RC_SUFFIX: &str = "; echo __pulso_rc=$?";
const PHONE_LINE: &str = "a1b2c3d4 device product:chiron model:Mi_MIX_2 transport_id:1\n";
const FORWARD_REQUEST: &str = "reverse:forward:norebind:tcp:8080;tcp:8080";
const DAY: u64 = 24 * 60 * 60;

// ---------------------------------------------------------------------------------------
// The mock adb server
// ---------------------------------------------------------------------------------------

/// How the mock answers a connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Like an adb server.
    Adb,
    /// Like some other program that happens to listen on the port.
    Garbage,
    /// `OKAY` followed by a length prefix that is not hexadecimal.
    BadLength,
    /// Accepts the connection and never answers.
    Silent,
}

/// The simulated server and phone.
struct World {
    mode: Mode,
    version: String,
    devices: String,
    stay_on: String,
    auto_rotation: String,
    user_rotation: String,
    rules: Vec<(String, String)>,
    packages: Vec<String>,
    refuse_put: bool,
    ignore_svc: bool,
    refuse_rotation: bool,
    ignore_rotation: bool,
    /// Name of the one rotation setting whose `settings put` changes nothing.
    ignore_only: Option<&'static str>,
    fail_forward: bool,
    cut_forward: bool,
    intruder: Option<(String, String)>,
    pm_fails: bool,
    am_error: bool,
    drop_marker: bool,
    shell_log: Vec<String>,
    requests: Vec<String>,
    killed: bool,
}

impl World {
    fn new() -> Self {
        Self {
            mode: Mode::Adb,
            version: "0029".to_owned(),
            devices: PHONE_LINE.to_owned(),
            stay_on: "0".to_owned(),
            auto_rotation: "1".to_owned(),
            user_rotation: "0".to_owned(),
            rules: Vec::new(),
            packages: vec!["com.android.chrome".to_owned()],
            refuse_put: false,
            ignore_svc: false,
            refuse_rotation: false,
            ignore_rotation: false,
            ignore_only: None,
            fail_forward: false,
            cut_forward: false,
            intruder: None,
            pm_fails: false,
            am_error: false,
            drop_marker: false,
            shell_log: Vec::new(),
            requests: Vec::new(),
            killed: false,
        }
    }

    fn device_state(&self, serial: &str) -> Option<String> {
        for line in self.devices.lines() {
            let mut fields = line.split_ascii_whitespace();
            if fields.next() == Some(serial) {
                return fields.next().map(str::to_owned);
            }
        }
        None
    }

    fn rules_text(&self) -> String {
        let mut text = String::new();
        for (remote, local) in &self.rules {
            text.push_str(&format!("UsbFfs {remote} {local}\n"));
        }
        text
    }

    fn has_rule(&self, remote: &str, local: &str) -> bool {
        self.rules.iter().any(|(r, l)| r == remote && l == local)
    }

    fn add_rule(&mut self, remote: &str, local: &str) {
        self.rules.retain(|(known, _)| known != remote);
        self.rules.push((remote.to_owned(), local.to_owned()));
    }

    fn remove_rule(&mut self, remote: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|(known, _)| known != remote);
        self.rules.len() != before
    }

    fn put_setting(&mut self, value: &str) -> (String, i32) {
        if self.refuse_put {
            let text = "java.lang.SecurityException: Permission denial\n";
            return (text.to_owned(), 255);
        }
        self.stay_on = value.to_owned();
        (String::new(), 0)
    }

    fn get_rotation(&self, name: &str) -> (String, i32) {
        match name {
            AUTO_ROTATION => (format!("{}\n", self.auto_rotation), 0),
            USER_ROTATION => (format!("{}\n", self.user_rotation), 0),
            // What `settings get` prints for a key that is not set.
            _ => ("null\n".to_owned(), 0),
        }
    }

    fn put_rotation(&mut self, name: &str, value: &str) -> (String, i32) {
        if self.refuse_rotation {
            let text = "java.lang.SecurityException: Permission denial\n";
            return (text.to_owned(), 255);
        }
        if self.ignore_rotation || self.ignore_only == Some(name) {
            return (String::new(), 0);
        }
        match name {
            AUTO_ROTATION => self.auto_rotation = value.to_owned(),
            USER_ROTATION => self.user_rotation = value.to_owned(),
            _ => {}
        }
        (String::new(), 0)
    }

    fn svc(&mut self, mode: &str) -> (String, i32) {
        let value = match mode {
            "false" => "0",
            "ac" => "1",
            "usb" => "2",
            "wireless" => "4",
            "true" => "7",
            _ => return ("Usage: svc power stayon\n".to_owned(), 1),
        };
        if !self.ignore_svc {
            self.stay_on = value.to_owned();
        }
        (String::new(), 0)
    }

    fn list_packages(&self) -> (String, i32) {
        if self.pm_fails {
            return ("cmd: Failure calling service package\n".to_owned(), 20);
        }
        let mut text = String::new();
        for package in &self.packages {
            text.push_str(&format!("package:{package}\n"));
        }
        (text, 0)
    }

    fn am_start(&self) -> (String, i32) {
        let mut text = "Starting: Intent { act=android.intent.action.VIEW }\n".to_owned();
        if self.am_error {
            text.push_str("Error: Activity not started, unable to resolve Intent\n");
        }
        (text, 0)
    }

    fn simulate(&mut self, body: &str) -> (String, i32) {
        let words: Vec<&str> = body.split(' ').collect();
        match words.as_slice() {
            ["settings", "get", "global", SETTING] => (format!("{}\n", self.stay_on), 0),
            ["settings", "put", "global", SETTING, value] => self.put_setting(value),
            ["settings", "get", "system", name] => self.get_rotation(name),
            ["settings", "put", "system", name, value] => self.put_rotation(name, value),
            ["svc", "power", "stayon", mode] => self.svc(mode),
            ["input", "keyevent", "KEYCODE_WAKEUP"] => (String::new(), 0),
            ["pm", "list", "packages", "-e"] => self.list_packages(),
            ["am", "start", ..] => self.am_start(),
            _ => ("/system/bin/sh: command not found\n".to_owned(), 127),
        }
    }

    fn run_shell(&mut self, command: &str) -> String {
        self.shell_log.push(command.to_owned());
        let body = command.strip_suffix(RC_SUFFIX).unwrap_or(command);
        let (mut text, code) = self.simulate(body);
        if !self.drop_marker {
            text.push_str(&format!("__pulso_rc={code}\n"));
        }
        text
    }

    /// The shell commands received, without the exit-status suffix.
    fn commands(&self) -> Vec<String> {
        let strip = |command: &String| command.replace(RC_SUFFIX, "");
        self.shell_log.iter().map(strip).collect()
    }

    fn count_commands(&self, prefix: &str) -> usize {
        let commands = self.commands();
        commands.iter().filter(|c| c.starts_with(prefix)).count()
    }
}

struct Shared {
    port: u16,
    world: Mutex<World>,
    stop: AtomicBool,
}

impl Shared {
    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().expect("the world lock is not poisoned")
    }

    fn stop_listening(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so that it sees the flag and closes the listener.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn send(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes);
}

fn block(text: &str) -> Vec<u8> {
    format!("{:04x}{text}", text.len()).into_bytes()
}

fn okay(stream: &mut TcpStream) {
    send(stream, b"OKAY");
}

fn fail(stream: &mut TcpStream, message: &str) {
    send(stream, b"FAIL");
    send(stream, &block(message));
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix).ok()?;
    let digits = std::str::from_utf8(&prefix).ok()?;
    let length = usize::from_str_radix(digits, 16).ok()?;
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload).ok()?;
    String::from_utf8(payload).ok()
}

/// `host:track-devices-l`: the list now, then again whenever it changes.
fn track(stream: &mut TcpStream, shared: &Shared) {
    let mut sent: Option<String> = None;
    let started = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(10) {
        let current = shared.world().devices.clone();
        if sent.as_ref() != Some(&current) {
            if stream.write_all(&block(&current)).is_err() {
                return;
            }
            sent = Some(current);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// What the phone does with `reverse:forward:[norebind:]<remote>;<local>`.
fn forward_verdict(world: &mut World, spec: &str) -> Result<(), &'static str> {
    // Another tool binds a port between the client's look at the list and this request.
    if let Some((remote, local)) = world.intruder.take() {
        world.add_rule(&remote, &local);
    }
    let (no_rebind, spec) = match spec.strip_prefix("norebind:") {
        Some(rest) => (true, rest),
        None => (false, spec),
    };
    let Some((remote, local)) = spec.split_once(';') else {
        return Err("bad forward specification");
    };
    if world.fail_forward {
        return Err("cannot bind listener");
    }
    if no_rebind && world.rules.iter().any(|(known, _)| known == remote) {
        return Err("cannot rebind existing socket");
    }
    world.add_rule(remote, local);
    Ok(())
}

fn forward(stream: &mut TcpStream, shared: &Shared, spec: &str) {
    okay(stream);
    if shared.world().cut_forward {
        // The connection is lost before the phone answers: nobody knows what it did.
        return;
    }
    let verdict = forward_verdict(&mut shared.world(), spec);
    match verdict {
        Ok(()) => okay(stream),
        Err(message) => fail(stream, message),
    }
}

fn kill_forward(stream: &mut TcpStream, shared: &Shared, remote: &str) {
    okay(stream);
    let removed = shared.world().remove_rule(remote);
    if removed {
        okay(stream);
    } else {
        fail(stream, "listener not found");
    }
}

/// The services of one device, after `host:transport:<serial>`.
fn transport(stream: &mut TcpStream, shared: &Shared, serial: &str) {
    let state = shared.world().device_state(serial);
    if state.as_deref() != Some("device") {
        fail(stream, "device not found or not ready");
        return;
    }
    okay(stream);
    let Some(service) = read_request(stream) else {
        return;
    };
    shared.world().requests.push(service.clone());
    if service == "reverse:list-forward" {
        let text = shared.world().rules_text();
        okay(stream);
        send(stream, &block(&text));
    } else if let Some(spec) = service.strip_prefix("reverse:forward:") {
        forward(stream, shared, spec);
    } else if let Some(remote) = service.strip_prefix("reverse:killforward:") {
        kill_forward(stream, shared, remote);
    } else if let Some(command) = service.strip_prefix("shell:") {
        okay(stream);
        let output = shared.world().run_shell(command);
        send(stream, output.as_bytes());
    } else {
        fail(stream, "unknown service");
    }
}

fn answer(stream: &mut TcpStream, shared: &Shared, request: &str) {
    match request {
        "host:version" => {
            let version = shared.world().version.clone();
            okay(stream);
            send(stream, &block(&version));
        }
        "host:devices-l" => {
            let devices = shared.world().devices.clone();
            okay(stream);
            send(stream, &block(&devices));
        }
        "host:track-devices-l" => {
            okay(stream);
            track(stream, shared);
        }
        "host:kill" => {
            // Recorded before the answer: the client may look as soon as it has read it.
            shared.world().killed = true;
            okay(stream);
            shared.stop_listening();
        }
        other => match other.strip_prefix("host:transport:") {
            Some(serial) => transport(stream, shared, serial),
            None => fail(stream, "unknown host service"),
        },
    }
}

fn serve(mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let mode = shared.world().mode;
    shared.world().requests.push(request.clone());
    match mode {
        Mode::Adb => answer(&mut stream, shared, &request),
        Mode::Garbage => send(&mut stream, b"HTTP/1.1 400 Bad Request\r\n\r\n"),
        Mode::BadLength => send(&mut stream, b"OKAYzzzz"),
        Mode::Silent => thread::sleep(Duration::from_secs(2)),
    }
    // Close politely: say "no more data", then wait for the client to hang up, so that the
    // answer is never lost to a connection reset.
    let _ = stream.shutdown(Shutdown::Write);
    let mut sink = [0u8; 64];
    while matches!(stream.read(&mut sink), Ok(count) if count > 0) {}
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(stream) = stream {
            let shared = Arc::clone(shared);
            thread::spawn(move || serve(stream, &shared));
        }
    }
}

/// A mock adb server on a free port; it stops when dropped or on `host:kill`.
struct MockAdb {
    shared: Arc<Shared>,
}

impl MockAdb {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("address").port();
        let shared = Arc::new(Shared {
            port,
            world: Mutex::new(World::new()),
            stop: AtomicBool::new(false),
        });
        let for_thread = Arc::clone(&shared);
        thread::spawn(move || accept_loop(&listener, &for_thread));
        Self { shared }
    }

    fn port(&self) -> u16 {
        self.shared.port
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.shared.world()
    }

    fn client(&self) -> WireClient {
        WireClient::with_timeout(self.port(), Duration::from_secs(5))
    }

    fn set_stay_on(&self, value: &str) {
        self.world().stay_on = value.to_owned();
    }

    fn stay_on(&self) -> String {
        self.world().stay_on.clone()
    }

    /// Sets `accelerometer_rotation` and `user_rotation` on the simulated phone.
    fn set_rotation(&self, auto: &str, user: &str) {
        let mut world = self.world();
        world.auto_rotation = auto.to_owned();
        world.user_rotation = user.to_owned();
    }

    /// `accelerometer_rotation` and `user_rotation` of the simulated phone.
    fn rotation(&self) -> (String, String) {
        let world = self.world();
        (world.auto_rotation.clone(), world.user_rotation.clone())
    }

    fn has_rule(&self, remote: &str, local: &str) -> bool {
        self.world().has_rule(remote, local)
    }

    fn rule_count(&self) -> usize {
        self.world().rules.len()
    }

    fn count_commands(&self, prefix: &str) -> usize {
        self.world().count_commands(prefix)
    }

    fn last_am_start(&self) -> String {
        let commands = self.world().commands();
        let found = commands.iter().rev().find(|c| c.starts_with("am start"));
        found.cloned().unwrap_or_default()
    }

    fn was_asked(&self, request: &str) -> bool {
        self.world().requests.iter().any(|r| r == request)
    }
}

impl Drop for MockAdb {
    fn drop(&mut self) {
        self.shared.stop_listening();
    }
}

// ---------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory for one test, removed when dropped.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let name = format!("pulso-mock-{}-{tag}-{id}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the test directory");
        Self { path }
    }

    fn journal_path(&self) -> PathBuf {
        self.path.join(journal::JOURNAL_FILE)
    }

    fn journal(&self, now: u64) -> Journal {
        Journal::load(&self.journal_path(), now)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn options(keep_awake: bool) -> PhoneOptions {
    PhoneOptions {
        port: PORT,
        keep_awake,
        keep_landscape: false,
        browser: None,
    }
}

/// "Keep the phone in landscape" on, "keep the phone screen on" off.
fn landscape_options() -> PhoneOptions {
    PhoneOptions {
        keep_landscape: true,
        ..options(false)
    }
}

/// `(accelerometer_rotation, user_rotation)` as the mock holds them.
fn rotation(auto: &str, user: &str) -> (String, String) {
    (auto.to_owned(), user.to_owned())
}

/// The landscape Pulso asks for: auto-rotate off, one quarter turn.
fn landscape() -> (String, String) {
    rotation("0", "1")
}

/// A phone that the device tracker reported as ready.
fn ready_phone(options: PhoneOptions) -> Phone {
    let mut phone = Phone::new(SERIAL, options).expect("valid serial and port");
    phone.observe(Some(DeviceState::Device));
    phone
}

/// `Phone::configure` that must succeed.
fn configure(phone: &mut Phone, client: &mut WireClient, journal: &mut Journal, now: u64) {
    let result = phone.configure(client, journal, now);
    result.expect("configure");
}

fn ready_device() -> DeviceInfo {
    DeviceInfo {
        serial: SERIAL.to_owned(),
        state: DeviceState::Device,
        model: Some("Mi MIX 2".to_owned()),
    }
}

fn tcp(port: u16) -> String {
    format!("tcp:{port}")
}

struct FakeOwner(PortOwner);

impl ListenerOwner for FakeOwner {
    fn owner_of(&self, _port: u16) -> PortOwner {
        self.0.clone()
    }
}

struct RefuseAll;

impl SignerCheck for RefuseAll {
    fn verdict(&self, _file: &Path) -> SignerVerdict {
        SignerVerdict::Invalid
    }
}

/// A port on which nothing listens. Fixed and outside the range the OS hands out, so a
/// mock server of another test can never be given it while this one expects it closed.
const CLOSED_PORT: u16 = 1;

// ---------------------------------------------------------------------------------------
// Wire client
// ---------------------------------------------------------------------------------------

#[test]
fn version_is_read() {
    let adb = MockAdb::start();
    assert_eq!(adb.client().server_version().expect("version"), 41);
    adb.world().version = "0010".to_owned();
    assert_eq!(adb.client().server_version().expect("version"), 16);
}

#[test]
fn a_program_that_is_not_adb_is_a_protocol_error() {
    let adb = MockAdb::start();
    adb.world().mode = Mode::Garbage;
    let result = adb.client().server_version();
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");

    adb.world().mode = Mode::BadLength;
    let result = adb.client().server_version();
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");

    adb.world().mode = Mode::Adb;
    adb.world().version = "not hex!".to_owned();
    let result = adb.client().server_version();
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");
}

#[test]
fn a_silent_server_times_out() {
    let adb = MockAdb::start();
    adb.world().mode = Mode::Silent;
    let mut client = WireClient::with_timeout(adb.port(), Duration::from_millis(300));
    let started = Instant::now();
    let result = client.server_version();
    assert!(matches!(result, Err(AdbError::Timeout)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn nothing_listening_is_an_io_error() {
    let mut client = WireClient::with_timeout(CLOSED_PORT, Duration::from_secs(2));
    let result = client.server_version();
    let refused = matches!(result, Err(AdbError::Io(_) | AdbError::Timeout));
    assert!(refused, "{result:?}");
}

#[test]
fn devices_are_listed() {
    let adb = MockAdb::start();
    let devices = adb.client().devices().expect("devices");
    assert_eq!(devices, [ready_device()]);

    let text = "a1b2c3d4 unauthorized transport_id:1\nbad;serial device\nemulator-5554 offline\n";
    adb.world().devices = text.to_owned();
    let devices = adb.client().devices().expect("devices");
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].state, DeviceState::Unauthorized);
    assert_eq!(devices[1].serial, "emulator-5554");
    assert_eq!(devices[1].state, DeviceState::Offline);
}

#[test]
fn device_changes_are_pushed() {
    let adb = MockAdb::start();
    let shared = Arc::clone(&adb.shared);

    let mut seen: Vec<Vec<DeviceInfo>> = Vec::new();
    let mut on_change = |list: Vec<DeviceInfo>| {
        seen.push(list);
        if seen.len() == 1 {
            // The cable is pulled once the first list has arrived (no timer involved).
            shared.world().devices = String::new();
        }
        seen.len() < 2
    };
    let result = adb.client().track_devices(&mut on_change);
    result.expect("tracking");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], [ready_device()]);
    assert!(seen[1].is_empty());
}

#[test]
fn tracking_stops_on_the_stop_flag() {
    let adb = MockAdb::start();
    let stop = Arc::new(AtomicBool::new(false));
    let setter = Arc::clone(&stop);

    let mut client = adb.client().with_stop_flag(stop);
    let mut lists = 0;
    let mut on_change = |_list: Vec<DeviceInfo>| {
        lists += 1;
        // Someone asks for the stop while the first list is handled; the callback itself
        // says "go on", so only the flag can end the tracking.
        setter.store(true, Ordering::SeqCst);
        true
    };
    let started = Instant::now();
    client.track_devices(&mut on_change).expect("tracking");
    assert_eq!(lists, 1);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_tracker_that_loses_its_server_reports_it() {
    let adb = MockAdb::start();
    let shared = Arc::clone(&adb.shared);
    let killer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        shared.stop_listening();
    });
    let mut on_change = |_list: Vec<DeviceInfo>| true;
    let result = adb.client().track_devices(&mut on_change);
    killer.join().expect("the killer thread");
    assert!(result.is_err());
}

#[test]
fn reverse_rules_are_added_listed_and_removed() {
    let adb = MockAdb::start();
    let mut client = adb.client();
    assert!(client.reverse_list(SERIAL).expect("list").is_empty());

    client.reverse_add(SERIAL, PORT).expect("add");
    assert!(adb.was_asked(FORWARD_REQUEST));
    let rules = client.reverse_list(SERIAL).expect("list");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].remote, "tcp:8080");
    assert_eq!(rules[0].local, "tcp:8080");

    client.reverse_remove(SERIAL, PORT).expect("remove");
    assert!(adb.was_asked("reverse:killforward:tcp:8080"));
    assert_eq!(adb.rule_count(), 0);

    let result = client.reverse_remove(SERIAL, PORT);
    assert!(matches!(result, Err(AdbError::Refused(_))), "{result:?}");
    let result = client.reverse_add(SERIAL, 0);
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");
}

#[test]
fn a_refused_forward_is_reported() {
    let adb = MockAdb::start();
    adb.world().fail_forward = true;
    let result = adb.client().reverse_add(SERIAL, PORT);
    let shown = format!("{result:?}");
    let Err(AdbError::Refused(message)) = result else {
        panic!("the refusal must be reported: {shown}");
    };
    assert_eq!(message, "cannot bind listener");
}

#[test]
fn a_port_that_is_bound_already_is_never_rebound() {
    let adb = MockAdb::start();
    adb.world().add_rule("tcp:8080", "tcp:9999");
    let result = adb.client().reverse_add(SERIAL, PORT);
    let shown = format!("{result:?}");
    let Err(AdbError::Refused(message)) = result else {
        panic!("the phone must refuse to rebind: {shown}");
    };
    assert_eq!(message, "cannot rebind existing socket");
    assert!(adb.has_rule("tcp:8080", "tcp:9999"));
    assert_eq!(adb.rule_count(), 1);
}

#[test]
fn an_unknown_or_unready_device_is_refused() {
    let adb = MockAdb::start();
    let result = adb.client().reverse_list("other-serial");
    assert!(matches!(result, Err(AdbError::Refused(_))), "{result:?}");

    adb.world().devices = "a1b2c3d4 unauthorized transport_id:1\n".to_owned();
    let result = adb.client().reverse_list(SERIAL);
    assert!(matches!(result, Err(AdbError::Refused(_))), "{result:?}");
}

#[test]
fn bad_serials_and_free_text_never_reach_the_server() {
    let adb = MockAdb::start();
    let mut client = adb.client();
    let result = client.reverse_list("bad serial; reboot");
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");
    let result = client.shell(SERIAL, "reboot");
    assert!(matches!(result, Err(AdbError::Protocol(_))), "{result:?}");
    assert!(adb.world().requests.is_empty());
}

#[test]
fn a_non_zero_exit_status_is_detected() {
    let adb = MockAdb::start();
    let mut client = adb.client();
    let command = format!("no-such-command{RC_SUFFIX}");
    let output = client.shell(SERIAL, &command).expect("shell");
    assert_eq!(output.exit_code, Some(127));
    assert_eq!(output.stdout, "/system/bin/sh: command not found\n");

    let command = format!("settings get global {SETTING}{RC_SUFFIX}");
    let output = client.shell(SERIAL, &command).expect("shell");
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, "0\n");
}

#[test]
fn a_missing_marker_is_a_failure() {
    let adb = MockAdb::start();
    adb.world().drop_marker = true;
    let command = format!("settings get global {SETTING}{RC_SUFFIX}");
    let output = adb.client().shell(SERIAL, &command).expect("shell");
    assert_eq!(output.exit_code, None);
    assert_eq!(output.stdout, "0\n");
}

#[test]
fn kill_is_sent_when_asked() {
    let adb = MockAdb::start();
    adb.client().kill_server().expect("kill");
    assert!(adb.world().killed);
}

// ---------------------------------------------------------------------------------------
// Phone state machine (plan 5.5)
// ---------------------------------------------------------------------------------------

#[test]
fn originals_without_the_usb_bit_get_it_and_are_restored() {
    for original in [0u8, 1, 4, 5] {
        let adb = MockAdb::start();
        let dir = TempDir::new("apply");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_stay_on(&original.to_string());

        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.state(), PhoneState::Configured, "{original}");
        assert_eq!(phone.stay_awake(), StayAwake::Applied, "{original}");
        assert_eq!(adb.stay_on(), (original | 2).to_string(), "{original}");
        assert!(adb.has_rule("tcp:8080", "tcp:8080"), "{original}");

        // The file on disk says exactly what was changed.
        let stored = dir.journal(1000);
        let entry = stored.get(SERIAL).expect("journaled");
        assert_eq!(entry.port, PORT);
        assert!(entry.reverse_created);
        assert_eq!(entry.original_stayon, Some(original));
        assert_eq!(entry.written_stayon, Some(original | 2));

        let outcome = phone.restore(&mut client, &mut journal);
        assert_eq!(outcome, RestoreOutcome::Restored, "{original}");
        assert_eq!(adb.stay_on(), original.to_string(), "{original}");
        assert_eq!(adb.rule_count(), 0, "{original}");
        assert!(journal.is_empty(), "{original}");
        assert!(dir.journal(1000).is_empty(), "{original}");
        assert_eq!(phone.state(), PhoneState::Ready);
    }
}

#[test]
fn zero_uses_the_proven_svc_form() {
    let adb = MockAdb::start();
    let dir = TempDir::new("svc");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.count_commands("svc power stayon usb"), 1);
    assert_eq!(adb.count_commands("settings put"), 0);

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.count_commands("svc power stayon false"), 1);
    assert_eq!(adb.count_commands("settings put"), 0);
}

#[test]
fn an_original_with_the_usb_bit_is_never_touched() {
    for original in [2u8, 3, 6, 7] {
        let adb = MockAdb::start();
        let dir = TempDir::new("usb");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_stay_on(&original.to_string());

        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.stay_awake(), StayAwake::AlreadyOn, "{original}");
        let entry = journal.get(SERIAL).expect("journaled");
        assert_eq!(entry.original_stayon, None);
        assert_eq!(entry.written_stayon, None);

        let outcome = phone.restore(&mut client, &mut journal);
        assert_eq!(outcome, RestoreOutcome::Restored, "{original}");
        assert_eq!(adb.stay_on(), original.to_string(), "{original}");
        assert_eq!(adb.count_commands("svc"), 0, "{original}");
        assert_eq!(adb.count_commands("settings put"), 0, "{original}");
    }
}

#[test]
fn keep_awake_off_reads_and_writes_nothing() {
    let adb = MockAdb::start();
    let dir = TempDir::new("off");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.stay_awake(), StayAwake::NotRequested);
    assert!(adb.world().shell_log.is_empty());
    assert_eq!(adb.stay_on(), "0");
}

#[test]
fn a_refused_settings_put_falls_back_to_svc() {
    let adb = MockAdb::start();
    let dir = TempDir::new("miui");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.set_stay_on("1");
    adb.world().refuse_put = true;

    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.stay_awake(), StayAwake::Applied);
    assert_eq!(adb.stay_on(), "2");
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.original_stayon, Some(1));
    assert_eq!(entry.written_stayon, Some(2));

    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "1");
    assert_eq!(adb.count_commands("svc power stayon ac"), 1);
}

#[test]
fn an_unreadable_setting_is_left_alone() {
    for (value, drop_marker) in [("null", false), ("garbage", false), ("0", true)] {
        let adb = MockAdb::start();
        let dir = TempDir::new("unreadable");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_stay_on(value);
        adb.world().drop_marker = drop_marker;

        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.state(), PhoneState::Configured, "{value}");
        assert_eq!(phone.stay_awake(), StayAwake::Unavailable, "{value}");
        assert_eq!(adb.stay_on(), value);
        assert_eq!(adb.count_commands("svc"), 0, "{value}");
        assert_eq!(adb.count_commands("settings put"), 0, "{value}");
        let entry = journal.get(SERIAL).expect("journaled");
        assert_eq!(entry.written_stayon, None);
    }
}

#[test]
fn a_phone_that_ignores_the_change_leaves_nothing_to_undo() {
    let adb = MockAdb::start();
    let dir = TempDir::new("ignored");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().ignore_svc = true;

    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.stay_awake(), StayAwake::Unavailable);
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.original_stayon, None);
    assert_eq!(entry.written_stayon, None);
}

#[test]
fn a_value_the_user_changed_is_not_restored() {
    let adb = MockAdb::start();
    let dir = TempDir::new("changed");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.stay_on(), "2");

    // The user turns "Stay awake" on by hand while the phone is unplugged.
    adb.set_stay_on("7");
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "7");
    assert_eq!(adb.rule_count(), 0);
    assert!(journal.is_empty());
    assert_eq!(adb.count_commands("svc power stayon false"), 0);
}

#[test]
fn a_change_is_journaled_before_it_is_applied() {
    let adb = MockAdb::start();
    let dir = TempDir::new("before");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().cut_forward = true;

    let mut phone = ready_phone(options(false));
    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::Adb(AdbError::Io(_)))));
    assert_eq!(phone.state(), PhoneState::Ready);
    // The attempt is on disk although nobody knows whether the phone created the rule.
    let stored = dir.journal(1000);
    assert!(stored.get(SERIAL).expect("journaled").reverse_created);

    // Undoing it finds no rule and simply clears the entry.
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert!(dir.journal(1000).is_empty());
}

#[test]
fn a_rule_the_phone_refused_is_not_journaled_as_ours() {
    let adb = MockAdb::start();
    let dir = TempDir::new("refused");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().fail_forward = true;

    let mut phone = ready_phone(options(false));
    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::Adb(AdbError::Refused(_)))));
    assert_eq!(phone.state(), PhoneState::Ready);
    // A clear "no": there is no rule, so the journal claims none.
    assert!(journal.is_empty());
    assert!(dir.journal(1000).is_empty());

    // The same mapping created later by another tool is therefore never removed.
    adb.world().add_rule("tcp:8080", "tcp:8080");
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Nothing);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
}

#[test]
fn a_port_taken_at_the_last_moment_is_not_overwritten() {
    let adb = MockAdb::start();
    let dir = TempDir::new("race");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    // Free when Pulso looks at the list, bound by another tool when it asks for the rule.
    let elsewhere = ("tcp:8080".to_owned(), "tcp:9999".to_owned());
    adb.world().intruder = Some(elsewhere);

    let mut phone = ready_phone(options(true));
    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::PortTaken)));
    assert_eq!(phone.state(), PhoneState::Ready);
    assert!(adb.was_asked(FORWARD_REQUEST));
    assert!(adb.has_rule("tcp:8080", "tcp:9999"));
    assert_eq!(adb.rule_count(), 1);
    assert!(dir.journal(1000).is_empty());
    assert!(adb.world().shell_log.is_empty());
}

#[test]
fn the_same_rule_made_by_another_tool_at_the_last_moment_is_used_but_not_ours() {
    let adb = MockAdb::start();
    let dir = TempDir::new("race-same");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let same = ("tcp:8080".to_owned(), "tcp:8080".to_owned());
    adb.world().intruder = Some(same);

    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.state(), PhoneState::Configured);
    assert!(journal.get(SERIAL).is_none());

    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Nothing);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
}

#[test]
fn a_killed_pulso_restores_after_the_restart() {
    let adb = MockAdb::start();
    let dir = TempDir::new("restart");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
        // The process dies here: nothing is restored.
    }
    assert_eq!(adb.stay_on(), "2");
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));

    // After the restart the phone is not connected yet: the entry waits.
    let mut journal = dir.journal(5000);
    let outcomes = restore_all(&mut client, &mut journal, &[]);
    assert_eq!(outcomes, [(SERIAL.to_owned(), RestoreOutcome::Pending)]);
    assert_eq!(journal.len(), 1);

    // It is back: everything is undone from the journal alone.
    let outcomes = restore_all(&mut client, &mut journal, &[ready_device()]);
    assert_eq!(outcomes, [(SERIAL.to_owned(), RestoreOutcome::Restored)]);
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(adb.rule_count(), 0);
    assert!(dir.journal(5000).is_empty());
}

#[test]
fn an_unreachable_phone_stays_pending() {
    let adb = MockAdb::start();
    let dir = TempDir::new("pending");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);

    // The cable is pulled between the device event and the restore.
    adb.world().devices = String::new();
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Pending);
    let entry = journal.get(SERIAL).expect("still journaled");
    assert!(entry.reverse_created);
    assert_eq!(entry.written_stayon, Some(2));

    adb.world().devices = PHONE_LINE.to_owned();
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "0");
}

#[test]
fn a_phone_that_refuses_the_restore_is_reported() {
    let adb = MockAdb::start();
    let dir = TempDir::new("stuck");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);

    adb.world().ignore_svc = true;
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::StayAwakeStuck);
    assert_eq!(adb.rule_count(), 0);
    let entry = journal.get(SERIAL).expect("still journaled");
    assert!(!entry.reverse_created);
    assert_eq!(entry.original_stayon, Some(0));

    // The next attempt succeeds and clears the entry.
    adb.world().ignore_svc = false;
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert!(journal.is_empty());
}

#[test]
fn using_the_phone_again_keeps_the_journaled_original() {
    let adb = MockAdb::start();
    let dir = TempDir::new("again");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
    }
    let mut journal = dir.journal(2000);
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 2000);
    assert_eq!(phone.stay_awake(), StayAwake::Applied);
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.original_stayon, Some(0));
    assert_eq!(entry.written_stayon, Some(2));
    assert_eq!(adb.count_commands("svc power stayon usb"), 1);
    assert_eq!(adb.rule_count(), 1);

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.stay_on(), "0");
}

#[test]
fn an_existing_rule_is_not_ours_and_is_left_in_place() {
    let adb = MockAdb::start();
    let dir = TempDir::new("notours");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().add_rule("tcp:8080", "tcp:8080");

    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.state(), PhoneState::Configured);
    assert!(journal.get(SERIAL).is_none());
    assert!(!adb.was_asked(FORWARD_REQUEST));

    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Nothing);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
}

#[test]
fn a_port_forwarded_elsewhere_stops_the_setup() {
    let adb = MockAdb::start();
    let dir = TempDir::new("taken");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().add_rule("tcp:8080", "tcp:9999");

    let mut phone = ready_phone(options(true));
    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::PortTaken)));
    assert_eq!(phone.state(), PhoneState::Ready);
    assert!(adb.has_rule("tcp:8080", "tcp:9999"));
    assert!(journal.is_empty());
    assert!(adb.world().shell_log.is_empty());
}

#[test]
fn a_rule_that_vanished_is_created_again() {
    let adb = MockAdb::start();
    let dir = TempDir::new("recheck");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);

    // The phone restarted: its reverse rules are gone.
    adb.world().rules.clear();
    configure(&mut phone, &mut client, &mut journal, 1030);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    assert!(journal.get(SERIAL).expect("journaled").reverse_created);
}

#[test]
fn a_new_port_moves_the_rule() {
    let adb = MockAdb::start();
    let dir = TempDir::new("port");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);

    let mut moved = options(false);
    moved.port = 8081;
    let mut phone = ready_phone(moved);
    configure(&mut phone, &mut client, &mut journal, 2000);
    assert!(!adb.has_rule(&tcp(PORT), &tcp(PORT)));
    assert!(adb.has_rule("tcp:8081", "tcp:8081"));
    assert_eq!(journal.get(SERIAL).expect("journaled").port, 8081);

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.rule_count(), 0);
}

#[test]
fn turning_keep_awake_off_restores_only_that() {
    let adb = MockAdb::start();
    let dir = TempDir::new("toggle");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.stay_on(), "2");

    let outcome = phone.set_keep_awake(false, &mut client, &mut journal, 1100);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(phone.stay_awake(), StayAwake::NotRequested);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.written_stayon, None);

    let outcome = phone.set_keep_awake(true, &mut client, &mut journal, 1200);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Nothing);
    assert_eq!(phone.stay_awake(), StayAwake::Applied);
    assert_eq!(adb.stay_on(), "2");
}

#[test]
fn entries_older_than_thirty_days_are_forgotten() {
    let adb = MockAdb::start();
    let dir = TempDir::new("expired");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
    }
    let mut journal = dir.journal(1001 + journal::EXPIRY_SECS);
    assert!(journal.is_empty());
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Nothing);
    assert_eq!(adb.stay_on(), "2");
}

#[test]
fn a_phone_in_regular_use_never_expires() {
    let adb = MockAdb::start();
    let dir = TempDir::new("in-use");
    let mut client = adb.client();
    let start = 1_000_000;
    {
        let mut journal = dir.journal(start);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, start);
        // The re-check half a minute later writes no new date.
        configure(&mut phone, &mut client, &mut journal, start + 30);
        let entry = journal.get(SERIAL).expect("journaled");
        assert_eq!(entry.applied_at, start);
    }

    // Used again 29 days later: everything is in place, and the entry gets a new date.
    let later = start + 29 * DAY;
    {
        let mut journal = dir.journal(later);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, later);
        assert_eq!(phone.stay_awake(), StayAwake::Applied);
        let entry = dir.journal(later).get(SERIAL).cloned();
        let entry = entry.expect("journaled");
        assert_eq!(entry.applied_at, later);
        assert_eq!(entry.original_stayon, Some(0));
        assert_eq!(adb.count_commands("svc power stayon usb"), 1);
    }

    // 31 days after the first setup the entry is still there, and so is the way back.
    let mut journal = dir.journal(start + 31 * DAY);
    let entry = journal.get(SERIAL).expect("still journaled");
    assert!(entry.reverse_created);
    assert_eq!(entry.original_stayon, Some(0));
    assert_eq!(entry.written_stayon, Some(2));
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(adb.rule_count(), 0);
    assert!(dir.journal(start + 31 * DAY).is_empty());
}

#[test]
fn a_value_left_on_the_phone_is_put_back_once_the_option_is_off() {
    let adb = MockAdb::start();
    let dir = TempDir::new("left");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.stay_on(), "2");

    // The phone is unplugged, then the user turns "keep the phone screen on" off.
    phone.observe(None);
    let outcome = phone.set_keep_awake(false, &mut client, &mut journal, 1100);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Nothing);
    assert_eq!(adb.stay_on(), "2");
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.written_stayon, Some(2));

    // It comes back while it still refuses the change: the undo stays pending.
    adb.world().ignore_svc = true;
    phone.observe(Some(DeviceState::Device));
    configure(&mut phone, &mut client, &mut journal, 1200);
    assert_eq!(phone.stay_awake(), StayAwake::RestorePending);
    assert_eq!(adb.stay_on(), "2");

    // The next look at the phone puts the original back; the reverse rule stays.
    adb.world().ignore_svc = false;
    configure(&mut phone, &mut client, &mut journal, 1230);
    assert_eq!(phone.stay_awake(), StayAwake::NotRequested);
    assert_eq!(adb.stay_on(), "0");
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(entry.reverse_created);
    assert_eq!(entry.original_stayon, None);
    assert_eq!(entry.written_stayon, None);
    assert_eq!(adb.count_commands("svc power stayon false"), 2);
}

#[test]
fn a_value_left_by_an_earlier_session_is_put_back_when_the_option_is_off() {
    let adb = MockAdb::start();
    let dir = TempDir::new("left-earlier");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(options(true));
        configure(&mut phone, &mut client, &mut journal, 1000);
        // The PC is shut down with the phone already unplugged: nothing is restored.
    }
    assert_eq!(adb.stay_on(), "2");

    let mut journal = dir.journal(5000);
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 5000);
    assert_eq!(phone.state(), PhoneState::Configured);
    assert_eq!(phone.stay_awake(), StayAwake::NotRequested);
    assert_eq!(adb.stay_on(), "0");
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(entry.reverse_created);
    assert_eq!(entry.written_stayon, None);
    assert_eq!(dir.journal(5000).get(SERIAL), Some(entry));
}

// ---------------------------------------------------------------------------------------
// Keep the phone in landscape
// ---------------------------------------------------------------------------------------

#[test]
fn landscape_is_applied_journaled_and_restored() {
    let auto_changed = [("1", "0"), ("1", "2"), ("1", "1"), ("1", "3")];
    let auto_kept = [("0", "0"), ("0", "2")];
    for (auto, user) in auto_changed.into_iter().chain(auto_kept) {
        // A screen already in the other landscape is held there, not turned around.
        let held_at = if user == "3" { "3" } else { "1" };
        let case = format!("{auto}/{user}");
        let adb = MockAdb::start();
        let dir = TempDir::new("landscape");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_rotation(auto, user);

        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.state(), PhoneState::Configured, "{case}");
        assert_eq!(phone.landscape(), Landscape::Applied, "{case}");
        assert_eq!(phone.stay_awake(), StayAwake::NotRequested, "{case}");
        assert_eq!(adb.rotation(), rotation("0", held_at), "{case}");

        // The file on disk says exactly what was changed: only a value that differed.
        let stored = dir.journal(1000);
        let entry = stored.get(SERIAL).expect("journaled");
        let auto_change = (auto != "0").then_some((1, 0));
        assert_eq!(entry.rotation(RotationSetting::Auto), auto_change, "{case}");
        let user_before: u8 = user.parse().expect("a digit");
        let user_change = (user != held_at).then_some((user_before, 1));
        assert_eq!(entry.rotation(RotationSetting::User), user_change, "{case}");
        assert_eq!(entry.written_stayon, None, "{case}");

        let outcome = phone.restore(&mut client, &mut journal);
        assert_eq!(outcome, RestoreOutcome::Restored, "{case}");
        assert_eq!(adb.rotation(), rotation(auto, user), "{case}");
        assert_eq!(phone.landscape(), Landscape::NotRequested, "{case}");
        assert_eq!(adb.rule_count(), 0, "{case}");
        assert!(journal.is_empty(), "{case}");
        assert!(dir.journal(1000).is_empty(), "{case}");
        // Stay awake was never read or written.
        assert_eq!(adb.count_commands("settings get global"), 0, "{case}");
        assert_eq!(adb.count_commands("svc"), 0, "{case}");
    }
}

#[test]
fn the_exact_rotation_commands_are_sent() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-commands");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    let applied = [
        "settings get system user_rotation",
        "settings get system accelerometer_rotation",
        "settings put system user_rotation 1",
        "settings get system user_rotation",
        "settings put system accelerometer_rotation 0",
        "settings get system accelerometer_rotation",
    ];
    assert_eq!(adb.world().commands(), applied);

    phone.restore(&mut client, &mut journal);
    // Auto-rotate goes back first: a restore cut in the middle leaves the phone turning by
    // itself, never held upright with auto-rotate off.
    let restored = [
        "settings get system accelerometer_rotation",
        "settings put system accelerometer_rotation 1",
        "settings get system accelerometer_rotation",
        "settings get system user_rotation",
        "settings put system user_rotation 0",
        "settings get system user_rotation",
    ];
    assert_eq!(adb.world().commands()[applied.len()..], restored);
}

#[test]
fn a_phone_already_held_in_landscape_is_never_touched() {
    // Either landscape: one quarter turn, or the other side (three quarter turns).
    for user in ["1", "3"] {
        let adb = MockAdb::start();
        let dir = TempDir::new("landscape-already");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_rotation("0", user);

        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.landscape(), Landscape::AlreadyOn, "{user}");
        let entry = journal.get(SERIAL).expect("journaled");
        assert!(!entry.has_rotation(), "{user}");
        assert!(entry.reverse_created, "{user}");

        let outcome = phone.restore(&mut client, &mut journal);
        assert_eq!(outcome, RestoreOutcome::Restored, "{user}");
        assert_eq!(adb.rotation(), rotation("0", user), "{user}");
        assert_eq!(adb.count_commands("settings put"), 0, "{user}");
    }
}

#[test]
fn a_user_who_turns_the_phone_to_the_other_landscape_keeps_it() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-other-side");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.rotation(), landscape());

    // While the option is on, the user picks the other side: Pulso does not turn it back,
    // and that value is theirs from now on.
    adb.set_rotation("0", "3");
    configure(&mut phone, &mut client, &mut journal, 1030);
    assert_eq!(phone.landscape(), Landscape::Applied);
    assert_eq!(adb.rotation(), rotation("0", "3"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.rotation(RotationSetting::User), None);
    assert_eq!(entry.rotation(RotationSetting::Auto), Some((1, 0)));
    assert_eq!(adb.count_commands("settings put system user_rotation"), 1);

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.rotation(), rotation("1", "3"));
}

#[test]
fn a_restore_cut_in_the_middle_leaves_auto_rotate_on() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-half-restore");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);

    // The phone takes auto-rotate back and refuses the other value.
    adb.world().ignore_only = Some(USER_ROTATION);
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::RotationStuck);
    assert_eq!(adb.rotation(), rotation("1", "1"));
    let entry = journal.get(SERIAL).expect("still journaled");
    assert_eq!(entry.rotation(RotationSetting::Auto), None);
    assert_eq!(entry.rotation(RotationSetting::User), Some((0, 1)));

    adb.world().ignore_only = None;
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(journal.is_empty());
}

#[test]
fn landscape_off_reads_and_writes_no_rotation() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-off");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(true));
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.landscape(), Landscape::NotRequested);
    assert_eq!(adb.count_commands("settings get system"), 0);
    assert_eq!(adb.count_commands("settings put system"), 0);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(!entry.has_rotation());
    // The stored file has no rotation field at all.
    let text = std::fs::read_to_string(dir.journal_path()).expect("read");
    assert!(!text.contains("rotation"), "{text}");
}

#[test]
fn an_unreadable_rotation_is_left_alone() {
    let unreadable = [
        ("null", "0"),
        ("1", "null"),
        ("1", "4"),
        ("2", "0"),
        ("1", ""),
    ];
    for (auto, user) in unreadable {
        let case = format!("{auto}/{user}");
        let adb = MockAdb::start();
        let dir = TempDir::new("landscape-unreadable");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.set_rotation(auto, user);

        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.state(), PhoneState::Configured, "{case}");
        assert_eq!(phone.landscape(), Landscape::Unavailable, "{case}");
        // Nothing is written, not even the value that could be read.
        assert_eq!(adb.rotation(), rotation(auto, user), "{case}");
        assert_eq!(adb.count_commands("settings put"), 0, "{case}");
        let entry = journal.get(SERIAL).expect("journaled");
        assert!(!entry.has_rotation(), "{case}");
    }
}

#[test]
fn a_missing_exit_status_leaves_the_rotation_alone() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-marker");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().drop_marker = true;

    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.landscape(), Landscape::Unavailable);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert_eq!(adb.count_commands("settings put"), 0);
}

#[test]
fn a_phone_that_refuses_the_rotation_leaves_nothing_to_undo() {
    for refuse in [true, false] {
        let adb = MockAdb::start();
        let dir = TempDir::new("landscape-refused");
        let mut journal = dir.journal(1000);
        let mut client = adb.client();
        adb.world().refuse_rotation = refuse;
        adb.world().ignore_rotation = !refuse;

        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.state(), PhoneState::Configured, "{refuse}");
        assert_eq!(phone.landscape(), Landscape::Unavailable, "{refuse}");
        assert_eq!(adb.rotation(), rotation("1", "0"), "{refuse}");
        let entry = journal.get(SERIAL).expect("journaled");
        assert!(!entry.has_rotation(), "{refuse}");
        assert_eq!(dir.journal(1000).get(SERIAL), Some(entry), "{refuse}");
    }
}

#[test]
fn auto_rotate_stays_on_when_the_phone_does_not_take_the_landscape() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-half");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().ignore_only = Some(USER_ROTATION);

    // Holding the screen upright with auto-rotate off would be worse than doing nothing.
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.landscape(), Landscape::Unavailable);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert_eq!(adb.count_commands("settings put system user_rotation"), 1);
    assert_eq!(
        adb.count_commands("settings put system accelerometer_rotation"),
        0
    );
    assert!(!journal.get(SERIAL).expect("journaled").has_rotation());
}

#[test]
fn a_phone_that_keeps_auto_rotate_on_is_reported_and_restored() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-auto-kept");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().ignore_only = Some(AUTO_ROTATION);

    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(phone.landscape(), Landscape::Unavailable);
    assert_eq!(adb.rotation(), rotation("1", "1"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.rotation(RotationSetting::User), Some((0, 1)));
    assert_eq!(entry.rotation(RotationSetting::Auto), None);

    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(journal.is_empty());
}

/// A backend that looks at the journal file every time a rotation value is written.
struct JournalWatcher {
    inner: WireClient,
    journal: PathBuf,
    /// For each `settings put system`: what the file said about that setting just before.
    seen: Vec<(String, Option<(u8, u8)>)>,
}

impl AdbBackend for JournalWatcher {
    fn server_version(&mut self) -> Result<u32, AdbError> {
        self.inner.server_version()
    }

    fn devices(&mut self) -> Result<Vec<DeviceInfo>, AdbError> {
        self.inner.devices()
    }

    fn track_devices(&mut self, on_change: DeviceListCallback<'_>) -> Result<(), AdbError> {
        self.inner.track_devices(on_change)
    }

    fn reverse_list(&mut self, serial: &str) -> Result<Vec<ReverseRule>, AdbError> {
        self.inner.reverse_list(serial)
    }

    fn reverse_add(&mut self, serial: &str, port: u16) -> Result<(), AdbError> {
        self.inner.reverse_add(serial, port)
    }

    fn reverse_remove(&mut self, serial: &str, port: u16) -> Result<(), AdbError> {
        self.inner.reverse_remove(serial, port)
    }

    fn shell(&mut self, serial: &str, command: &str) -> Result<ShellOutput, AdbError> {
        let body = command.strip_suffix(RC_SUFFIX).unwrap_or(command);
        let words: Vec<&str> = body.split(' ').collect();
        if let ["settings", "put", "system", name, _] = words.as_slice() {
            let setting = match *name {
                AUTO_ROTATION => RotationSetting::Auto,
                _ => RotationSetting::User,
            };
            let on_disk = Journal::load(&self.journal, 1000);
            let change = on_disk.get(serial).and_then(|e| e.rotation(setting));
            self.seen.push(((*name).to_owned(), change));
        }
        self.inner.shell(serial, command)
    }

    fn kill_server(&mut self) -> Result<(), AdbError> {
        self.inner.kill_server()
    }
}

#[test]
fn a_rotation_change_is_journaled_before_it_is_applied() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-before");
    let mut journal = dir.journal(1000);
    let mut watcher = JournalWatcher {
        inner: adb.client(),
        journal: dir.journal_path(),
        seen: Vec::new(),
    };
    adb.set_rotation("1", "2");

    let mut phone = ready_phone(landscape_options());
    let result = phone.configure(&mut watcher, &mut journal, 1000);
    result.expect("configure");
    assert_eq!(adb.rotation(), landscape());
    let expected = [
        (USER_ROTATION.to_owned(), Some((2, 1))),
        (AUTO_ROTATION.to_owned(), Some((1, 0))),
    ];
    assert_eq!(watcher.seen, expected);
}

#[test]
fn a_rotation_the_user_changed_is_not_restored() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-changed");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.rotation(), landscape());

    // The user turns auto-rotate on again by hand: that value is theirs now. The other
    // one still holds what Pulso wrote and is put back.
    adb.set_rotation("1", "1");
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert_eq!(
        adb.count_commands("settings put system accelerometer_rotation"),
        1
    );
    assert!(journal.is_empty());

    // The other way round: the user picks another rotation and leaves auto-rotate off.
    configure(&mut phone, &mut client, &mut journal, 2000);
    assert_eq!(adb.rotation(), landscape());
    adb.set_rotation("0", "3");
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "3"));
    assert!(journal.is_empty());
}

#[test]
fn a_rotation_changed_while_in_use_becomes_the_new_original() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-reapplied");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);

    // The user turns the phone upside down in its settings while the option is on: the
    // next look holds it in landscape again and remembers the user's value.
    adb.set_rotation("0", "2");
    configure(&mut phone, &mut client, &mut journal, 1030);
    assert_eq!(phone.landscape(), Landscape::Applied);
    assert_eq!(adb.rotation(), landscape());
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.rotation(RotationSetting::User), Some((2, 1)));
    assert_eq!(entry.rotation(RotationSetting::Auto), Some((1, 0)));

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.rotation(), rotation("1", "2"));
}

#[test]
fn using_the_phone_again_keeps_the_journaled_rotation() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-again");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        // The process dies here: nothing is restored.
    }
    assert_eq!(adb.rotation(), landscape());

    let mut journal = dir.journal(2000);
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 2000);
    assert_eq!(phone.landscape(), Landscape::Applied);
    let entry = journal.get(SERIAL).expect("journaled");
    assert_eq!(entry.rotation(RotationSetting::Auto), Some((1, 0)));
    assert_eq!(entry.rotation(RotationSetting::User), Some((0, 1)));
    assert_eq!(adb.count_commands("settings put system"), 2);

    phone.restore(&mut client, &mut journal);
    assert_eq!(adb.rotation(), rotation("1", "0"));
}

#[test]
fn a_killed_pulso_restores_the_rotation_after_the_restart() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-restart");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut both = landscape_options();
        both.keep_awake = true;
        let mut phone = ready_phone(both);
        configure(&mut phone, &mut client, &mut journal, 1000);
        assert_eq!(phone.stay_awake(), StayAwake::Applied);
        assert_eq!(phone.landscape(), Landscape::Applied);
    }
    assert_eq!(adb.rotation(), landscape());
    assert_eq!(adb.stay_on(), "2");

    // After the restart the phone is not connected yet: the entry waits.
    let mut journal = dir.journal(5000);
    let outcomes = restore_all(&mut client, &mut journal, &[]);
    assert_eq!(outcomes, [(SERIAL.to_owned(), RestoreOutcome::Pending)]);
    assert!(journal.get(SERIAL).expect("journaled").has_rotation());

    // It is back: everything is undone from the journal alone.
    let outcomes = restore_all(&mut client, &mut journal, &[ready_device()]);
    assert_eq!(outcomes, [(SERIAL.to_owned(), RestoreOutcome::Restored)]);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(adb.rule_count(), 0);
    assert!(dir.journal(5000).is_empty());
}

#[test]
fn an_unreachable_phone_keeps_its_rotation_pending() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-pending");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);

    // The cable is pulled between the device event and the restore.
    adb.world().devices = String::new();
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::Pending);
    let entry = journal.get(SERIAL).expect("still journaled");
    assert_eq!(entry.rotation(RotationSetting::Auto), Some((1, 0)));
    assert_eq!(entry.rotation(RotationSetting::User), Some((0, 1)));
    assert_eq!(adb.rotation(), landscape());

    adb.world().devices = PHONE_LINE.to_owned();
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(journal.is_empty());
}

#[test]
fn a_phone_that_refuses_the_rotation_restore_is_reported() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-stuck");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);

    adb.world().ignore_rotation = true;
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::RotationStuck);
    assert_eq!(adb.rule_count(), 0);
    assert_eq!(adb.rotation(), landscape());
    let entry = journal.get(SERIAL).expect("still journaled");
    assert!(!entry.reverse_created);
    assert_eq!(entry.rotation(RotationSetting::Auto), Some((1, 0)));
    assert_eq!(entry.rotation(RotationSetting::User), Some((0, 1)));

    // The next attempt succeeds and clears the entry.
    adb.world().ignore_rotation = false;
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(journal.is_empty());
}

#[test]
fn a_stuck_stay_awake_is_reported_before_a_stuck_rotation() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-both-stuck");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut both = landscape_options();
    both.keep_awake = true;
    let mut phone = ready_phone(both);
    configure(&mut phone, &mut client, &mut journal, 1000);

    adb.world().ignore_svc = true;
    adb.world().ignore_rotation = true;
    let outcome = phone.restore(&mut client, &mut journal);
    assert_eq!(outcome, RestoreOutcome::StayAwakeStuck);
    let entry = journal.get(SERIAL).expect("still journaled");
    assert_eq!(entry.written_stayon, Some(2));
    assert!(entry.has_rotation());

    // Stay awake goes back, the rotation does not: now the rotation is what is reported.
    adb.world().ignore_svc = false;
    let outcome = restore_entry(&mut client, &mut journal, SERIAL);
    assert_eq!(outcome, RestoreOutcome::RotationStuck);
    assert_eq!(adb.stay_on(), "0");
    let entry = journal.get(SERIAL).expect("still journaled");
    assert_eq!(entry.written_stayon, None);
    assert!(entry.has_rotation());
}

#[test]
fn turning_landscape_off_restores_only_the_rotation() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-toggle");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut both = landscape_options();
    both.keep_awake = true;
    let mut phone = ready_phone(both);
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.rotation(), landscape());
    assert_eq!(adb.stay_on(), "2");

    let outcome = phone.set_keep_landscape(false, &mut client, &mut journal, 1100);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Restored);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert_eq!(phone.landscape(), Landscape::NotRequested);
    // Stay awake and the reverse rule are still Pulso's.
    assert_eq!(adb.stay_on(), "2");
    assert_eq!(phone.stay_awake(), StayAwake::Applied);
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(!entry.has_rotation());
    assert_eq!(entry.written_stayon, Some(2));

    let outcome = phone.set_keep_landscape(true, &mut client, &mut journal, 1200);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Nothing);
    assert_eq!(phone.landscape(), Landscape::Applied);
    assert_eq!(adb.rotation(), landscape());

    // The other switch leaves the rotation alone.
    let outcome = phone.set_keep_awake(false, &mut client, &mut journal, 1300);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Restored);
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(adb.rotation(), landscape());
    assert!(journal.get(SERIAL).expect("journaled").has_rotation());
}

#[test]
fn a_rotation_left_on_the_phone_is_put_back_once_the_option_is_off() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-left");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(landscape_options());
    configure(&mut phone, &mut client, &mut journal, 1000);
    assert_eq!(adb.rotation(), landscape());

    // The phone is unplugged, then the user turns "keep the phone in landscape" off.
    phone.observe(None);
    let outcome = phone.set_keep_landscape(false, &mut client, &mut journal, 1100);
    assert_eq!(outcome.expect("toggle"), RestoreOutcome::Nothing);
    assert_eq!(adb.rotation(), landscape());
    assert!(journal.get(SERIAL).expect("journaled").has_rotation());

    // It comes back while it still refuses the change: the undo stays pending.
    adb.world().ignore_rotation = true;
    phone.observe(Some(DeviceState::Device));
    configure(&mut phone, &mut client, &mut journal, 1200);
    assert_eq!(phone.landscape(), Landscape::RestorePending);
    assert_eq!(adb.rotation(), landscape());

    // The next look at the phone puts the originals back; the reverse rule stays.
    adb.world().ignore_rotation = false;
    configure(&mut phone, &mut client, &mut journal, 1230);
    assert_eq!(phone.landscape(), Landscape::NotRequested);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(entry.reverse_created);
    assert!(!entry.has_rotation());
}

#[test]
fn a_rotation_left_by_an_earlier_session_is_put_back_when_the_option_is_off() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-left-earlier");
    let mut client = adb.client();
    {
        let mut journal = dir.journal(1000);
        let mut phone = ready_phone(landscape_options());
        configure(&mut phone, &mut client, &mut journal, 1000);
        // The PC is shut down with the phone already unplugged: nothing is restored.
    }
    assert_eq!(adb.rotation(), landscape());

    let mut journal = dir.journal(5000);
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 5000);
    assert_eq!(phone.state(), PhoneState::Configured);
    assert_eq!(phone.landscape(), Landscape::NotRequested);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(adb.has_rule("tcp:8080", "tcp:8080"));
    let entry = journal.get(SERIAL).expect("journaled");
    assert!(entry.reverse_created);
    assert!(!entry.has_rotation());
    assert_eq!(dir.journal(5000).get(SERIAL), Some(entry));
}

#[test]
fn an_entry_from_before_the_rotation_fields_is_restored_as_before() {
    let adb = MockAdb::start();
    let dir = TempDir::new("landscape-old-entry");
    let mut client = adb.client();
    adb.set_stay_on("2");
    adb.world().add_rule("tcp:8080", "tcp:8080");
    let old = r#"{"version":1,"phones":{"a1b2c3d4":{"port":8080,"reverse_created":true,
        "original_stayon":0,"written_stayon":2,"applied_at":1000}}}"#;
    journal::write_atomic(&dir.journal_path(), old.as_bytes()).expect("write");

    let mut journal = dir.journal(2000);
    let outcomes = restore_all(&mut client, &mut journal, &[ready_device()]);
    assert_eq!(outcomes, [(SERIAL.to_owned(), RestoreOutcome::Restored)]);
    assert_eq!(adb.stay_on(), "0");
    assert_eq!(adb.rule_count(), 0);
    // No rotation was journaled, so none is read or written.
    assert_eq!(adb.count_commands("settings get system"), 0);
    assert_eq!(adb.count_commands("settings put system"), 0);
    assert_eq!(adb.rotation(), rotation("1", "0"));
    assert!(dir.journal(2000).is_empty());
}

#[test]
fn only_phones_in_the_journal_are_touched() {
    let adb = MockAdb::start();
    let dir = TempDir::new("untouched");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.set_stay_on("2");
    adb.world().add_rule("tcp:8080", "tcp:8080");

    let outcomes = restore_all(&mut client, &mut journal, &[ready_device()]);
    assert!(outcomes.is_empty());
    assert!(adb.world().requests.is_empty());

    // An entry written by hand for a phone that is not ready is not acted on either.
    let mut entry = JournalEntry::new(PORT, 1000);
    entry.reverse_created = true;
    journal.set("other-phone", entry).expect("write");
    let outcomes = restore_all(&mut client, &mut journal, &[ready_device()]);
    let expected = [("other-phone".to_owned(), RestoreOutcome::Pending)];
    assert_eq!(outcomes, expected);
    assert!(adb.world().requests.is_empty());
}

#[test]
fn steps_need_their_state() {
    let adb = MockAdb::start();
    let dir = TempDir::new("order");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = Phone::new(SERIAL, options(true)).expect("valid");

    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::NotReady)));
    phone.observe(Some(DeviceState::Unauthorized));
    let result = phone.configure(&mut client, &mut journal, 1000);
    assert!(matches!(result, Err(PhoneError::NotReady)));
    phone.observe(Some(DeviceState::Device));
    assert!(matches!(phone.show(&mut client), Err(PhoneError::NotReady)));
    assert!(adb.world().requests.is_empty());
}

const INTENT: &str = "am start -a android.intent.action.VIEW -d http://localhost:8080";

/// Configures a phone on a mock with the given enabled packages and opens the page.
fn open_page(packages: &[&str], browser: Option<&str>) -> (MockAdb, Phone, bool) {
    let adb = MockAdb::start();
    let dir = TempDir::new("show");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().packages = packages.iter().map(|p| String::from(*p)).collect();

    let mut wanted = options(false);
    wanted.browser = browser.map(str::to_owned);
    let mut phone = ready_phone(wanted);
    configure(&mut phone, &mut client, &mut journal, 1000);
    let opened = phone.show(&mut client).is_ok();
    (adb, phone, opened)
}

#[test]
fn the_page_opens_in_chrome_when_it_is_enabled() {
    let (adb, phone, opened) = open_page(&["org.mozilla.firefox", "com.android.chrome"], None);
    assert!(opened);
    assert_eq!(phone.state(), PhoneState::Showing);
    let expected = format!("{INTENT} -p com.android.chrome");
    assert_eq!(adb.last_am_start(), expected);
    assert_eq!(adb.count_commands("input keyevent KEYCODE_WAKEUP"), 1);
}

#[test]
fn a_disabled_chrome_falls_back_to_the_next_known_browser() {
    let (adb, _phone, opened) = open_page(&["com.example.app", "org.mozilla.firefox"], None);
    assert!(opened);
    let expected = format!("{INTENT} -p org.mozilla.firefox");
    assert_eq!(adb.last_am_start(), expected);
}

#[test]
fn the_configured_browser_is_used_when_enabled() {
    let packages = ["com.android.chrome", "org.example.browser"];
    let (adb, _phone, opened) = open_page(&packages, Some("org.example.browser"));
    assert!(opened);
    let expected = format!("{INTENT} -p org.example.browser");
    assert_eq!(adb.last_am_start(), expected);

    let (adb, _phone, opened) = open_page(&packages, Some("org.missing.browser"));
    assert!(opened);
    let expected = format!("{INTENT} -p com.android.chrome");
    assert_eq!(adb.last_am_start(), expected);
}

#[test]
fn without_a_known_browser_android_chooses() {
    let (adb, phone, opened) = open_page(&["com.example.app"], None);
    assert!(opened);
    assert_eq!(phone.state(), PhoneState::Showing);
    assert_eq!(adb.last_am_start(), INTENT);
}

#[test]
fn a_failing_package_list_means_no_package() {
    let adb = MockAdb::start();
    let dir = TempDir::new("pm");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().pm_fails = true;
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    phone.show(&mut client).expect("show");
    assert_eq!(adb.last_am_start(), INTENT);
}

#[test]
fn an_error_line_from_am_start_is_a_failure() {
    let adb = MockAdb::start();
    let dir = TempDir::new("am");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    adb.world().am_error = true;
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    let result = phone.show(&mut client);
    assert!(matches!(result, Err(PhoneError::PageNotOpened)));
    assert_eq!(phone.state(), PhoneState::Configured);

    // "Show on phone" tries again and succeeds.
    adb.world().am_error = false;
    phone.show(&mut client).expect("show");
    assert_eq!(phone.state(), PhoneState::Showing);
    assert_eq!(adb.count_commands("am start"), 2);
}

#[test]
fn a_missing_marker_on_am_start_is_a_failure() {
    let adb = MockAdb::start();
    let dir = TempDir::new("marker");
    let mut journal = dir.journal(1000);
    let mut client = adb.client();
    let mut phone = ready_phone(options(false));
    configure(&mut phone, &mut client, &mut journal, 1000);
    adb.world().drop_marker = true;
    let result = phone.show(&mut client);
    assert!(matches!(result, Err(PhoneError::PageNotOpened)));
}

// ---------------------------------------------------------------------------------------
// Server lifecycle and ownership (plan 5.3)
// ---------------------------------------------------------------------------------------

/// Pulso's platform-tools directory with an adb file in it, and a foreign adb elsewhere.
struct Tools {
    dir: TempDir,
}

impl Tools {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let ours = dir.path.join("platform-tools").join("37.0.3");
        std::fs::create_dir_all(&ours).expect("create");
        std::fs::write(ours.join("adb"), b"not a real binary").expect("write");
        let foreign = dir.path.join("android-sdk");
        std::fs::create_dir_all(&foreign).expect("create");
        std::fs::write(foreign.join("adb"), b"not a real binary").expect("write");
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.path.join("platform-tools")
    }

    fn our_adb(&self) -> PathBuf {
        self.root().join("37.0.3").join("adb")
    }

    fn foreign_adb(&self) -> PathBuf {
        self.dir.path.join("android-sdk").join("adb")
    }
}

fn process(path: PathBuf) -> FakeOwner {
    FakeOwner(PortOwner::Process {
        pid: 4242,
        path: Some(path),
    })
}

#[test]
fn a_healthy_foreign_server_is_used_and_nothing_is_spawned() {
    let adb = MockAdb::start();
    let tools = Tools::new("foreign");
    let owner = process(tools.foreign_adb());
    let manager = ServerManager::new(adb.port(), &tools.root(), &owner, &PinOnly);
    assert!(!manager.is_ours());
    assert_eq!(manager.ensure(None).expect("usable"), 41);
    assert!(!manager.stop_if_ours().expect("no error"));
    assert!(!adb.world().killed);
    assert!(server::is_listening(adb.port()));
}

#[test]
fn an_old_or_broken_foreign_server_is_a_conflict_and_is_never_killed() {
    let tools = Tools::new("conflict");
    for mode in [Mode::Adb, Mode::Garbage] {
        let adb = MockAdb::start();
        adb.world().mode = mode;
        adb.world().version = "0010".to_owned();
        let owner = process(tools.foreign_adb());
        let manager = ServerManager::new(adb.port(), &tools.root(), &owner, &PinOnly);
        let result = manager.ensure(Some(&tools.our_adb()));
        let shown = format!("{result:?}");
        let Err(ServerError::Conflict { owner: found }) = result else {
            panic!("a foreign server must be a conflict: {shown}");
        };
        assert_eq!(found, process(tools.foreign_adb()).0);
        assert!(!adb.world().killed);
        assert!(!adb.was_asked("host:kill"));
        assert!(server::is_listening(adb.port()));
    }
}

#[test]
fn an_unknown_owner_is_never_ours() {
    let tools = Tools::new("unknown");
    for owner in [PortOwner::Unknown, PortOwner::Nobody] {
        let adb = MockAdb::start();
        let owner = FakeOwner(owner);
        let manager = ServerManager::new(adb.port(), &tools.root(), &owner, &PinOnly);
        assert!(!manager.is_ours());
        assert!(!manager.stop_if_ours().expect("no error"));
        assert!(!adb.world().killed);
    }
    let adb = MockAdb::start();
    let no_path = FakeOwner(PortOwner::Process {
        pid: 4242,
        path: None,
    });
    let manager = ServerManager::new(adb.port(), &tools.root(), &no_path, &PinOnly);
    assert!(!manager.is_ours());
}

#[test]
fn our_server_is_recognised_by_path_and_stopped_even_after_a_restart() {
    let adb = MockAdb::start();
    let tools = Tools::new("ours");
    let owner = process(tools.our_adb());
    // A new manager knows nothing about who started the server: only the path counts,
    // so the adb left behind by a killed Pulso is still stopped on Quit.
    let manager = ServerManager::new(adb.port(), &tools.root(), &owner, &PinOnly);
    assert!(manager.is_ours());
    assert_eq!(manager.ensure(None).expect("usable"), 41);
    assert!(manager.stop_if_ours().expect("stopped"));
    assert!(adb.world().killed);
    assert!(!server::is_listening(adb.port()));
    assert!(!manager.stop_if_ours().expect("nothing left"));
}

#[test]
fn our_own_stale_server_is_replaced() {
    let adb = MockAdb::start();
    adb.world().version = "0010".to_owned();
    let tools = Tools::new("stale");
    let owner = process(tools.our_adb());
    let manager = ServerManager::new(adb.port(), &tools.root(), &owner, &PinOnly);
    // It is stopped; with no binary to start, that is where it ends.
    let result = manager.ensure(None);
    assert!(matches!(result, Err(ServerError::NoBinary)), "{result:?}");
    assert!(adb.world().killed);
    assert!(!server::is_listening(adb.port()));
}

#[test]
fn nothing_is_started_without_a_usable_binary() {
    let tools = Tools::new("nobinary");
    let owner = FakeOwner(PortOwner::Nobody);
    let port = CLOSED_PORT;
    let manager = ServerManager::new(port, &tools.root(), &owner, &PinOnly);
    assert_eq!(manager.port(), port);

    let result = manager.ensure(None);
    assert!(matches!(result, Err(ServerError::NoBinary)), "{result:?}");
    let result = manager.ensure(Some(&tools.root().join("missing").join("adb")));
    assert!(matches!(result, Err(ServerError::NoBinary)), "{result:?}");
    let result = manager.ensure(Some(Path::new("adb")));
    assert!(matches!(result, Err(ServerError::NoBinary)), "{result:?}");

    let refusing = ServerManager::new(port, &tools.root(), &owner, &RefuseAll);
    let result = refusing.ensure(Some(&tools.our_adb()));
    assert!(matches!(result, Err(ServerError::Untrusted)), "{result:?}");
}

#[cfg(windows)]
#[test]
fn a_file_that_is_not_a_program_does_not_start() {
    let tools = Tools::new("notaprogram");
    let owner = FakeOwner(PortOwner::Nobody);
    let manager = ServerManager::new(CLOSED_PORT, &tools.root(), &owner, &PinOnly);
    let result = manager.ensure(Some(&tools.our_adb()));
    assert!(matches!(result, Err(ServerError::Spawn(_))), "{result:?}");
}

/// The start path with a stand-in for adb. One test, so that no other thread of this test
/// binary starts a process while the script file is still open for writing.
#[cfg(unix)]
#[test]
fn start_server_is_run_and_its_result_is_judged() {
    use std::os::unix::fs::PermissionsExt;

    let tools = Tools::new("spawn");
    let owner = FakeOwner(PortOwner::Nobody);
    let manager = ServerManager::new(CLOSED_PORT, &tools.root(), &owner, &PinOnly);
    let script = tools.root().join("37.0.3").join("fake-adb");
    let marker = tools.root().join("started.txt");

    // A file that is not a program does not start.
    let result = manager.ensure(Some(&tools.our_adb()));
    assert!(matches!(result, Err(ServerError::Spawn(_))), "{result:?}");

    // Exit status 0, but no server appears: the start is not believed.
    let body = "#!/bin/sh\necho \"$1 $ANDROID_ADB_SERVER_PORT\" > ../started.txt\nexit 0\n";
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let result = manager.ensure(Some(&script));
    assert!(matches!(result, Err(ServerError::Adb(_))), "{result:?}");
    let started = std::fs::read_to_string(marker).expect("the script ran");
    assert_eq!(started.trim(), format!("start-server {}", manager.port()));

    // A failing start is reported as such.
    std::fs::write(&script, "#!/bin/sh\nexit 3\n").expect("write");
    let result = manager.ensure(Some(&script));
    assert!(matches!(result, Err(ServerError::StartFailed)));
}

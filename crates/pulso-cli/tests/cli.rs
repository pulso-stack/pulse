//! `pulso-headless` end to end: the real binary is started with `--fake-metrics` on a free
//! port and checked with its own `--check-contract`, the way the `contract` job does it.

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::ai;
use pulso_core::http::client::{self, LoopbackUrl};
use pulso_core::http::listen;

const BIN: &str = env!("CARGO_BIN_EXE_pulso-headless");

/// How often `Server::start` tries a new port.
const START_ATTEMPTS: usize = 5;

/// How long one started server may take until it accepts connections.
const START_WAIT: Duration = Duration::from_secs(30);

/// A running `pulso-headless --fake-metrics`; stopped when dropped.
struct Server {
    child: Child,
    port: u16,
}

impl Server {
    /// Starts the server on a port that was free a moment ago and waits until it accepts
    /// connections. Another test may take the port before the server binds it; the server
    /// then exits, and a new port is tried.
    fn start() -> Self {
        Self::start_with(&[])
    }

    /// `start` with more arguments.
    fn start_with(extra: &[&str]) -> Self {
        for _ in 0..START_ATTEMPTS {
            let port = listen::bind_ephemeral().expect("free port").port();
            let port_text = port.to_string();
            let mut command = Command::new(BIN);
            command.args(["--fake-metrics", "--port", port_text.as_str()]);
            command.args(extra);
            command.stdout(Stdio::null());
            let child = command.spawn().expect("start pulso-headless");
            let mut server = Self { child, port };
            if server.is_serving() {
                return server;
            }
        }
        panic!("pulso-headless did not start on a free port");
    }

    /// True once the port accepts connections while the process is still running; false
    /// when the process has ended (dropping `self` then cleans up).
    fn is_serving(&mut self) -> bool {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let give_up = Instant::now() + START_WAIT;
        while Instant::now() < give_up {
            if self.has_ended() {
                return false;
            }
            if TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok() {
                // The answer may come from another program that took the port: in that
                // case this server is about to give up, so look once more a little later.
                thread::sleep(Duration::from_millis(500));
                return !self.has_ended();
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn has_ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run(args: &[&str]) -> Output {
    let mut command = Command::new(BIN);
    command.args(args);
    command.output().expect("run pulso-headless")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_fake_server_keeps_both_contract_levels() {
    let server = Server::start();
    let url = server.url();
    let compat = run(&["--check-contract", url.as_str()]);
    assert!(compat.status.success(), "{}", text(&compat.stderr));
    let printed = text(&compat.stdout);
    assert!(printed.contains("\"host\":\"FAKE-PC\""), "{printed}");
    assert!(printed.contains("contract kept (V0Compat)"), "{printed}");

    let stats_url = format!("{url}/api/stats");
    let strict = run(&["--check-contract", stats_url.as_str(), "--strict"]);
    assert!(strict.status.success(), "{}", text(&strict.stderr));
    assert!(text(&strict.stdout).contains("contract kept (Strict)"));
}

#[test]
fn a_second_server_on_the_same_port_fails_and_says_why() {
    let server = Server::start();
    // Wait until the first one is really serving.
    let url = server.url();
    let ready = run(&["--check-contract", url.as_str()]);
    assert!(ready.status.success(), "{}", text(&ready.stderr));
    let port = server.port.to_string();
    let second = run(&["--fake-metrics", "--port", port.as_str()]);
    assert_eq!(second.status.code(), Some(1));
    let message = text(&second.stderr);
    let says_why = message.contains("is in use by another program");
    assert!(says_why, "{message}");
}

#[test]
fn the_page_hash_is_printed_alone() {
    let output = run(&["--print-page-hash"]);
    assert!(output.status.success());
    let printed = text(&output.stdout);
    let hash = printed.trim_end();
    assert_eq!(hash.len(), 64, "{printed}");
    let is_hex = |byte: u8| b"0123456789abcdef".contains(&byte);
    assert!(hash.bytes().all(is_hex));
}

#[test]
fn wrong_usage_exits_with_2_and_explains() {
    let cases: [&[&str]; 5] = [
        &["--bogus"],
        &["--port", "80"],
        &["--port"],
        &["--strict"],
        &["--serial", "a;reboot"],
    ];
    for args in cases {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let message = text(&output.stderr);
        assert!(message.starts_with("pulso-headless: "), "{message}");
        assert!(message.contains("--check-contract URL"), "{message}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn help_is_printed_on_standard_output() {
    let output = run(&["--help"]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("--fake-metrics"));
    assert!(output.stderr.is_empty());
}

#[test]
fn a_contract_check_outside_this_machine_is_refused() {
    let output = run(&["--check-contract", "http://example.com:8080"]);
    assert_eq!(output.status.code(), Some(1));
    let message = text(&output.stderr);
    let says_why = message.contains("only localhost addresses are allowed");
    assert!(says_why, "{message}");
    assert!(output.stdout.is_empty());
}

/// The `/api/stats` body of `server`.
fn stats_of(server: &Server) -> String {
    let url = LoopbackUrl::parse(&format!("{}/api/stats", server.url())).expect("url");
    let response = client::get(&url, Duration::from_secs(3)).expect("GET /api/stats");
    text(&response.body)
}

/// Polls `/api/stats` until `wanted` holds; returns how long that took (or `None`).
fn time_until(server: &Server, limit: Duration, wanted: impl Fn(&str) -> bool) -> Option<Duration> {
    let started = Instant::now();
    while started.elapsed() < limit {
        if wanted(&stats_of(server)) {
            return Some(started.elapsed());
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn a_hook_event_reaches_the_page_within_two_seconds() {
    let dir = std::env::temp_dir().join(format!("pulso-cli-ai-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_text = dir.to_string_lossy().into_owned();
    let server = Server::start_with(&["--ai-dir", dir_text.as_str()]);
    let ready = run(&["--check-contract", server.url().as_str()]);
    assert!(ready.status.success(), "{}", text(&ready.stderr));
    assert!(
        !stats_of(&server).contains("\"ai\""),
        "no agent, no section"
    );

    // Exactly what Claude Code hands `pulso --ai-hook` when it shows a permission prompt.
    let event = r#"{"session_id":"2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10","transcript_path":"/tmp/t.jsonl","cwd":"/work/secret","hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#;
    ai::hook::run(event.as_bytes(), &dir, ai::unix_now(), true);
    let waiting = "\"id\":\"2f3c1a9e\",\"state\":\"waiting\"";
    let took = time_until(&server, Duration::from_secs(5), |body| {
        body.contains(waiting)
    });
    let took = took.expect("the waiting state reached /api/stats");
    // The phone polls once a second, so the server must show it within about one tick.
    assert!(took < Duration::from_secs(2), "took {took:?}");
    let body = stats_of(&server);
    assert!(
        !body.contains("secret") && !body.contains("permission to use"),
        "{body}"
    );
    let strict = run(&["--check-contract", server.url().as_str(), "--strict"]);
    assert!(strict.status.success(), "{}", text(&strict.stderr));

    let answered = r#"{"session_id":"2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10","hook_event_name":"PostToolUse","tool_name":"Bash"}"#;
    ai::hook::run(answered.as_bytes(), &dir, ai::unix_now(), true);
    let working = "\"state\":\"working\"";
    let took = time_until(&server, Duration::from_secs(5), |body| {
        body.contains(working)
    });
    assert!(took.expect("working again") < Duration::from_secs(2));

    let end = r#"{"session_id":"2f3c1a9e-7b4d-4c3e-9a1f-0d2b6c8e4a10","hook_event_name":"SessionEnd","reason":"other"}"#;
    ai::hook::run(end.as_bytes(), &dir, ai::unix_now(), true);
    let gone = time_until(&server, Duration::from_secs(5), |body| {
        !body.contains("\"ai\"")
    });
    assert!(gone.expect("the section is gone") < Duration::from_secs(2));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn claude_usage_from_the_status_line_reaches_the_page() {
    let dir = std::env::temp_dir().join(format!("pulso-cli-ai-usage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_text = dir.to_string_lossy().into_owned();
    let server = Server::start_with(&["--ai-dir", dir_text.as_str()]);
    let ready = run(&["--check-contract", server.url().as_str()]);
    assert!(ready.status.success(), "{}", text(&ready.stderr));

    let now = ai::unix_now();
    let input = format!(
        r#"{{"cwd":"/work/secret","model":{{"display_name":"Opus"}},"cost":{{"total_cost_usd":3.21}},"rate_limits":{{"five_hour":{{"used_percentage":62,"resets_at":{}}},"seven_day":{{"used_percentage":41.5,"resets_at":{}}}}}}}"#,
        now + 3600,
        now + 86_400
    );
    let mut line = Vec::new();
    ai::statusline::run(input.as_bytes(), &mut line, &dir, now, false, true);
    assert_eq!(text(&line), "Opus · 5h 62% · week 42%\n");
    let shown = "\"usage\":[{\"tool\":\"claude\",\"model\":\"Opus\",\"fiveHour\":{\"used\":62.0";
    let took = time_until(&server, Duration::from_secs(5), |body| body.contains(shown));
    assert!(took.expect("the usage reached /api/stats") < Duration::from_secs(2));
    let body = stats_of(&server);
    assert!(!body.contains("secret") && !body.contains("3.21"), "{body}");
    let strict = run(&["--check-contract", server.url().as_str(), "--strict"]);
    assert!(strict.status.success(), "{}", text(&strict.stderr));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

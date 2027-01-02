//! Raw-socket suite for the localhost server (plan 6.2 and the security model of 3.6).
//!
//! Every test starts its own server on a port chosen by the OS and talks to it with plain
//! bytes over `TcpStream`, so nothing a client library would normalise is hidden: HEAD
//! bodies, the exact header set, Host / Origin / Sec-Fetch-Site rules, route matching on raw
//! paths, the size and time limits, the loopback-only binds and the port selection.
//! Tests that need `[::1]` say so and pass without it when the machine has no IPv6 loopback.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use pulso_core::http::listen;
use pulso_core::http::{self, ServerHandle, ServerOptions};
use pulso_core::publish::StatsCell;

const CLIENT_TIMEOUT: Duration = Duration::from_secs(10);

const FIXED_HEADERS: [&str; 8] = [
    "content-type",
    "content-length",
    "cache-control",
    "x-content-type-options",
    "referrer-policy",
    "cross-origin-resource-policy",
    "x-frame-options",
    "connection",
];

/// The page: the fixed set plus its `Content-Security-Policy` (on by default), before `connection`.
const PAGE_HEADERS: [&str; 9] = [
    "content-type",
    "content-length",
    "cache-control",
    "x-content-type-options",
    "referrer-policy",
    "cross-origin-resource-policy",
    "x-frame-options",
    "content-security-policy",
    "connection",
];

struct TestServer {
    port: u16,
    cell: StatsCell,
    handle: Option<ServerHandle>,
}

impl TestServer {
    fn start() -> Self {
        Self::start_with(ServerOptions::default())
    }

    fn start_with(options: ServerOptions) -> Self {
        let listeners = listen::bind_ephemeral().expect("bind the loopback addresses");
        let port = listeners.port();
        let cell = StatsCell::new();
        let handle = http::serve(listeners, cell.clone(), options).expect("start the server");
        Self {
            port,
            cell,
            handle: Some(handle),
        }
    }

    fn has_ipv6(&self) -> bool {
        self.handle.as_ref().is_some_and(ServerHandle::has_ipv6)
    }

    /// A GET for `target` with the right Host header and the given extra header lines.
    fn get(&self, target: &str, extra: &[&str]) -> Response {
        self.request("GET", target, extra)
    }

    fn request(&self, method: &str, target: &str, extra: &[&str]) -> Response {
        let port = self.port;
        let mut text = format!("{method} {target} HTTP/1.1\r\nHost: localhost:{port}\r\n");
        for line in extra {
            text.push_str(line);
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        exchange(v4(self.port), text.as_bytes())
    }

    /// Sends exactly these bytes to `127.0.0.1` and returns the response.
    fn raw(&self, bytes: &[u8]) -> Response {
        exchange(v4(self.port), bytes)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.stop();
        }
    }
}

#[derive(Debug)]
struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    /// Splits a response; a connection closed without a response gives status 0.
    fn parse(raw: &[u8]) -> Self {
        let split = raw.windows(4).position(|window| window == b"\r\n\r\n");
        let (head, body) = match split {
            Some(end) => (&raw[..end], &raw[end + 4..]),
            None => (raw, &raw[raw.len()..]),
        };
        let head = String::from_utf8_lossy(head);
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let code = status_line.split(' ').nth(1).unwrap_or("0");
        let mut headers = Vec::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(": ") {
                headers.push((name.to_ascii_lowercase(), value.to_string()));
            }
        }
        Self {
            status: code.parse().unwrap_or(0),
            headers,
            body: body.to_vec(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        let mut pairs = self.headers.iter();
        let found = pairs.find(|(key, _)| key == name)?;
        Some(found.1.as_str())
    }

    fn header_names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for (name, _) in &self.headers {
            names.push(name.as_str());
        }
        names
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn v4(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn v6(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv6Addr::LOCALHOST, port))
}

fn connect(address: SocketAddr) -> TcpStream {
    let stream = TcpStream::connect_timeout(&address, CLIENT_TIMEOUT).expect("connect");
    let timeout = Some(CLIENT_TIMEOUT);
    stream.set_read_timeout(timeout).expect("read timeout");
    stream.set_write_timeout(timeout).expect("write timeout");
    stream
}

/// Sends `request` and reads until the server closes the connection.
fn exchange(address: SocketAddr, request: &[u8]) -> Response {
    let mut stream = connect(address);
    stream.write_all(request).expect("send the request");
    let mut raw = Vec::new();
    // A reset after the response still leaves the bytes that arrived in `raw`.
    let _ = stream.read_to_end(&mut raw);
    Response::parse(&raw)
}

/// Reads until the server closes the connection and returns what arrived.
fn read_until_closed(stream: &mut TcpStream) -> Vec<u8> {
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    raw
}

/// A port that was free a moment ago on both loopback addresses.
fn free_port() -> u16 {
    listen::bind_ephemeral().expect("free port").port()
}

/// Asks for `taken` first and checks that port selection moves on to another port. Several
/// spare ports are offered, because a test running in parallel may take one of them between
/// `free_port` and the bind.
fn assert_moves_on_from(taken: u16) {
    let spare = [free_port(), free_port(), free_port()];
    let ports = [taken, spare[0], spare[1], spare[2]];
    let listeners = listen::bind_first_free(&ports).expect("a spare port is free");
    let chosen = listeners.port();
    assert_ne!(chosen, taken);
    assert!(spare.contains(&chosen), "{chosen} is not one of {spare:?}");
}

/// The address of a network interface of this machine that is not loopback, if there is one.
/// No packet is sent: connecting a UDP socket only selects the outgoing interface.
fn non_loopback_address() -> Option<std::net::IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let address = socket.local_addr().ok()?.ip();
    let usable = !address.is_loopback() && !address.is_unspecified();
    usable.then_some(address)
}

// ---------------------------------------------------------------------------------------------
// Routes and bodies
// ---------------------------------------------------------------------------------------------

#[test]
fn the_page_is_served_byte_for_byte_on_both_routes() {
    let server = TestServer::start();
    for target in ["/", "/index.html", "/?x=1", "/index.html?a=b&c=d"] {
        let response = server.get(target, &[]);
        assert_eq!(response.status, 200, "{target}");
        let content_type = response.header("content-type");
        assert_eq!(content_type, Some("text/html; charset=utf-8"));
        assert!(response.body == pulso_core::INDEX_HTML, "{target}");
    }
}

#[test]
fn stats_start_as_ready_false_and_follow_the_cell() {
    let server = TestServer::start();
    let response = server.get("/api/stats", &[]);
    assert_eq!(response.status, 200);
    let content_type = response.header("content-type");
    assert_eq!(content_type, Some("application/json; charset=utf-8"));
    assert_eq!(response.text(), "{\"ready\":false}");
    server.cell.set_json("{\"ready\":true,\"marker\":1}");
    let response = server.get("/api/stats?t=123", &[]);
    assert_eq!(response.text(), "{\"ready\":true,\"marker\":1}");
    assert_eq!(response.header("content-length"), Some("25"));
}

#[test]
fn routes_are_exact_and_case_sensitive() {
    let server = TestServer::start();
    let targets = [
        "/API/STATS",
        "/Api/Stats",
        "/api/stats/",
        "/api",
        "/INDEX.HTML",
        "/index.htm",
        "/favicon.ico",
        "//",
        "/%2e%2e/README.md",
        "/api%2fstats",
        "*",
    ];
    for target in targets {
        let response = server.get(target, &[]);
        assert_eq!(response.status, 404, "{target}");
        assert_eq!(response.text(), "Not found", "{target}");
    }
}

#[test]
fn raw_parent_paths_reach_nothing() {
    let server = TestServer::start();
    let targets = [
        "/../README.md",
        "/../../etc/passwd",
        "/./index.html",
        "/api/../index.html",
        "/index.html/../../Cargo.toml",
    ];
    for target in targets {
        let response = server.get(target, &[]);
        assert_eq!(response.status, 404, "{target}");
        assert_eq!(response.text(), "Not found", "{target}");
    }
    // Backslashes are not URL characters: the parser may refuse them, or the route is unknown.
    let status = server.get("/..\\..\\Windows\\win.ini", &[]).status;
    assert!(matches!(status, 400 | 404), "{status}");
}

// ---------------------------------------------------------------------------------------------
// Headers and HEAD
// ---------------------------------------------------------------------------------------------

#[test]
fn every_response_has_exactly_the_fixed_header_set() {
    let server = TestServer::start();
    let port = server.port;
    let bad_host = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    let responses = [
        server.get("/", &[]),
        server.get("/api/stats", &[]),
        server.get("/nothing", &[]),
        server.get("/api/stats", &["Origin: http://example.com"]),
        server.raw(bad_host.as_bytes()),
        server.raw(b"not http at all\r\n\r\n"),
    ];
    let statuses = [200, 200, 404, 403, 400, 400];
    for (index, (response, status)) in responses.iter().zip(statuses).enumerate() {
        assert_eq!(response.status, status);
        // Only the page itself (the 200 on `/`, first) carries the CSP.
        let expected: &[&str] = if index == 0 {
            &PAGE_HEADERS
        } else {
            &FIXED_HEADERS
        };
        assert_eq!(response.header_names(), expected, "{status}");
        assert_eq!(response.header("cache-control"), Some("no-store"));
        let sniffing = response.header("x-content-type-options");
        assert_eq!(sniffing, Some("nosniff"));
        assert_eq!(response.header("referrer-policy"), Some("no-referrer"));
        let resource_policy = response.header("cross-origin-resource-policy");
        assert_eq!(resource_policy, Some("same-origin"));
        assert_eq!(response.header("x-frame-options"), Some("DENY"));
        assert_eq!(response.header("connection"), Some("close"));
        let length = response.body.len().to_string();
        assert_eq!(response.header("content-length"), Some(length.as_str()));
    }
}

#[test]
fn no_cors_header_is_ever_sent() {
    let server = TestServer::start();
    let own_origin = format!("Origin: http://localhost:{}", server.port);
    let asks_for_get = "Access-Control-Request-Method: GET";
    let preflight = [asks_for_get, own_origin.as_str()];
    let responses = [
        server.get("/api/stats", &[own_origin.as_str()]),
        server.get("/api/stats", &["Origin: http://example.com"]),
        server.request("OPTIONS", "/api/stats", &preflight),
        server.get("/", &[]),
    ];
    for response in &responses {
        for name in response.header_names() {
            assert!(!name.starts_with("access-control-"), "{name}");
        }
    }
    assert_eq!(responses[0].status, 200);
    assert_eq!(responses[2].status, 405);
}

#[test]
fn head_has_no_body_on_every_status() {
    let server = TestServer::start();
    let cases: [(&str, &[&str], u16); 5] = [
        ("/", &[], 200),
        ("/api/stats", &[], 200),
        ("/nothing", &[], 404),
        ("/api/stats", &["Origin: http://example.com"], 403),
        ("/", &["Sec-Fetch-Site: cross-site"], 403),
    ];
    for (target, extra, status) in cases {
        let get = server.request("GET", target, extra);
        let head = server.request("HEAD", target, extra);
        assert_eq!(get.status, status, "GET {target}");
        assert_eq!(head.status, status, "HEAD {target}");
        assert!(!get.body.is_empty(), "GET {target}");
        assert!(head.body.is_empty(), "HEAD {target}");
        assert_eq!(head.headers, get.headers, "{target}");
    }
    let other_port = server.port - 1;
    let bad_host = format!("HEAD / HTTP/1.1\r\nHost: localhost:{other_port}\r\n\r\n");
    let response = server.raw(bad_host.as_bytes());
    assert_eq!(response.status, 400);
    assert_eq!(response.header("content-length"), Some("12"));
    assert!(response.body.is_empty());
}

/// Builds the same request once per method and checks that HEAD gets the GET response
/// without its body.
fn assert_head_matches_get(server: &TestServer, status: u16, rest_of_head: &str) {
    let get = server.raw(format!("GET {rest_of_head}").as_bytes());
    let head = server.raw(format!("HEAD {rest_of_head}").as_bytes());
    assert_eq!(get.status, status, "GET");
    assert_eq!(head.status, status, "HEAD");
    assert!(!get.body.is_empty(), "GET {status}");
    assert!(head.body.is_empty(), "HEAD {status}");
    assert_eq!(head.headers, get.headers, "{status}");
}

#[test]
fn head_has_no_body_when_the_head_is_over_the_limits() {
    let server = TestServer::start();
    let port = server.port;
    let filler = "a".repeat(9000);
    let big_header = format!("/ HTTP/1.1\r\nHost: localhost:{port}\r\nX: {filler}\r\n\r\n");
    assert_head_matches_get(&server, 431, &big_header);

    let mut many_headers = format!("/ HTTP/1.1\r\nHost: localhost:{port}\r\n");
    for index in 0..100 {
        many_headers.push_str(&format!("X-{index}: 1\r\n"));
    }
    many_headers.push_str("\r\n");
    assert!(many_headers.len() < 8000);
    assert_head_matches_get(&server, 431, &many_headers);

    let long_target = format!("/{filler} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    assert_head_matches_get(&server, 431, &long_target);

    // Empty lines in front of the request line do not hide the method.
    let after_empty_lines = format!("\r\n\r\nHEAD {many_headers}");
    let response = server.raw(after_empty_lines.as_bytes());
    assert_eq!(response.status, 431);
    assert!(response.body.is_empty());
}

#[test]
fn head_has_no_body_when_the_head_never_ends() {
    let server = TestServer::start();
    let port = server.port;
    // The head stops before its last empty line; the server gives up after the read timeout.
    let unfinished = format!("/ HTTP/1.1\r\nHost: localhost:{port}\r\n");
    assert_head_matches_get(&server, 408, &unfinished);
}

#[test]
fn the_page_csp_is_on_by_default_and_complete() {
    // Default options, as pulso and pulso-headless start the server: the policy must be sent.
    let server = TestServer::start();
    let page = server.get("/", &[]);
    assert_eq!(page.status, 200);
    assert!(page.body == pulso_core::INDEX_HTML);
    let policy = page.header("content-security-policy").unwrap_or("");
    let begins_well = policy.starts_with("default-src 'none'; script-src 'sha256-");
    assert!(begins_well, "{policy}");
    assert!(policy.contains("; style-src 'sha256-"), "{policy}");
    let attributes = pulso_core::http::csp::STYLE_ATTRIBUTES;
    let middle = format!("; {attributes}; connect-src 'self'; img-src 'self'; ");
    assert!(policy.contains(&middle), "{policy}");
    assert!(policy.ends_with("base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
    // Same policy on the other route of the page and on HEAD; never on the JSON.
    let other_route = server.get("/index.html", &[]);
    assert_eq!(other_route.header("content-security-policy"), Some(policy));
    let head = server.request("HEAD", "/", &[]);
    assert_eq!(head.header("content-security-policy"), Some(policy));
    let stats = server.get("/api/stats", &[]);
    assert_eq!(stats.header_names(), FIXED_HEADERS);
    for (path, photo) in pulso_core::sky::PHOTOS {
        let sky = server.get(path, &[]);
        assert_eq!(sky.header_names(), FIXED_HEADERS);
        assert_eq!(sky.header("content-type"), Some("image/webp"));
        assert!(sky.status == 200 && sky.body == photo, "{path}");
    }

    // The switch still works both ways.
    let off = TestServer::start_with(ServerOptions { page_csp: false });
    let names = off.get("/", &[]).header_names().join(",");
    assert!(!names.contains("content-security-policy"), "{names}");
}

// ---------------------------------------------------------------------------------------------
// Host, method, Origin, Sec-Fetch-Site
// ---------------------------------------------------------------------------------------------

#[test]
fn host_variants() {
    let server = TestServer::start();
    let port = server.port;
    let other_port = port - 1;
    let accepted = [
        format!("Host: localhost:{port}"),
        format!("Host: LOCALHOST:{port}"),
        format!("host:localhost:{port}"),
        format!("Host: \t localhost:{port} \t"),
        "Host: localhost".to_string(),
    ];
    for host in accepted {
        let request = format!("GET /api/stats HTTP/1.1\r\n{host}\r\n\r\n");
        assert_eq!(server.raw(request.as_bytes()).status, 200, "{host}");
    }
    let rejected = [
        String::new(),
        "Host:".to_string(),
        format!("Host: 127.0.0.1:{port}"),
        format!("Host: [::1]:{port}"),
        format!("Host: localhost.:{port}"),
        "Host: localhost.".to_string(),
        format!("Host: localhost:{other_port}"),
        format!("Host: localhost:0{port}"),
        "Host: localhost:".to_string(),
        "Host: localhost:80".to_string(),
        "Host: example.com".to_string(),
        format!("Host: example.com:{port}"),
        format!("Host: localhost:{port}.example.com"),
        format!("Host: localhost:{port}@example.com"),
        format!("Host: localhost:{port}\r\nHost: localhost:{port}"),
        format!("Host: localhost:{port}\r\nHost: example.com"),
        format!("X-Forwarded-Host: localhost:{port}"),
    ];
    for host in rejected {
        let request = format!("GET /api/stats HTTP/1.1\r\n{host}\r\n\r\n");
        let response = server.raw(request.as_bytes());
        assert_eq!(response.status, 400, "{host}");
        assert_eq!(response.text(), "Invalid host", "{host}");
    }
    let old_protocol = server.raw(b"GET /api/stats HTTP/1.0\r\n\r\n");
    assert_eq!(old_protocol.status, 400);
}

#[test]
fn only_get_and_head_are_allowed() {
    let server = TestServer::start();
    for method in ["POST", "PUT", "DELETE", "OPTIONS", "TRACE", "get"] {
        for target in ["/", "/api/stats", "/nothing"] {
            let response = server.request(method, target, &[]);
            assert_eq!(response.status, 405, "{method} {target}");
            assert_eq!(response.header("allow"), Some("GET, HEAD"));
            assert_eq!(response.text(), "Method not allowed");
        }
    }
    // The host is checked first: a wrong host never learns which methods exist.
    let wrong_host = server.raw(b"POST /api/stats HTTP/1.1\r\nHost: example.com\r\n\r\n");
    assert_eq!(wrong_host.status, 400);
    assert!(wrong_host.header("allow").is_none());
}

#[test]
fn a_request_body_is_never_read_as_a_request() {
    let server = TestServer::start();
    let port = server.port;
    let head = format!("POST /api/stats HTTP/1.1\r\nHost: localhost:{port}\r\n");
    let smuggled = "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let length = smuggled.len();
    let request = format!("{head}Content-Length: {length}\r\n\r\n{smuggled}");
    let mut stream = connect(v4(port));
    stream.write_all(request.as_bytes()).expect("send");
    let raw = read_until_closed(&mut stream);
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 405 "), "{text}");
    let responses = text.matches("HTTP/1.1 ").count();
    assert_eq!(responses, 1, "{text}");
}

#[test]
fn origin_rules() {
    let server = TestServer::start();
    let port = server.port;
    let other_port = port - 1;
    let own = format!("Origin: http://localhost:{port}");
    assert_eq!(server.get("/api/stats", &[own.as_str()]).status, 200);
    assert_eq!(server.get("/", &[own.as_str()]).status, 200);
    let foreign = [
        "Origin: http://example.com".to_string(),
        "Origin: null".to_string(),
        "Origin: http://localhost".to_string(),
        format!("Origin: https://localhost:{port}"),
        format!("Origin: http://127.0.0.1:{port}"),
        format!("Origin: http://localhost:{other_port}"),
        format!("Origin: http://localhost:{port}.example.com"),
        format!("{own}\r\n{own}"),
    ];
    for origin in foreign {
        for target in ["/api/stats", "/", "/nothing"] {
            let response = server.get(target, &[origin.as_str()]);
            assert_eq!(response.status, 403, "{origin} {target}");
            assert_eq!(response.text(), "Forbidden");
        }
    }
}

#[test]
fn fetch_site_rules() {
    let server = TestServer::start();
    for site in ["same-origin", "none", "Same-Origin"] {
        let header = format!("Sec-Fetch-Site: {site}");
        assert_eq!(server.get("/api/stats", &[header.as_str()]).status, 200);
        assert_eq!(server.get("/", &[header.as_str()]).status, 200);
    }
    for site in ["cross-site", "same-site", "something-new"] {
        let header = format!("Sec-Fetch-Site: {site}");
        let cors = [header.as_str(), "Sec-Fetch-Mode: cors"];
        let script = [
            header.as_str(),
            "Sec-Fetch-Mode: no-cors",
            "Sec-Fetch-Dest: script",
        ];
        let frame = [
            header.as_str(),
            "Sec-Fetch-Mode: navigate",
            "Sec-Fetch-Dest: iframe",
        ];
        for target in ["/api/stats", "/", "/index.html", "/nothing"] {
            assert_eq!(server.get(target, &[header.as_str()]).status, 403);
            assert_eq!(server.get(target, &cors).status, 403, "{target}");
            assert_eq!(server.get(target, &script).status, 403, "{target}");
            assert_eq!(server.get(target, &frame).status, 403, "{target}");
        }
    }
    let same_origin = "Sec-Fetch-Site: same-origin";
    let twice = [same_origin, same_origin];
    assert_eq!(server.get("/api/stats", &twice).status, 403);
}

#[test]
fn a_top_level_navigation_from_another_site_reaches_the_page_only() {
    let server = TestServer::start();
    for site in ["cross-site", "same-site"] {
        let header = format!("Sec-Fetch-Site: {site}");
        let nav = [
            header.as_str(),
            "Sec-Fetch-Mode: navigate",
            "Sec-Fetch-Dest: document",
            "Sec-Fetch-User: ?1",
        ];
        assert_eq!(server.get("/", &nav).status, 200, "{site}");
        assert_eq!(server.get("/index.html", &nav).status, 200, "{site}");
        assert_eq!(server.get("/api/stats", &nav).status, 403, "{site}");
        assert_eq!(server.get("/nothing", &nav).status, 404, "{site}");
    }
}

// ---------------------------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------------------------

#[test]
fn malformed_requests_get_400() {
    let server = TestServer::start();
    let requests: [&[u8]; 5] = [
        b"not http at all\r\n\r\n",
        b"\x00\x01\x02\x03\r\n\r\n",
        b"GET\r\n\r\n",
        b"GET / HTTP/9.9\r\nHost: localhost\r\n\r\n",
        b"GET / HTTP/1.1\r\nHost localhost\r\n\r\n",
    ];
    for request in requests {
        let response = server.raw(request);
        assert_eq!(response.status, 400, "{request:?}");
        assert_eq!(response.text(), "Bad request");
    }
}

#[test]
fn oversized_headers_get_431() {
    let server = TestServer::start();
    let port = server.port;
    let filler = "a".repeat(9000);
    let big_header = format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\nX: {filler}\r\n\r\n");
    let response = server.raw(big_header.as_bytes());
    assert_eq!(response.status, 431);
    assert_eq!(response.header_names(), FIXED_HEADERS);

    let mut many_headers = format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n");
    for index in 0..100 {
        many_headers.push_str(&format!("X-{index}: 1\r\n"));
    }
    many_headers.push_str("\r\n");
    assert!(many_headers.len() < 8192);
    assert_eq!(server.raw(many_headers.as_bytes()).status, 431);

    let long_target = format!("GET /{filler} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    assert_eq!(server.raw(long_target.as_bytes()).status, 431);

    // The server still answers afterwards.
    assert_eq!(server.get("/api/stats", &[]).status, 200);
}

#[test]
fn a_silent_connection_is_closed_after_the_read_timeout() {
    let server = TestServer::start();
    let started = Instant::now();
    let mut stream = connect(v4(server.port));
    let raw = read_until_closed(&mut stream);
    let elapsed = started.elapsed();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
    assert!(elapsed >= Duration::from_millis(1500), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(6), "{elapsed:?}");
}

#[test]
fn a_slow_header_drip_is_cut_at_the_deadline() {
    let server = TestServer::start();
    let mut stream = connect(v4(server.port));
    let mut reader = stream.try_clone().expect("clone the stream");
    let started = Instant::now();
    let port = server.port;
    let begin = format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\nX-Slow: ");
    stream.write_all(begin.as_bytes()).expect("send");
    let reading = thread::spawn(move || read_until_closed(&mut reader));
    // One more byte every 200 ms: no single read on the server ever times out.
    while !reading.is_finished() && started.elapsed() < Duration::from_secs(10) {
        let _ = stream.write_all(b"a");
        thread::sleep(Duration::from_millis(200));
    }
    let elapsed = started.elapsed();
    assert!(reading.is_finished(), "the connection stayed open");
    let raw = reading.join().expect("reader thread");
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 408 "), "{text}");
    assert!(elapsed >= Duration::from_millis(2500), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(6), "{elapsed:?}");
}

#[test]
fn concurrent_clients_are_all_answered() {
    let server = TestServer::start();
    let port = server.port;
    let mut clients = Vec::new();
    for _ in 0..8 {
        clients.push(thread::spawn(move || {
            let mut ok = 0;
            for _ in 0..10 {
                let text = format!("GET /api/stats HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
                if exchange(v4(port), text.as_bytes()).status == 200 {
                    ok += 1;
                }
            }
            ok
        }));
    }
    let mut answered = 0;
    for client in clients {
        answered += client.join().expect("client thread");
    }
    assert_eq!(answered, 80);
}

// ---------------------------------------------------------------------------------------------
// Poll tracking
// ---------------------------------------------------------------------------------------------

#[test]
fn polls_are_counted_and_android_browsers_are_told_apart() {
    let server = TestServer::start();
    let handle = server.handle.as_ref().expect("running server");
    assert_eq!(handle.polls().total, 0);
    assert!(handle.polls().last.is_none());
    let desktop = "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140.0";
    let phone = "User-Agent: Mozilla/5.0 (Linux; Android 9; Mi MIX 2) Chrome/101.0 Mobile";
    assert_eq!(server.get("/api/stats", &[desktop]).status, 200);
    assert_eq!(server.get("/api/stats", &[phone]).status, 200);
    assert_eq!(server.get("/api/stats", &[phone]).status, 200);
    // The page, refused requests and unknown paths are not polls.
    assert_eq!(server.get("/", &[phone]).status, 200);
    let refused = [phone, "Origin: null"];
    assert_eq!(server.get("/api/stats", &refused).status, 403);
    let post = server.request("POST", "/api/stats", &[phone]);
    assert_eq!(post.status, 405);
    let polls = handle.polls();
    assert_eq!(polls.total, 3);
    assert_eq!(polls.android, 2);
    assert!(polls.last.is_some());
    assert!(polls.last_android.is_some());
}

// ---------------------------------------------------------------------------------------------
// Binds and port selection
// ---------------------------------------------------------------------------------------------

#[test]
fn ipv6_loopback_answers_too() {
    let server = TestServer::start();
    if !server.has_ipv6() {
        eprintln!("skipped: this machine has no IPv6 loopback");
        return;
    }
    let port = server.port;
    let request = format!("GET /api/stats HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    let response = exchange(v6(port), request.as_bytes());
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), "{\"ready\":false}");
    // The address itself is not an accepted Host, on either loopback.
    let by_address = format!("GET /api/stats HTTP/1.1\r\nHost: [::1]:{port}\r\n\r\n");
    assert_eq!(exchange(v6(port), by_address.as_bytes()).status, 400);
}

#[test]
fn a_non_loopback_connection_is_refused() {
    let server = TestServer::start();
    let address = match non_loopback_address() {
        Some(address) => SocketAddr::new(address, server.port),
        None => {
            eprintln!("skipped: this machine has no other network address");
            return;
        }
    };
    let attempt = TcpStream::connect_timeout(&address, Duration::from_secs(2));
    assert!(attempt.is_err(), "{address} accepted a connection");
    // The loopback address of the same port does answer.
    assert_eq!(server.get("/api/stats", &[]).status, 200);
}

#[test]
fn the_listeners_cannot_be_bound_twice() {
    let server = TestServer::start();
    assert!(listen::bind_loopback(server.port).is_err());
    assert!(TcpListener::bind(v4(server.port)).is_err());
    if server.has_ipv6() {
        assert!(TcpListener::bind(v6(server.port)).is_err());
    }
    let error = listen::bind_first_free(&[server.port]).unwrap_err();
    assert_eq!(error.tried, [server.port]);
}

#[test]
fn a_listener_on_every_ipv4_address_makes_pulso_move_on() {
    // Another program listening on 0.0.0.0:P: binding 127.0.0.1:P beside it can succeed on
    // some systems, so the connection probe has to find it.
    let foreign = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("bind 0.0.0.0");
    let taken = foreign.local_addr().expect("local address").port();
    assert_moves_on_from(taken);
    drop(foreign);
}

#[test]
fn a_listener_on_the_ipv6_loopback_makes_pulso_move_on() {
    if !listen::ipv6_loopback_available() {
        eprintln!("skipped: this machine has no IPv6 loopback");
        return;
    }
    let foreign = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).expect("bind [::1]");
    let taken = foreign.local_addr().expect("local address").port();
    assert_moves_on_from(taken);
    drop(foreign);
}

#[test]
fn a_running_pulso_makes_the_next_one_move_on() {
    let first = TestServer::start();
    assert_moves_on_from(first.port);
}

#[test]
fn stopping_frees_the_port() {
    let mut server = TestServer::start();
    let port = server.port;
    assert_eq!(server.get("/api/stats", &[]).status, 200);
    server.handle.take().expect("running server").stop();
    let again = listen::bind_loopback(port).expect("the port is free after stop");
    assert_eq!(again.port(), port);
}

#[cfg(windows)]
mod windows_only {
    use super::{TestServer, v4};
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};

    /// Plan 3.6 item 1 asks for `SO_EXCLUSIVEADDRUSE`. The listeners get the same protection
    /// by setting no option at all: Windows refuses a second bind to a specifically bound
    /// address even when the second socket asks for `SO_REUSEADDR`.
    #[test]
    fn so_reuseaddr_cannot_take_the_port_over() {
        let server = TestServer::start();
        let address = v4(server.port);
        let domain = Domain::for_address(address);
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP)).expect("socket");
        socket.set_reuse_address(true).expect("SO_REUSEADDR");
        assert!(socket.bind(&SockAddr::from(address)).is_err());
    }
}

#[cfg(unix)]
mod unix_only {
    use super::TestServer;
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use std::net::{Ipv4Addr, SocketAddr};

    /// The listeners set `SO_REUSEADDR` on Unix (see `listen`). Where that lets another
    /// program bind `0.0.0.0:P` beside a running Pulso (macOS; Linux refuses the bind),
    /// connections made to `127.0.0.1:P` must still reach Pulso and never the newcomer.
    #[test]
    fn a_later_listener_on_every_address_gets_no_loopback_connection() {
        let server = TestServer::start();
        let every_address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, server.port));
        let protocol = Some(Protocol::TCP);
        let foreign = Socket::new(Domain::IPV4, Type::STREAM, protocol).expect("socket");
        foreign.set_reuse_address(true).expect("SO_REUSEADDR");
        if foreign.bind(&SockAddr::from(every_address)).is_err() {
            eprintln!("this system refuses a second listener on the port");
            return;
        }
        if foreign.listen(16).is_err() {
            eprintln!("this system refuses a second listener on the port");
            return;
        }
        foreign.set_nonblocking(true).expect("non-blocking");
        for _ in 0..5 {
            assert_eq!(server.get("/api/stats", &[]).status, 200);
        }
        let stolen = foreign.accept();
        assert!(
            stolen.is_err(),
            "a loopback connection went to the newcomer"
        );
    }
}

//! Pure request decisions (Host, Origin, Sec-Fetch-*, method, route); no I/O.
//!
//! Order of the checks (plan 3.6 items 2 to 6): Host, method, Origin, Sec-Fetch-Site, path.
//! Nothing here looks at the file system: the page, the sample and the photos of the sky are
//! the only things served, all from memory.

use crate::http::request::{HeaderValue, RequestHead};

const LOCALHOST: &[u8] = b"localhost";

/// What a request may fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The dashboard page: `/` and `/index.html`.
    Page,
    /// The latest sample: `/api/stats`.
    Stats,
    /// A photo of the Weather card: one of the fixed paths of [`crate::sky`].
    Sky(&'static [u8]),
}

/// Why a request is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// `Host` is not exactly one `localhost` or `localhost:<own port>`: 400.
    InvalidHost,
    /// The method is neither GET nor HEAD: 405.
    MethodNotAllowed,
    /// The request comes from another site: 403.
    Forbidden,
    /// The path is not one of the routes: 404.
    NotFound,
}

/// The decision for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Answer with this route.
    Serve(Route),
    /// Refuse.
    Reject(Rejection),
}

/// Decides what to do with a request received on `port`.
pub fn decide(head: &RequestHead<'_>, port: u16) -> Verdict {
    if !host_is_ours(head.host, port) {
        return Verdict::Reject(Rejection::InvalidHost);
    }
    if !matches!(head.method, "GET" | "HEAD") {
        return Verdict::Reject(Rejection::MethodNotAllowed);
    }
    if !origin_is_ours(head.origin, port) {
        return Verdict::Reject(Rejection::Forbidden);
    }
    let route = route_of(head.target);
    if !fetch_site_is_allowed(head, route) {
        return Verdict::Reject(Rejection::Forbidden);
    }
    match route {
        Some(route) => Verdict::Serve(route),
        None => Verdict::Reject(Rejection::NotFound),
    }
}

/// Maps a request target to a route: exact, case-sensitive, query removed.
pub fn route_of(target: &str) -> Option<Route> {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    match path {
        "/" | "/index.html" => Some(Route::Page),
        "/api/stats" => Some(Route::Stats),
        _ => crate::sky::photo(path).map(Route::Sky),
    }
}

/// Exactly one `Host`, equal to `localhost` or `localhost:<port>` without regard to case.
fn host_is_ours(host: HeaderValue<'_>, port: u16) -> bool {
    let value = match host {
        HeaderValue::One(value) => value,
        HeaderValue::Absent | HeaderValue::Repeated => return false,
    };
    let (name, rest) = match value.split_at_checked(LOCALHOST.len()) {
        Some(parts) => parts,
        None => return false,
    };
    let own_port = format!(":{port}");
    let port_matches = rest.is_empty() || rest == own_port.as_bytes();
    name.eq_ignore_ascii_case(LOCALHOST) && port_matches
}

/// No `Origin` (same-origin GET, navigation), or exactly the dashboard's own origin.
fn origin_is_ours(origin: HeaderValue<'_>, port: u16) -> bool {
    match origin {
        HeaderValue::Absent => true,
        HeaderValue::One(value) => {
            let own_origin = format!("http://localhost:{port}");
            value.eq_ignore_ascii_case(own_origin.as_bytes())
        }
        HeaderValue::Repeated => false,
    }
}

/// `Sec-Fetch-Site` must be absent, `same-origin` or `none`. Any other value is accepted only
/// for a top-level navigation, and never for `/api/stats` or a photo.
fn fetch_site_is_allowed(head: &RequestHead<'_>, route: Option<Route>) -> bool {
    let site = head.sec_fetch_site;
    if site == HeaderValue::Absent || holds(site, "same-origin") || holds(site, "none") {
        return true;
    }
    let is_navigation = holds(head.sec_fetch_mode, "navigate");
    let is_document = holds(head.sec_fetch_dest, "document");
    !matches!(route, Some(Route::Stats | Route::Sky(_))) && is_navigation && is_document
}

/// True when the header appears once with exactly this token (case ignored).
fn holds(value: HeaderValue<'_>, token: &str) -> bool {
    match value {
        HeaderValue::One(found) => found.eq_ignore_ascii_case(token.as_bytes()),
        HeaderValue::Absent | HeaderValue::Repeated => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 8080;

    fn request<'a>(method: &'a str, target: &'a str, host: &'a [u8]) -> RequestHead<'a> {
        let mut head = RequestHead::new(method, target);
        head.note("Host", host);
        head
    }

    fn get(target: &str) -> RequestHead<'_> {
        request("GET", target, b"localhost:8080")
    }

    #[test]
    fn the_routes_are_served() {
        let page = Verdict::Serve(Route::Page);
        let stats = Verdict::Serve(Route::Stats);
        assert_eq!(decide(&get("/"), PORT), page);
        assert_eq!(decide(&get("/index.html"), PORT), page);
        assert_eq!(decide(&get("/api/stats"), PORT), stats);
        assert_eq!(decide(&get("/api/stats?t=1"), PORT), stats);
        for (path, photo) in crate::sky::PHOTOS {
            let sky = Verdict::Serve(Route::Sky(photo));
            assert_eq!(decide(&get(path), PORT), sky);
        }
        let head = request("HEAD", "/", b"LocalHost");
        assert_eq!(decide(&head, PORT), page);
    }

    #[test]
    fn other_paths_are_not_found() {
        let not_found = Verdict::Reject(Rejection::NotFound);
        let targets = [
            "/API/STATS",
            "/Index.html",
            "/api/stats/",
            "/api",
            "//",
            "/../README.md",
            "/sky/",
            "/sky/SOURCES.md",
            "/sky/rain.webp/",
            "http://localhost:8080/",
        ];
        for target in targets {
            assert_eq!(decide(&get(target), PORT), not_found, "{target}");
        }
    }

    #[test]
    fn host_must_be_localhost_with_the_own_port() {
        let invalid = Verdict::Reject(Rejection::InvalidHost);
        let hosts: [&[u8]; 9] = [
            b"127.0.0.1:8080",
            b"[::1]:8080",
            b"localhost.",
            b"localhost:8081",
            b"localhost:08080",
            b"localhost:",
            b"example.com",
            b"localhost.example.com",
            b"",
        ];
        for host in hosts {
            let head = request("GET", "/api/stats", host);
            assert_eq!(decide(&head, PORT), invalid);
        }
        let missing = RequestHead::new("GET", "/");
        assert_eq!(decide(&missing, PORT), invalid);
        let mut twice = get("/");
        twice.note("host", b"localhost:8080");
        assert_eq!(decide(&twice, PORT), invalid);
    }

    #[test]
    fn host_is_checked_before_the_method_and_the_method_before_the_path() {
        let invalid = Verdict::Reject(Rejection::InvalidHost);
        let not_allowed = Verdict::Reject(Rejection::MethodNotAllowed);
        let head = request("POST", "/nothing", b"example.com");
        assert_eq!(decide(&head, PORT), invalid);
        let head = request("POST", "/nothing", b"localhost:8080");
        assert_eq!(decide(&head, PORT), not_allowed);
        let head = request("get", "/", b"localhost:8080");
        assert_eq!(decide(&head, PORT), not_allowed);
    }

    #[test]
    fn a_foreign_origin_is_forbidden() {
        let forbidden = Verdict::Reject(Rejection::Forbidden);
        let stats = Verdict::Serve(Route::Stats);
        let origins: [&[u8]; 5] = [
            b"http://localhost:3000",
            b"https://localhost:8080",
            b"http://example.com",
            b"http://127.0.0.1:8080",
            b"null",
        ];
        for origin in origins {
            let mut head = get("/api/stats");
            head.note("Origin", origin);
            assert_eq!(decide(&head, PORT), forbidden);
        }
        let mut own = get("/api/stats");
        own.note("Origin", b"http://localhost:8080");
        assert_eq!(decide(&own, PORT), stats);
        let mut twice = get("/api/stats");
        twice.note("Origin", b"http://localhost:8080");
        twice.note("Origin", b"http://localhost:8080");
        assert_eq!(decide(&twice, PORT), forbidden);
    }

    #[test]
    fn fetch_site_rules() {
        let forbidden = Verdict::Reject(Rejection::Forbidden);
        let stats = Verdict::Serve(Route::Stats);
        for site in ["same-origin", "none"] {
            let mut head = get("/api/stats");
            head.note("Sec-Fetch-Site", site.as_bytes());
            assert_eq!(decide(&head, PORT), stats, "{site}");
        }
        for site in ["cross-site", "same-site", "anything-else"] {
            let mut head = get("/api/stats");
            head.note("Sec-Fetch-Site", site.as_bytes());
            assert_eq!(decide(&head, PORT), forbidden, "{site}");
            let mut head = get("/");
            head.note("Sec-Fetch-Site", site.as_bytes());
            assert_eq!(decide(&head, PORT), forbidden, "{site}");
        }
    }

    fn navigation(target: &str) -> RequestHead<'_> {
        let mut head = get(target);
        head.note("Sec-Fetch-Site", b"cross-site");
        head.note("Sec-Fetch-Mode", b"navigate");
        head.note("Sec-Fetch-Dest", b"document");
        head
    }

    #[test]
    fn a_top_level_navigation_from_another_site_reaches_the_page_only() {
        let page = Verdict::Serve(Route::Page);
        let forbidden = Verdict::Reject(Rejection::Forbidden);
        let not_found = Verdict::Reject(Rejection::NotFound);
        assert_eq!(decide(&navigation("/"), PORT), page);
        assert_eq!(decide(&navigation("/index.html"), PORT), page);
        assert_eq!(decide(&navigation("/api/stats"), PORT), forbidden);
        assert_eq!(decide(&navigation("/sky/rain.webp"), PORT), forbidden);
        assert_eq!(decide(&navigation("/nothing"), PORT), not_found);
        let mut framed = get("/");
        framed.note("Sec-Fetch-Site", b"cross-site");
        framed.note("Sec-Fetch-Mode", b"navigate");
        framed.note("Sec-Fetch-Dest", b"iframe");
        assert_eq!(decide(&framed, PORT), forbidden);
    }
}

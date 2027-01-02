//! Response writing: the fixed header set of plan 3.6 item 7 and the page CSP.
//!
//! Every response carries the same headers in the same order, has an exact `Content-Length`
//! and closes the connection. A HEAD response is the GET response without the body.

use crate::http::policy::Rejection;

/// Sends the `Content-Security-Policy` header with the page (plan 3.6 item 8). The `csp` job of
/// `page.yml` (headless Chrome, desktop and phone viewports, zero violations allowed) and
/// `the_page_csp_is_on_by_default_and_complete` keep it on.
pub const PAGE_CSP_ENABLED: bool = true;

/// `Content-Type` of the error texts.
pub const TEXT_PLAIN: &str = "text/plain; charset=utf-8";

/// `Content-Type` of the dashboard page.
pub const TEXT_HTML: &str = "text/html; charset=utf-8";

/// `Content-Type` of `/api/stats`.
pub const JSON: &str = "application/json; charset=utf-8";

/// `Content-Type` of the photos.
pub const WEBP: &str = "image/webp";

/// One response, before it is turned into bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply<'a> {
    /// Status code.
    pub status: u16,
    /// Value of `Content-Type`.
    pub content_type: &'static str,
    /// Body that a GET receives; its length is always sent.
    pub body: &'a [u8],
    /// Adds `Allow: GET, HEAD` (405 only).
    pub allow: bool,
    /// Value of `Content-Security-Policy`, when the page sends one.
    pub csp: Option<&'a str>,
}

impl<'a> Reply<'a> {
    /// 200 with the dashboard page.
    pub fn page(body: &'a [u8], csp: Option<&'a str>) -> Self {
        Self {
            status: 200,
            content_type: TEXT_HTML,
            body,
            allow: false,
            csp,
        }
    }

    /// 200 with the latest sample.
    pub fn json(body: &'a [u8]) -> Self {
        Self {
            status: 200,
            content_type: JSON,
            body,
            allow: false,
            csp: None,
        }
    }
}

impl Reply<'static> {
    /// 200 with a photo of the Weather card.
    pub fn photo(body: &'static [u8]) -> Self {
        Self {
            status: 200,
            content_type: WEBP,
            body,
            allow: false,
            csp: None,
        }
    }

    /// A plain-text response.
    pub fn text(status: u16, body: &'static str) -> Self {
        Self {
            status,
            content_type: TEXT_PLAIN,
            body: body.as_bytes(),
            allow: false,
            csp: None,
        }
    }

    /// The response for a request the policy refused.
    pub fn rejection(rejection: Rejection) -> Self {
        match rejection {
            Rejection::InvalidHost => Self::text(400, "Invalid host"),
            Rejection::MethodNotAllowed => {
                let mut reply = Self::text(405, "Method not allowed");
                reply.allow = true;
                reply
            }
            Rejection::Forbidden => Self::text(403, "Forbidden"),
            Rejection::NotFound => Self::text(404, "Not found"),
        }
    }

    /// 400 for a request head that is not HTTP.
    pub fn bad_request() -> Self {
        Self::text(400, "Bad request")
    }

    /// 408 for a request head that did not arrive in time.
    pub fn timeout() -> Self {
        Self::text(408, "Request timeout")
    }

    /// 431 for a request head over the size or header-count limit.
    pub fn too_large() -> Self {
        Self::text(431, "Request header fields too large")
    }
}

/// Reason phrase of the status codes this server sends.
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

/// Turns a reply into the bytes sent on the socket. `head_only` leaves the body out and
/// keeps every header, `Content-Length` included, as HEAD requires.
pub fn encode(reply: &Reply<'_>, head_only: bool) -> Vec<u8> {
    let status = reply.status;
    let phrase = reason(status);
    let content_type = reply.content_type;
    let length = reply.body.len();
    let mut head = String::with_capacity(512);
    head.push_str(&format!("HTTP/1.1 {status} {phrase}\r\n"));
    head.push_str(&format!("Content-Type: {content_type}\r\n"));
    head.push_str(&format!("Content-Length: {length}\r\n"));
    head.push_str("Cache-Control: no-store\r\n");
    head.push_str("X-Content-Type-Options: nosniff\r\n");
    head.push_str("Referrer-Policy: no-referrer\r\n");
    head.push_str("Cross-Origin-Resource-Policy: same-origin\r\n");
    head.push_str("X-Frame-Options: DENY\r\n");
    if reply.allow {
        head.push_str("Allow: GET, HEAD\r\n");
    }
    if let Some(csp) = reply.csp {
        head.push_str(&format!("Content-Security-Policy: {csp}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut bytes = head.into_bytes();
    if !head_only {
        bytes.extend_from_slice(reply.body);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn a_json_reply_has_the_fixed_headers_in_order() {
        let text = text_of(&encode(&Reply::json(b"{}"), false));
        let expected = "HTTP/1.1 200 OK\r\n\
            Content-Type: application/json; charset=utf-8\r\n\
            Content-Length: 2\r\n\
            Cache-Control: no-store\r\n\
            X-Content-Type-Options: nosniff\r\n\
            Referrer-Policy: no-referrer\r\n\
            Cross-Origin-Resource-Policy: same-origin\r\n\
            X-Frame-Options: DENY\r\n\
            Connection: close\r\n\
            \r\n\
            {}";
        assert_eq!(text, expected);
    }

    #[test]
    fn head_keeps_the_length_and_drops_the_body() {
        let reply = Reply::page(b"<html></html>", None);
        let text = text_of(&encode(&reply, true));
        assert!(text.contains("Content-Length: 13\r\n"));
        assert!(text.ends_with("Connection: close\r\n\r\n"));
    }

    #[test]
    fn method_not_allowed_lists_the_methods() {
        let reply = Reply::rejection(Rejection::MethodNotAllowed);
        let text = text_of(&encode(&reply, false));
        assert!(text.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(text.contains("\r\nAllow: GET, HEAD\r\n"));
        assert!(text.ends_with("\r\n\r\nMethod not allowed"));
    }

    #[test]
    fn the_page_csp_is_sent_only_when_given() {
        let with = text_of(&encode(
            &Reply::page(b"x", Some("default-src 'none'")),
            false,
        ));
        assert!(with.contains("\r\nContent-Security-Policy: default-src 'none'\r\n"));
        let without = text_of(&encode(&Reply::page(b"x", None), false));
        assert!(!without.contains("Content-Security-Policy"));
    }

    #[test]
    fn no_cors_header_is_ever_written() {
        let replies = [
            Reply::json(b"{}"),
            Reply::photo(b"x"),
            Reply::page(b"x", None),
            Reply::rejection(Rejection::InvalidHost),
            Reply::rejection(Rejection::Forbidden),
            Reply::rejection(Rejection::NotFound),
            Reply::bad_request(),
            Reply::timeout(),
            Reply::too_large(),
        ];
        for reply in replies {
            let text = text_of(&encode(&reply, false)).to_ascii_lowercase();
            assert!(!text.contains("access-control-"));
        }
    }
}

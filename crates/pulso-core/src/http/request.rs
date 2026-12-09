//! Bounded request-head reading and parsing with `httparse`.
//!
//! Only the request line and the headers are ever read: there are no request bodies in this
//! server. The head is limited to `HEAD_LIMIT` bytes and `MAX_HEADERS` headers, every socket
//! read is limited to `IO_TIMEOUT`, and the whole read ends at the connection deadline.

use std::io::{ErrorKind, Read};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::http::{HEAD_LIMIT, IO_TIMEOUT, MAX_HEADERS};

/// Why no complete request head was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadError {
    /// The client closed the connection first.
    Closed,
    /// A socket read took longer than `IO_TIMEOUT`, or the connection deadline passed.
    TimedOut,
    /// `HEAD_LIMIT` bytes arrived without the end of the headers.
    TooLarge,
    /// The socket failed.
    Io,
}

/// Why a request head could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// Not an HTTP/1.x request head.
    Malformed,
    /// More than `MAX_HEADERS` headers.
    TooManyHeaders,
}

/// The value of a header that the policy looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeaderValue<'a> {
    /// The header is not in the request.
    #[default]
    Absent,
    /// The header appears exactly once; surrounding blanks are removed.
    One(&'a [u8]),
    /// The header appears more than once.
    Repeated,
}

/// The parts of a request head that decide the response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestHead<'a> {
    /// Request method, exactly as sent (methods are case-sensitive).
    pub method: &'a str,
    /// Request target, exactly as sent (path and optional query).
    pub target: &'a str,
    /// `Host`.
    pub host: HeaderValue<'a>,
    /// `Origin`.
    pub origin: HeaderValue<'a>,
    /// `Sec-Fetch-Site`.
    pub sec_fetch_site: HeaderValue<'a>,
    /// `Sec-Fetch-Mode`.
    pub sec_fetch_mode: HeaderValue<'a>,
    /// `Sec-Fetch-Dest`.
    pub sec_fetch_dest: HeaderValue<'a>,
    /// `User-Agent`.
    pub user_agent: HeaderValue<'a>,
}

impl<'a> RequestHead<'a> {
    /// A head with the given request line and no headers.
    pub fn new(method: &'a str, target: &'a str) -> Self {
        Self {
            method,
            target,
            host: HeaderValue::Absent,
            origin: HeaderValue::Absent,
            sec_fetch_site: HeaderValue::Absent,
            sec_fetch_mode: HeaderValue::Absent,
            sec_fetch_dest: HeaderValue::Absent,
            user_agent: HeaderValue::Absent,
        }
    }

    /// Records one header line; header names are compared without regard to case.
    pub fn note(&mut self, name: &str, value: &'a [u8]) {
        let slot = if name.eq_ignore_ascii_case("host") {
            &mut self.host
        } else if name.eq_ignore_ascii_case("origin") {
            &mut self.origin
        } else if name.eq_ignore_ascii_case("sec-fetch-site") {
            &mut self.sec_fetch_site
        } else if name.eq_ignore_ascii_case("sec-fetch-mode") {
            &mut self.sec_fetch_mode
        } else if name.eq_ignore_ascii_case("sec-fetch-dest") {
            &mut self.sec_fetch_dest
        } else if name.eq_ignore_ascii_case("user-agent") {
            &mut self.user_agent
        } else {
            return;
        };
        *slot = match *slot {
            HeaderValue::Absent => HeaderValue::One(value.trim_ascii()),
            HeaderValue::One(_) | HeaderValue::Repeated => HeaderValue::Repeated,
        };
    }
}

/// Time left until `deadline`, or `None` when it has passed.
pub fn time_left(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

/// Reads from `stream` into `head` until the request head is complete, the limits are hit or
/// `deadline` passes. `head` may end up holding more than the head; the rest is ignored. After
/// an error it holds what arrived, which is enough to tell a HEAD request apart.
pub fn read_head(
    stream: &mut TcpStream,
    deadline: Instant,
    head: &mut Vec<u8>,
) -> Result<(), HeadError> {
    head.clear();
    let mut chunk = [0u8; 1024];
    loop {
        let left = time_left(deadline).ok_or(HeadError::TimedOut)?;
        let timeout = Some(left.min(IO_TIMEOUT));
        if stream.set_read_timeout(timeout).is_err() {
            return Err(HeadError::Io);
        }
        let room = HEAD_LIMIT.saturating_sub(head.len());
        let want = room.min(chunk.len());
        let count = match stream.read(&mut chunk[..want]) {
            Ok(0) => return Err(HeadError::Closed),
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if is_timeout(&error) => return Err(HeadError::TimedOut),
            Err(_) => return Err(HeadError::Io),
        };
        head.extend_from_slice(&chunk[..count]);
        if !is_partial(head) {
            return Ok(());
        }
        if head.len() >= HEAD_LIMIT {
            return Err(HeadError::TooLarge);
        }
    }
}

/// True when `bytes` begin with the request line of a HEAD request. This also works on a head
/// that is incomplete or over the limits, where `parse_head` gives no method. Empty lines in
/// front of the request line are skipped, as the parser does.
pub fn is_head_request(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while let [b'\r' | b'\n', tail @ ..] = rest {
        rest = tail;
    }
    rest.starts_with(b"HEAD ")
}

/// Parses a request head read by `read_head`.
pub fn parse_head(bytes: &[u8]) -> Result<RequestHead<'_>, ParseError> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(bytes) {
        Ok(httparse::Status::Complete(_)) => {}
        Ok(httparse::Status::Partial) => return Err(ParseError::Malformed),
        Err(httparse::Error::TooManyHeaders) => return Err(ParseError::TooManyHeaders),
        Err(_) => return Err(ParseError::Malformed),
    }
    let method = request.method.ok_or(ParseError::Malformed)?;
    let target = request.path.ok_or(ParseError::Malformed)?;
    let mut head = RequestHead::new(method, target);
    for header in request.headers.iter() {
        head.note(header.name, header.value);
    }
    Ok(head)
}

/// True while `head` is the beginning of a request head that has not ended yet.
fn is_partial(head: &[u8]) -> bool {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    matches!(request.parse(head), Ok(httparse::Status::Partial))
}

/// Read timeouts are reported as `WouldBlock` on Unix and `TimedOut` on Windows.
fn is_timeout(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_request_is_parsed() {
        let bytes = b"GET /api/stats?x=1 HTTP/1.1\r\nHost: localhost:8080\r\n\r\n";
        let head = parse_head(bytes).unwrap();
        assert_eq!(head.method, "GET");
        assert_eq!(head.target, "/api/stats?x=1");
        assert_eq!(head.host, HeaderValue::One(b"localhost:8080"));
        assert_eq!(head.origin, HeaderValue::Absent);
    }

    #[test]
    fn header_names_ignore_case_and_values_are_trimmed() {
        let bytes = b"HEAD / HTTP/1.1\r\nhOsT:   localhost \r\nUSER-AGENT: x\r\n\r\n";
        let head = parse_head(bytes).unwrap();
        assert_eq!(head.host, HeaderValue::One(b"localhost"));
        assert_eq!(head.user_agent, HeaderValue::One(b"x"));
    }

    #[test]
    fn a_repeated_header_is_reported() {
        let bytes = b"GET / HTTP/1.1\r\nHost: localhost\r\nHost: localhost\r\n\r\n";
        let head = parse_head(bytes).unwrap();
        assert_eq!(head.host, HeaderValue::Repeated);
    }

    #[test]
    fn an_unfinished_head_is_partial_and_not_usable() {
        let bytes = b"GET / HTTP/1.1\r\nHost: localhost\r\n";
        assert!(is_partial(bytes));
        assert_eq!(parse_head(bytes), Err(ParseError::Malformed));
    }

    #[test]
    fn garbage_is_malformed_and_not_partial() {
        let bytes = b"\x00\x01\x02 nothing like HTTP\r\n\r\n";
        assert!(!is_partial(bytes));
        assert_eq!(parse_head(bytes), Err(ParseError::Malformed));
    }

    #[test]
    fn too_many_headers_are_reported() {
        let mut bytes = b"GET / HTTP/1.1\r\nHost: localhost\r\n".to_vec();
        for index in 0..MAX_HEADERS {
            bytes.extend_from_slice(format!("X-{index}: 1\r\n").as_bytes());
        }
        bytes.extend_from_slice(b"\r\n");
        assert!(!is_partial(&bytes));
        assert_eq!(parse_head(&bytes), Err(ParseError::TooManyHeaders));
    }

    #[test]
    fn head_requests_are_recognised_from_the_first_bytes() {
        assert!(is_head_request(b"HEAD / HTTP/1.1\r\nHost: loc"));
        assert!(is_head_request(b"\r\n\r\nHEAD /api/stats HTTP/1.1\r\n\r\n"));
        assert!(is_head_request(b"HEAD "));
        assert!(!is_head_request(b"HEAD"));
        assert!(!is_head_request(b"HEADER / HTTP/1.1\r\n\r\n"));
        assert!(!is_head_request(b"head / HTTP/1.1\r\n\r\n"));
        assert!(!is_head_request(b"GET /HEAD HTTP/1.1\r\n\r\n"));
        assert!(!is_head_request(b" HEAD / HTTP/1.1\r\n\r\n"));
        assert!(!is_head_request(b""));
    }

    #[test]
    fn a_passed_deadline_leaves_no_time() {
        assert!(time_left(Instant::now()).is_none());
        let later = Instant::now() + Duration::from_secs(60);
        assert!(time_left(later).is_some());
    }
}

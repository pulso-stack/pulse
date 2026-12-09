//! A minimal HTTP GET for loopback addresses, used by `--check-contract` and by the tests.
//!
//! It connects to `127.0.0.1` or `[::1]` only: the host of the URL chooses the `Host` header
//! and must be `localhost`, `127.0.0.1` or `[::1]`. Responses are bounded in size and time.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// Largest response accepted.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

const MAX_RESPONSE_HEADERS: usize = 32;

/// A URL on this machine: `http://localhost:<port>[/path]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackUrl {
    /// `localhost`, `127.0.0.1` or `[::1]`, exactly as written.
    pub host: String,
    /// Port number.
    pub port: u16,
    /// Path and query; `/` when the URL has none.
    pub path: String,
}

impl LoopbackUrl {
    /// Parses `http://<loopback host>:<port>[/path]`.
    pub fn parse(url: &str) -> Result<Self, String> {
        let rest = match url.strip_prefix("http://") {
            Some(rest) => rest,
            None => return Err(format!("{url}: the address must start with http://")),
        };
        let (authority, path) = match rest.find('/') {
            Some(slash) => rest.split_at(slash),
            None => (rest, "/"),
        };
        let (host, port_text) = match authority.rsplit_once(':') {
            Some(parts) => parts,
            None => return Err(format!("{url}: the address needs a port")),
        };
        if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
            return Err(format!("{url}: only localhost addresses are allowed"));
        }
        let all_digits = port_text.bytes().all(|byte| byte.is_ascii_digit());
        let port = match port_text.parse::<u16>() {
            Ok(port) if all_digits && port != 0 => port,
            _ => return Err(format!("{url}: the port is not valid")),
        };
        let printable = path.bytes().all(|byte| byte.is_ascii_graphic());
        if !printable {
            return Err(format!("{url}: the path is not valid"));
        }
        Ok(Self {
            host: host.to_string(),
            port,
            path: path.to_string(),
        })
    }

    /// The same URL with another path.
    pub fn with_path(&self, path: &str) -> Self {
        Self {
            host: self.host.clone(),
            port: self.port,
            path: path.to_string(),
        }
    }

    /// The addresses to try, in order. `localhost` means both loopbacks, IPv4 first.
    fn addresses(&self) -> Vec<SocketAddr> {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, self.port));
        match self.host.as_str() {
            "127.0.0.1" => vec![v4],
            "[::1]" => vec![v6],
            _ => vec![v4, v6],
        }
    }
}

/// A response received by `get`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// Status code.
    pub status: u16,
    /// Header names (lower case) and values, in the order received.
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl Response {
    /// The value of the first header called `name` (lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut pairs = self.headers.iter();
        let found = pairs.find(|(key, _)| key == name)?;
        Some(found.1.as_str())
    }
}

/// Sends `GET <path>` with `Connection: close` and reads the whole response. Each connect,
/// read and write waits at most `timeout`.
pub fn get(url: &LoopbackUrl, timeout: Duration) -> io::Result<Response> {
    let mut stream = connect(url, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let path = &url.path;
    let host = &url.host;
    let port = url.port;
    let mut request = format!("GET {path} HTTP/1.1\r\n");
    request.push_str(&format!("Host: {host}:{port}\r\n"));
    request.push_str("Accept: application/json, text/html\r\n");
    request.push_str("Connection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(response) = parse_response(&raw, false)? {
            return Ok(response);
        }
        let count = match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if raw.is_empty() => return Err(error),
            Err(_) => break,
        };
        raw.extend_from_slice(&chunk[..count]);
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err(invalid("the response is too large"));
        }
    }
    match parse_response(&raw, true)? {
        Some(response) => Ok(response),
        None => Err(invalid("the response is incomplete")),
    }
}

fn connect(url: &LoopbackUrl, timeout: Duration) -> io::Result<TcpStream> {
    let mut last_error = io::Error::new(ErrorKind::AddrNotAvailable, "no address");
    for address in url.addresses() {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

/// Parses what has arrived so far. `None` means "keep reading"; at the end of the stream a
/// response without `Content-Length` ends where the stream ends.
fn parse_response(raw: &[u8], at_end: bool) -> io::Result<Option<Response>> {
    let mut slots = [httparse::EMPTY_HEADER; MAX_RESPONSE_HEADERS];
    let mut parsed = httparse::Response::new(&mut slots);
    let head_len = match parsed.parse(raw) {
        Ok(httparse::Status::Complete(head_len)) => head_len,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(_) => return Err(invalid("the response is not HTTP")),
    };
    let status = parsed.code.unwrap_or(0);
    let mut headers = Vec::new();
    for header in parsed.headers.iter() {
        let name = header.name.to_ascii_lowercase();
        let value = String::from_utf8_lossy(header.value).trim().to_string();
        headers.push((name, value));
    }
    let available = &raw[head_len..];
    let declared = headers.iter().find(|(name, _)| name == "content-length");
    let body = match declared {
        Some((_, value)) => {
            let length = match value.parse::<usize>() {
                Ok(length) => length,
                Err(_) => return Err(invalid("Content-Length is not a number")),
            };
            match available.get(..length) {
                Some(body) => body.to_vec(),
                None => return Ok(None),
            }
        }
        None if at_end => available.to_vec(),
        None => return Ok(None),
    };
    Ok(Some(Response {
        status,
        headers,
        body,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_limited_to_this_machine() {
        let url = LoopbackUrl::parse("http://localhost:8080").unwrap();
        assert_eq!(url.host, "localhost");
        assert_eq!(url.port, 8080);
        assert_eq!(url.path, "/");
        let url = LoopbackUrl::parse("http://127.0.0.1:9000/api/stats?x=1").unwrap();
        assert_eq!(url.path, "/api/stats?x=1");
        assert_eq!(url.addresses().len(), 1);
        let url = LoopbackUrl::parse("http://[::1]:9000/").unwrap();
        assert_eq!(url.host, "[::1]");
        assert!(url.addresses()[0].is_ipv6());
        let rejected = [
            "https://localhost:8080",
            "http://example.com:8080",
            "http://localhost",
            "http://localhost:0",
            "http://localhost:+80",
            "http://localhost:99999",
            "http://localhost:8080/a b",
            "localhost:8080",
        ];
        for url in rejected {
            assert!(LoopbackUrl::parse(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_response_with_a_length_ends_at_that_length() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: a/b\r\nContent-Length: 2\r\n\r\n{}";
        let response = parse_response(raw, false).unwrap().unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.header("content-type"), Some("a/b"));
        assert_eq!(response.body, b"{}");
        let cut = &raw[..raw.len() - 1];
        assert!(parse_response(cut, false).unwrap().is_none());
        assert!(parse_response(cut, true).unwrap().is_none());
    }

    #[test]
    fn a_response_without_a_length_ends_with_the_stream() {
        let raw = b"HTTP/1.1 404 Not Found\r\n\r\nNot found";
        assert!(parse_response(raw, false).unwrap().is_none());
        let response = parse_response(raw, true).unwrap().unwrap();
        assert_eq!(response.status, 404);
        assert_eq!(response.body, b"Not found");
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(parse_response(b"\x00\x01 not http\r\n\r\n", true).is_err());
    }
}

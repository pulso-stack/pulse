//! One HTTPS GET to one of the two Open-Meteo hosts. THE ONLY FILE OF THIS CRATE USING ureq
//! (`tests/ci/policy.sh`).
//!
//! Redirects are never followed, so a request cannot leave the two hosts. The answer is text
//! from outside: it is capped here and checked where it is parsed.

use std::fmt;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

/// Longest wait for the connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest time of a whole request.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);

/// Largest answer that is read. A forecast is below 1 KB and a search below 8 KB.
const MAX_BODY: u64 = 64 * 1024;

/// A server this crate may ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// The weather of a place.
    Forecast,
    /// Cities by name.
    Search,
}

impl Host {
    /// Scheme and name of the server.
    pub const fn base(self) -> &'static str {
        match self {
            Self::Forecast => "https://api.open-meteo.com",
            Self::Search => "https://geocoding-api.open-meteo.com",
        }
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// No connection, a timeout, or the connection was cut.
    Network(String),
    /// The server answered with another status than 200; redirects are among them.
    Status(u16),
    /// The answer is too large or is not what was asked for.
    Answer,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(detail) => write!(f, "no connection: {detail}"),
            Self::Status(status) => write!(f, "the server answered with status {status}"),
            Self::Answer => write!(f, "the answer could not be read"),
        }
    }
}

fn agent() -> ureq::Agent {
    // As in pulso-adb/src/fetch.rs: ring is the only crypto provider in the tree, and the OS
    // trust store judges the certificates.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("Pulso")
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(TOTAL_TIMEOUT))
        .build();
    ureq::Agent::new_with_config(config)
}

/// Gets `path_and_query` from `host`.
pub fn get(host: Host, path_and_query: &str) -> Result<String, Problem> {
    let url = format!("{}{path_and_query}", host.base());
    // Only the kind of the failure is logged by the caller: the text of an error can hold the URL.
    let network = |error: ureq::Error| Problem::Network(kind(&error).to_string());
    let response = agent().get(url.as_str()).call().map_err(network)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(Problem::Status(status));
    }
    capped(response.into_body().into_reader())
}

/// Reads an answer of at most [`MAX_BODY`] bytes.
fn capped(reader: impl Read) -> Result<String, Problem> {
    let mut body = Vec::new();
    let read = reader.take(MAX_BODY + 1).read_to_end(&mut body);
    read.map_err(|error| Problem::Network(error.kind().to_string()))?;
    if body.len() as u64 > MAX_BODY {
        return Err(Problem::Answer);
    }
    String::from_utf8(body).map_err(|_| Problem::Answer)
}

/// What went wrong, without the address that was asked.
fn kind(error: &ureq::Error) -> &'static str {
    match error {
        ureq::Error::HostNotFound => "the name of the server is not known",
        ureq::Error::Timeout(_) => "no answer in time",
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => "the connection failed",
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "the connection is not secure",
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => "a redirect was refused",
        _ => "the request failed",
    }
}

/// A value for a query: everything but letters, digits and `-._~` is escaped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_hosts_over_https() {
        for host in [Host::Forecast, Host::Search] {
            let name = host.base().strip_prefix("https://").unwrap();
            assert!(name.ends_with(".open-meteo.com") && !name.contains('/'));
        }
    }

    #[test]
    fn a_query_value_cannot_add_parameters_or_leave_the_path() {
        assert_eq!(
            escape("São Paulo&count=100#/../x?"),
            "S%C3%A3o%20Paulo%26count%3D100%23%2F..%2Fx%3F"
        );
        assert_eq!(escape("a-b._~1\r\nHost: x"), "a-b._~1%0D%0AHost%3A%20x");
    }

    #[test]
    fn a_large_or_broken_answer_is_refused() {
        assert_eq!(capped(&b"{}"[..]), Ok("{}".to_string()));
        let most = vec![b' '; usize::try_from(MAX_BODY).unwrap()];
        assert!(capped(&most[..]).is_ok());
        assert_eq!(capped(std::io::repeat(b' ')), Err(Problem::Answer));
        assert_eq!(capped(&b"\xff"[..]), Err(Problem::Answer));
    }

    #[test]
    fn a_problem_does_not_name_the_address() {
        let error = ureq::Error::BadUri("https://api.open-meteo.com/?latitude=1".to_string());
        assert!(!kind(&error).contains("latitude"));
    }
}

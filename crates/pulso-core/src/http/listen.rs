//! Listening sockets and port selection (plan 3.6 item 1 and the "Port" decision).
//!
//! The dashboard listens on `127.0.0.1:P` and `[::1]:P` and on nothing else. A port counts as
//! free only when nobody answers a connection to either loopback address and both binds
//! succeed: a bind alone can succeed beside another program's listener on `0.0.0.0:P`.
//!
//! Socket options. The sockets are created with `socket2`, so `IPV6_V6ONLY` is set and no
//! option is inherited from a convenience constructor.
//!
//! Windows: no option at all is set. `SO_REUSEADDR` there would let another program take the
//! port over. Plan 3.6 item 1 names `SO_EXCLUSIVEADDRUSE`; for a socket bound to a specific
//! address, as these are, it adds nothing: in Microsoft's table of bind results ("Using
//! SO_REUSEADDR and SO_EXCLUSIVEADDRUSE", Windows Server 2003 and later) the rows of a first
//! bind "default, specific address" and "SO_EXCLUSIVEADDRUSE, specific address" are identical,
//! for the same and for another user. In both rows a second bind to the same address fails,
//! with or without `SO_REUSEADDR`, and a second bind to the wildcard address succeeds unless
//! it sets `SO_EXCLUSIVEADDRUSE` itself. That wildcard case, which no option on our side can
//! prevent, is what the connection probe is for, and why it runs before every bind.
//! `socket2` 0.6 has no setter for `SO_EXCLUSIVEADDRUSE` and this crate forbids `unsafe`; the
//! raw-socket tests prove on Windows that a `SO_REUSEADDR` take-over is refused.
//!
//! Unix: `SO_REUSEADDR` lets a restarted Pulso bind while connections of the old one are
//! still in `TIME_WAIT` (the server closes first). It never allows two listeners on one
//! address. On macOS it does allow a listener on `0.0.0.0:P` beside ours: one that is already
//! there is found by the connection probe, and one that comes later does not receive
//! connections made to `127.0.0.1:P` (the raw-socket tests check both).

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use crate::config::PortSetting;
use crate::validate::is_valid_port;

/// The port tried first when the setting is "auto" and no earlier port is known.
pub const DEFAULT_PORT: u16 = 8080;

/// First port of the fallback range of "auto".
pub const FALLBACK_FIRST: u16 = 8081;

/// Last port of the fallback range of "auto".
pub const FALLBACK_LAST: u16 = 8089;

/// Connections the OS may hold for each listener before `accept` (plan 3.6 item 9).
pub const BACKLOG: i32 = 16;

/// How long the "is somebody answering on this port" probe waits. An open loopback port
/// answers at once; Windows only reports a closed one after about two seconds, so no answer
/// within this time means nobody is listening.
const PROBE_TIMEOUT: Duration = Duration::from_millis(200);

/// Attempts of `bind_ephemeral` before it gives up.
const EPHEMERAL_ATTEMPTS: usize = 16;

/// The listeners of one dashboard port.
#[derive(Debug)]
pub struct BoundListeners {
    port: u16,
    v4: TcpListener,
    v6: Option<TcpListener>,
}

impl BoundListeners {
    /// The port both listeners share.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// False when this machine has no IPv6 loopback and only `127.0.0.1` is served.
    pub fn has_ipv6(&self) -> bool {
        self.v6.is_some()
    }

    /// Gives the listeners to the server: `127.0.0.1` first, then `[::1]` when present.
    pub fn into_listeners(self) -> Vec<TcpListener> {
        let mut listeners = vec![self.v4];
        listeners.extend(self.v6);
        listeners
    }
}

/// No port could be opened for the dashboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortError {
    /// Every port that was tried, in order.
    pub tried: Vec<u16>,
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.tried.as_slice() {
            [] => write!(f, "no port was given"),
            [port] => write!(f, "port {port} is in use by another program"),
            ports => {
                let names: Vec<String> = ports.iter().map(u16::to_string).collect();
                let list = names.join(", ");
                write!(f, "ports {list} are all in use by other programs")
            }
        }
    }
}

impl std::error::Error for PortError {}

/// The ports to try for a setting, in order. "auto" is the port of the last run (so the tab
/// left open on the phone keeps working), then 8080, then 8081 to 8089. A fixed port has no
/// fallback.
pub fn candidates(setting: PortSetting, last_port: Option<u16>) -> Vec<u16> {
    let mut ports = Vec::new();
    match setting {
        PortSetting::Fixed(port) => ports.push(port),
        PortSetting::Auto => {
            ports.extend(last_port.filter(|port| is_valid_port(*port)));
            ports.push(DEFAULT_PORT);
            ports.extend(FALLBACK_FIRST..=FALLBACK_LAST);
        }
    }
    let mut unique = Vec::with_capacity(ports.len());
    for port in ports {
        if !unique.contains(&port) {
            unique.push(port);
        }
    }
    unique
}

/// Opens the dashboard port for a setting; see `candidates` and `bind_first_free`.
pub fn select_port(
    setting: PortSetting,
    last_port: Option<u16>,
) -> Result<BoundListeners, PortError> {
    bind_first_free(&candidates(setting, last_port))
}

/// Binds both loopback addresses on the first port of `ports` that is free: nobody answers a
/// connection to it and both binds succeed.
pub fn bind_first_free(ports: &[u16]) -> Result<BoundListeners, PortError> {
    let with_ipv6 = ipv6_loopback_available();
    if !with_ipv6 {
        log::warn!("IPv6 loopback is not available: serving on 127.0.0.1 only");
    }
    for &port in ports {
        if is_answering(v4(port)) || (with_ipv6 && is_answering(v6(port))) {
            log::info!("port {port} is answered by another program");
            continue;
        }
        match bind_pair(port, with_ipv6) {
            Ok(listeners) => return Ok(listeners),
            Err(error) => log::info!("port {port} cannot be opened: {error}"),
        }
    }
    let tried = ports.to_vec();
    Err(PortError { tried })
}

/// Binds both loopback addresses on exactly `port`, without the connection probe.
pub fn bind_loopback(port: u16) -> io::Result<BoundListeners> {
    bind_pair(port, ipv6_loopback_available())
}

/// Binds both loopback addresses on a port chosen by the OS (tests and tools).
pub fn bind_ephemeral() -> io::Result<BoundListeners> {
    let with_ipv6 = ipv6_loopback_available();
    let mut last_error = io::Error::other("no attempt was made");
    for _ in 0..EPHEMERAL_ATTEMPTS {
        // The OS picks the port for 127.0.0.1; the same number may be taken on [::1].
        match bind_pair(0, with_ipv6) {
            Ok(listeners) => return Ok(listeners),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// True when a socket can be bound to `[::1]` on this machine.
pub fn ipv6_loopback_available() -> bool {
    open(v6(0)).is_ok()
}

fn v4(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn v6(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv6Addr::LOCALHOST, port))
}

/// True when something accepts a connection on `address`.
fn is_answering(address: SocketAddr) -> bool {
    address.port() != 0 && TcpStream::connect_timeout(&address, PROBE_TIMEOUT).is_ok()
}

fn bind_pair(port: u16, with_ipv6: bool) -> io::Result<BoundListeners> {
    let first = open(v4(port))?;
    let port = first.local_addr()?.port();
    let second = match with_ipv6 {
        true => Some(open(v6(port))?),
        false => None,
    };
    Ok(BoundListeners {
        port,
        v4: first,
        v6: second,
    })
}

/// Creates one listening socket on a loopback address.
fn open(address: SocketAddr) -> io::Result<TcpListener> {
    let domain = Domain::for_address(address);
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    allow_rebind_after_restart(&socket)?;
    socket.bind(&SockAddr::from(address))?;
    socket.listen(BACKLOG)?;
    Ok(TcpListener::from(socket))
}

#[cfg(unix)]
fn allow_rebind_after_restart(socket: &Socket) -> io::Result<()> {
    socket.set_reuse_address(true)
}

#[cfg(not(unix))]
fn allow_rebind_after_restart(_socket: &Socket) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_tries_the_last_port_then_8080_then_the_range() {
        let ports = candidates(PortSetting::Auto, Some(9000));
        assert_eq!(ports.len(), 11);
        assert_eq!(ports[..3], [9000, 8080, 8081]);
        assert_eq!(ports.last(), Some(&8089));
    }

    #[test]
    fn auto_without_history_starts_at_8080_and_has_no_duplicates() {
        let expected: Vec<u16> = (8080..=8089).collect();
        assert_eq!(candidates(PortSetting::Auto, None), expected);
        assert_eq!(candidates(PortSetting::Auto, Some(8085)).len(), 10);
        assert_eq!(candidates(PortSetting::Auto, Some(8085))[0], 8085);
        assert_eq!(candidates(PortSetting::Auto, Some(80)), expected);
    }

    #[test]
    fn a_fixed_port_has_no_fallback() {
        assert_eq!(candidates(PortSetting::Fixed(9090), Some(8080)), [9090]);
    }

    #[test]
    fn the_error_names_the_ports() {
        let one = PortError { tried: vec![8080] };
        assert_eq!(one.to_string(), "port 8080 is in use by another program");
        let tried = vec![8080, 8081];
        let two = PortError { tried };
        let text = "ports 8080, 8081 are all in use by other programs";
        assert_eq!(two.to_string(), text);
    }

    #[test]
    fn both_loopbacks_share_one_port() {
        let listeners = bind_ephemeral().unwrap();
        let port = listeners.port();
        assert_ne!(port, 0);
        let has_ipv6 = listeners.has_ipv6();
        let sockets = listeners.into_listeners();
        assert_eq!(sockets[0].local_addr().unwrap(), v4(port));
        if has_ipv6 {
            assert_eq!(sockets[1].local_addr().unwrap(), v6(port));
        }
    }
}

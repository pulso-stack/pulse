//! Smart-socket framing: length-prefixed requests, bounded reads, `OKAY`/`FAIL`.
//!
//! [`WireClient`] is the real [`AdbBackend`]: it talks to an adb server on `127.0.0.1` and
//! never spawns anything. The server is an untrusted peer (plan 3.6 item 14): every read has
//! a size cap and a deadline, and every field is validated before it leaves this crate.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::backend::{AdbBackend, DeviceInfo, DeviceListCallback, ReverseRule, ShellOutput};
use crate::commands;
use crate::devices;
use crate::error::AdbError;

/// Deadline of one exchange with the adb server in normal operation.
pub const NORMAL_TIMEOUT: Duration = Duration::from_secs(15);

/// Deadline of one exchange while cleaning up (quit, uninstall).
pub const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest service name sent to the server.
pub const MAX_REQUEST: usize = 1024;

/// Largest length-prefixed block accepted (the prefix is four hex digits).
pub const MAX_BLOCK: usize = 0xFFFF;

/// Largest merged output accepted from one `shell:` command.
pub const MAX_SHELL_OUTPUT: usize = 256 * 1024;

/// Longest server message kept from a `FAIL` answer.
pub const MAX_MESSAGE: usize = 200;

/// Most reverse rules read from one device.
pub const MAX_REVERSE_RULES: usize = 64;

/// Longest endpoint name (`tcp:8080`, `localabstract:name`) accepted in a reverse rule.
const MAX_ENDPOINT: usize = 108;

/// How often the device tracker looks at its stop flag while the server is silent.
const TRACK_POLL: Duration = Duration::from_millis(250);

fn protocol(detail: &str) -> AdbError {
    AdbError::Protocol(detail.to_owned())
}

/// Maps a socket error: a timeout becomes [`AdbError::Timeout`], anything else stays I/O.
pub fn map_io(error: io::Error) -> AdbError {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => AdbError::Timeout,
        _ => AdbError::Io(error),
    }
}

fn is_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

/// Builds the frame of a request: four hex digits of length, then the service name.
pub fn encode_request(service: &str) -> Result<Vec<u8>, AdbError> {
    let length = service.len();
    if length == 0 || length > MAX_REQUEST {
        return Err(protocol("request length out of range"));
    }
    let mut frame = format!("{length:04x}").into_bytes();
    frame.extend_from_slice(service.as_bytes());
    Ok(frame)
}

fn parse_length(prefix: [u8; 4]) -> Result<usize, AdbError> {
    let mut value = 0usize;
    for byte in prefix {
        let Some(digit) = char::from(byte).to_digit(16) else {
            return Err(protocol("length prefix is not hexadecimal"));
        };
        value = value * 16 + digit as usize;
    }
    Ok(value)
}

/// Reads a four-hex-digit length prefix.
pub fn read_length<R: Read>(reader: &mut R) -> Result<usize, AdbError> {
    let mut prefix = [0u8; 4];
    reader.read_exact(&mut prefix).map_err(map_io)?;
    parse_length(prefix)
}

/// Reads one length-prefixed block of at most `cap` bytes.
pub fn read_block<R: Read>(reader: &mut R, cap: usize) -> Result<Vec<u8>, AdbError> {
    let length = read_length(reader)?;
    if length > cap {
        return Err(protocol("block longer than the cap"));
    }
    let mut block = vec![0u8; length];
    reader.read_exact(&mut block).map_err(map_io)?;
    Ok(block)
}

/// Reads `OKAY` or `FAIL` + message; a `FAIL` becomes [`AdbError::Refused`].
pub fn read_status<R: Read>(reader: &mut R) -> Result<(), AdbError> {
    let mut status = [0u8; 4];
    reader.read_exact(&mut status).map_err(map_io)?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let message = read_block(reader, MAX_BLOCK)?;
            Err(AdbError::Refused(sanitize_message(&message)))
        }
        _ => Err(protocol("status is neither OKAY nor FAIL")),
    }
}

/// Reads until the peer closes the connection, refusing more than `cap` bytes.
pub fn read_until_eof<R: Read>(reader: &mut R, cap: usize) -> Result<Vec<u8>, AdbError> {
    let mut output = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(output),
            Ok(count) => {
                if output.len() + count > cap {
                    return Err(protocol("output longer than the cap"));
                }
                output.extend_from_slice(&chunk[..count]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Some servers reset instead of closing; the exit-status marker tells the
            // caller whether the output is complete.
            Err(error) if is_closed(&error) => return Ok(output),
            Err(error) => return Err(map_io(error)),
        }
    }
}

/// Makes a server message safe to log: printable ASCII only, bounded length.
pub fn sanitize_message(raw: &[u8]) -> String {
    let mut message = String::new();
    for &byte in raw.iter().take(MAX_MESSAGE) {
        if byte == b' ' || byte.is_ascii_graphic() {
            message.push(char::from(byte));
        } else {
            message.push('?');
        }
    }
    message
}

/// Splits the merged output of a template into its text and the exit status of the marker.
///
/// A missing or malformed marker gives `exit_code: None`, which callers treat as failure.
pub fn split_shell_output(raw: &[u8]) -> ShellOutput {
    let text = String::from_utf8_lossy(raw);
    let marker = commands::RC_MARKER;
    let found = text.rfind(marker).and_then(|position| {
        let tail = text[position + marker.len()..].trim_end_matches(['\r', '\n']);
        parse_exit_code(tail).map(|code| (position, code))
    });
    match found {
        Some((position, code)) => ShellOutput {
            stdout: text[..position].to_owned(),
            exit_code: Some(code),
        },
        None => ShellOutput {
            stdout: text.into_owned(),
            exit_code: None,
        },
    }
}

fn parse_exit_code(tail: &str) -> Option<i32> {
    let plausible = !tail.is_empty() && tail.len() <= 3;
    if !plausible || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    tail.parse().ok()
}

/// Parses the answer of `host:version`: one to eight hex digits.
pub fn parse_version(block: &[u8]) -> Result<u32, AdbError> {
    let plausible = !block.is_empty() && block.len() <= 8;
    if !plausible || !block.iter().all(u8::is_ascii_hexdigit) {
        return Err(protocol("version is not hexadecimal"));
    }
    let text = String::from_utf8_lossy(block);
    u32::from_str_radix(&text, 16).map_err(|_| protocol("version is not hexadecimal"))
}

fn is_endpoint(field: &str) -> bool {
    let length_ok = !field.is_empty() && field.len() <= MAX_ENDPOINT;
    length_ok && field.bytes().all(|b| b.is_ascii_graphic())
}

/// Parses the answer of `reverse:list-forward`: one `<transport> <remote> <local>` per line.
///
/// Lines of any other shape are dropped.
pub fn parse_reverse_list(block: &[u8]) -> Vec<ReverseRule> {
    let text = String::from_utf8_lossy(block);
    let mut rules = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_ascii_whitespace().collect();
        if fields.len() != 3 || !is_endpoint(fields[1]) || !is_endpoint(fields[2]) {
            continue;
        }
        if rules.len() == MAX_REVERSE_RULES {
            break;
        }
        rules.push(ReverseRule {
            remote: fields[1].to_owned(),
            local: fields[2].to_owned(),
        });
    }
    rules
}

/// Takes one complete length-prefixed frame from the front of `pending`, if there is one.
fn take_frame(pending: &mut Vec<u8>) -> Result<Option<Vec<u8>>, AdbError> {
    if pending.len() < 4 {
        return Ok(None);
    }
    let prefix = [pending[0], pending[1], pending[2], pending[3]];
    let length = parse_length(prefix)?;
    if pending.len() < 4 + length {
        return Ok(None);
    }
    let frame = pending[4..4 + length].to_vec();
    pending.drain(..4 + length);
    Ok(Some(frame))
}

/// One connection to the adb server with a deadline for everything read from it.
struct Connection {
    stream: TcpStream,
    deadline: Instant,
}

impl Connection {
    fn open(address: &SocketAddr, timeout: Duration) -> Result<Self, AdbError> {
        let stream = TcpStream::connect_timeout(address, timeout).map_err(map_io)?;
        stream.set_nodelay(true).map_err(map_io)?;
        stream.set_write_timeout(Some(timeout)).map_err(map_io)?;
        Ok(Self {
            stream,
            deadline: Instant::now() + timeout,
        })
    }

    fn send(&mut self, service: &str) -> Result<(), AdbError> {
        let frame = encode_request(service)?;
        self.stream.write_all(&frame).map_err(map_io)
    }

    fn request(&mut self, service: &str) -> Result<(), AdbError> {
        self.send(service)?;
        read_status(self)
    }
}

impl Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(buffer)
    }
}

/// Smart-socket client for the adb server on `127.0.0.1:<port>`.
#[derive(Debug, Clone)]
pub struct WireClient {
    address: SocketAddr,
    timeout: Duration,
    stop: Option<Arc<AtomicBool>>,
}

impl WireClient {
    /// Client with the normal 15 s deadline per exchange.
    pub fn new(port: u16) -> Self {
        Self::with_timeout(port, NORMAL_TIMEOUT)
    }

    /// Client with its own deadline per exchange (5 s during cleanup).
    pub fn with_timeout(port: u16, timeout: Duration) -> Self {
        Self {
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            timeout: timeout.max(Duration::from_millis(1)),
            stop: None,
        }
    }

    /// Makes `track_devices` return `Ok(())` soon after `stop` becomes true.
    pub fn with_stop_flag(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// The server port this client talks to.
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    fn connect(&self) -> Result<Connection, AdbError> {
        Connection::open(&self.address, self.timeout)
    }

    fn host_query(&self, service: &str) -> Result<Vec<u8>, AdbError> {
        let mut connection = self.connect()?;
        connection.request(service)?;
        read_block(&mut connection, MAX_BLOCK)
    }

    fn transport(&self, serial: &str) -> Result<Connection, AdbError> {
        if !commands::is_valid_serial(serial) {
            return Err(protocol("serial fails the grammar"));
        }
        let mut connection = self.connect()?;
        connection.request(&format!("host:transport:{serial}"))?;
        Ok(connection)
    }

    fn stop_requested(&self) -> bool {
        match &self.stop {
            Some(flag) => flag.load(Ordering::SeqCst),
            None => false,
        }
    }
}

impl AdbBackend for WireClient {
    fn server_version(&mut self) -> Result<u32, AdbError> {
        let block = self.host_query("host:version")?;
        parse_version(&block)
    }

    fn devices(&mut self) -> Result<Vec<DeviceInfo>, AdbError> {
        let block = self.host_query("host:devices-l")?;
        Ok(devices::parse_device_list(&block))
    }

    /// A server that passes the version check can still be too old for the long device
    /// list: it answers `FAIL`, and this returns [`AdbError::Refused`] before `on_change`
    /// was ever called. The caller then polls [`AdbBackend::devices`] instead.
    fn track_devices(&mut self, on_change: DeviceListCallback<'_>) -> Result<(), AdbError> {
        let mut connection = self.connect()?;
        connection.request("host:track-devices-l")?;
        let stream = connection.stream;
        stream.set_read_timeout(Some(TRACK_POLL)).map_err(map_io)?;
        let mut reader = &stream;
        let mut pending: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut last_progress = Instant::now();
        loop {
            while let Some(frame) = take_frame(&mut pending)? {
                if !on_change(devices::parse_device_list(&frame)) {
                    return Ok(());
                }
            }
            if self.stop_requested() {
                return Ok(());
            }
            match reader.read(&mut chunk) {
                Ok(0) => return Err(protocol("the server closed the device tracker")),
                Ok(count) => {
                    pending.extend_from_slice(&chunk[..count]);
                    last_progress = Instant::now();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => match map_io(error) {
                    AdbError::Timeout => {
                        let stalled = last_progress.elapsed() > self.timeout;
                        if !pending.is_empty() && stalled {
                            return Err(AdbError::Timeout);
                        }
                    }
                    other => return Err(other),
                },
            }
        }
    }

    fn reverse_list(&mut self, serial: &str) -> Result<Vec<ReverseRule>, AdbError> {
        let mut connection = self.transport(serial)?;
        connection.request("reverse:list-forward")?;
        let block = read_block(&mut connection, MAX_BLOCK)?;
        Ok(parse_reverse_list(&block))
    }

    fn reverse_add(&mut self, serial: &str, port: u16) -> Result<(), AdbError> {
        if port == 0 {
            return Err(protocol("port 0 cannot be forwarded"));
        }
        let mut connection = self.transport(serial)?;
        // `norebind`: a port that another tool bound in the meantime is refused by the
        // phone instead of being taken over silently.
        // The first status is the service being opened, the second is the rule itself.
        connection.request(&format!("reverse:forward:norebind:tcp:{port};tcp:{port}"))?;
        read_status(&mut connection)
    }

    fn reverse_remove(&mut self, serial: &str, port: u16) -> Result<(), AdbError> {
        if port == 0 {
            return Err(protocol("port 0 cannot be forwarded"));
        }
        let mut connection = self.transport(serial)?;
        connection.request(&format!("reverse:killforward:tcp:{port}"))?;
        read_status(&mut connection)
    }

    fn shell(&mut self, serial: &str, command: &str) -> Result<ShellOutput, AdbError> {
        if !commands::is_template(command) {
            return Err(protocol("shell command is not a fixed template"));
        }
        let mut connection = self.transport(serial)?;
        connection.request(&format!("shell:{command}"))?;
        let raw = read_until_eof(&mut connection, MAX_SHELL_OUTPUT)?;
        Ok(split_shell_output(&raw))
    }

    fn kill_server(&mut self) -> Result<(), AdbError> {
        let mut connection = self.connect()?;
        connection.send("host:kill")?;
        // A server that exits before answering has still done what was asked.
        match read_status(&mut connection) {
            Err(AdbError::Io(error)) if is_closed(&error) => Ok(()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn request_frames() {
        let frame = encode_request("host:version").expect("valid");
        assert_eq!(frame, b"000chost:version");
        assert!(encode_request("").is_err());
        assert!(encode_request(&"x".repeat(MAX_REQUEST + 1)).is_err());
        assert!(encode_request(&"x".repeat(MAX_REQUEST)).is_ok());
    }

    #[test]
    fn status_okay_and_fail() {
        let mut okay = Cursor::new(b"OKAY".to_vec());
        assert!(read_status(&mut okay).is_ok());

        let mut fail = Cursor::new(b"FAIL0010device not found".to_vec());
        let Err(AdbError::Refused(message)) = read_status(&mut fail) else {
            panic!("a FAIL answer must be a refusal");
        };
        assert_eq!(message, "device not found");

        let mut garbage = Cursor::new(b"HTTP/1.1 200 OK".to_vec());
        let result = read_status(&mut garbage);
        assert!(matches!(result, Err(AdbError::Protocol(_))));

        let mut short = Cursor::new(b"OK".to_vec());
        let result = read_status(&mut short);
        assert!(matches!(result, Err(AdbError::Io(_))));
    }

    #[test]
    fn blocks_are_bounded() {
        let mut block = Cursor::new(b"0004abcd".to_vec());
        let content = read_block(&mut block, 4).expect("fits");
        assert_eq!(content, b"abcd");

        let mut too_long = Cursor::new(b"0005abcde".to_vec());
        let result = read_block(&mut too_long, 4);
        assert!(matches!(result, Err(AdbError::Protocol(_))));

        let mut not_hex = Cursor::new(b"00zzabcd".to_vec());
        let result = read_block(&mut not_hex, 64);
        assert!(matches!(result, Err(AdbError::Protocol(_))));

        let mut truncated = Cursor::new(b"0008abcd".to_vec());
        let result = read_block(&mut truncated, 64);
        assert!(matches!(result, Err(AdbError::Io(_))));
    }

    #[test]
    fn output_is_bounded() {
        let mut small = Cursor::new(vec![b'a'; 100]);
        let output = read_until_eof(&mut small, 100).expect("fits");
        assert_eq!(output.len(), 100);

        let mut large = Cursor::new(vec![b'a'; 101]);
        let result = read_until_eof(&mut large, 100);
        assert!(matches!(result, Err(AdbError::Protocol(_))));
    }

    #[test]
    fn messages_are_sanitized() {
        assert_eq!(sanitize_message(b"closed"), "closed");
        assert_eq!(sanitize_message(b"a\x1b[31mb\n"), "a?[31mb?");
        assert_eq!(sanitize_message(&[0xff, b'x']), "?x");
        assert_eq!(sanitize_message(&[b'y'; 1000]).len(), MAX_MESSAGE);
    }

    #[test]
    fn shell_marker_is_parsed() {
        let output = split_shell_output(b"2\n__pulso_rc=0\n");
        assert_eq!(output.stdout, "2\n");
        assert_eq!(output.exit_code, Some(0));

        let output = split_shell_output(b"Error: no such thing\r\n__pulso_rc=255\r\n");
        assert_eq!(output.stdout, "Error: no such thing\r\n");
        assert_eq!(output.exit_code, Some(255));

        let output = split_shell_output(b"no newline__pulso_rc=1");
        assert_eq!(output.stdout, "no newline");
        assert_eq!(output.exit_code, Some(1));

        let output = split_shell_output(b"__pulso_rc=0\n");
        assert_eq!(output.stdout, "");
        assert_eq!(output.exit_code, Some(0));
    }

    #[test]
    fn missing_or_bad_marker_is_a_failure() {
        assert_eq!(split_shell_output(b"").exit_code, None);
        assert_eq!(split_shell_output(b"2\n").exit_code, None);
        assert_eq!(split_shell_output(b"__pulso_rc=\n").exit_code, None);
        assert_eq!(split_shell_output(b"__pulso_rc=abc\n").exit_code, None);
        assert_eq!(split_shell_output(b"__pulso_rc=0 extra\n").exit_code, None);
        assert_eq!(split_shell_output(b"__pulso_rc=1234\n").exit_code, None);
        assert_eq!(split_shell_output(b"__pulso_rc=-1\n").exit_code, None);
        let output = split_shell_output(b"text\n__pulso_rc=x\n");
        assert_eq!(output.stdout, "text\n__pulso_rc=x\n");
    }

    #[test]
    fn only_the_last_marker_counts() {
        let output = split_shell_output(b"__pulso_rc=0\nmore\n__pulso_rc=7\n");
        assert_eq!(output.stdout, "__pulso_rc=0\nmore\n");
        assert_eq!(output.exit_code, Some(7));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version(b"0029").expect("valid"), 41);
        assert_eq!(parse_version(b"29").expect("valid"), 41);
        assert!(parse_version(b"").is_err());
        assert!(parse_version(b"zz").is_err());
        assert!(parse_version(b"+029").is_err());
        assert!(parse_version(b"000000029").is_err());
    }

    #[test]
    fn reverse_lists() {
        let block = b"(reverse) tcp:8080 tcp:8080\nUsbFfs localabstract:x tcp:9000\n";
        let rules = parse_reverse_list(block);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].remote, "tcp:8080");
        assert_eq!(rules[0].local, "tcp:8080");
        assert_eq!(rules[1].remote, "localabstract:x");
        assert_eq!(rules[1].local, "tcp:9000");

        assert!(parse_reverse_list(b"").is_empty());
        assert!(parse_reverse_list(b"only two\n").is_empty());
        assert!(parse_reverse_list(b"a b c d\n").is_empty());
    }

    #[test]
    fn reverse_list_is_capped() {
        let mut block = Vec::new();
        for index in 0..MAX_REVERSE_RULES + 10 {
            let line = format!("x tcp:{index} tcp:{index}\n");
            block.extend_from_slice(line.as_bytes());
        }
        assert_eq!(parse_reverse_list(&block).len(), MAX_REVERSE_RULES);
    }

    #[test]
    fn frames_are_taken_one_at_a_time() {
        let mut pending = b"0003abc0002de00".to_vec();
        let first = take_frame(&mut pending).expect("ok");
        assert_eq!(first, Some(b"abc".to_vec()));
        let second = take_frame(&mut pending).expect("ok");
        assert_eq!(second, Some(b"de".to_vec()));
        let third = take_frame(&mut pending).expect("ok");
        assert_eq!(third, None);
        assert_eq!(pending, b"00");

        let mut empty_frame = b"0000".to_vec();
        let frame = take_frame(&mut empty_frame).expect("ok");
        assert_eq!(frame, Some(Vec::new()));

        let mut bad = b"zzzz".to_vec();
        assert!(take_frame(&mut bad).is_err());
    }
}

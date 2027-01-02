//! Localhost HTTP server: `/`, `/index.html` and `/api/stats` on `127.0.0.1` and `[::1]`
//! (plan section 3.6).
//!
//! One accept thread per listener hands connections to four workers through a queue of 16.
//! A worker reads the request head (8 KB, 2 s per read), asks `policy` what to do, writes one
//! response and closes: no bodies, no keep-alive. Everything about one connection has to be
//! over 3 s after it was accepted, so a slow client cannot hold a worker.

pub mod client;
pub mod csp;
pub mod listen;
pub mod policy;
pub mod request;
pub mod response;

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::http::listen::BoundListeners;
use crate::http::policy::{Route, Verdict};
use crate::http::request::{HeadError, HeaderValue, ParseError};
use crate::http::response::Reply;
use crate::publish::StatsCell;

/// Worker threads that answer requests.
pub const WORKERS: usize = 4;

/// Accepted connections that may wait for a worker; more are closed at once.
pub const QUEUE_LEN: usize = 16;

/// Largest request head (request line and headers) in bytes.
pub const HEAD_LIMIT: usize = 8192;

/// Most headers in one request.
pub const MAX_HEADERS: usize = 64;

/// Longest wait of a single socket read or write. A connection that sends nothing holds a
/// worker this long, so a program on this PC that keeps opening idle connections can delay
/// the dashboard (it cannot read or change anything); a known residual of plan 3.6.
pub const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Longest life of a connection, from accept to the last byte of the response.
pub const DEADLINE: Duration = Duration::from_secs(3);

/// Shortest time a response is given to leave, even when the deadline has already passed.
const WRITE_GRACE: Duration = Duration::from_millis(250);

/// After the response, how long the worker waits for the client to close its side. Closing
/// first, with unread bytes left, would reset the connection and could destroy the response.
const LINGER: Duration = Duration::from_millis(500);

/// Most bytes thrown away while waiting for the client to close.
const LINGER_BYTES: usize = 64 * 1024;

/// Pause after a failed `accept`, so a persistent error cannot spin a core.
const ACCEPT_RETRY: Duration = Duration::from_millis(50);

/// How long `ServerHandle::stop` waits to wake an accept thread.
const WAKE_TIMEOUT: Duration = Duration::from_secs(1);

/// How long `ServerHandle::stop` waits for an accept thread that needed no wake-up to end.
const END_TIMEOUT: Duration = Duration::from_millis(500);

/// Server switches that are not part of the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerOptions {
    /// Send the `Content-Security-Policy` header with the page.
    pub page_csp: bool,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            page_csp: response::PAGE_CSP_ENABLED,
        }
    }
}

/// What the server knows about the requests for `/api/stats` it has answered. This is a hint
/// for the status text ("showing on your phone"); a client can fake it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PollStats {
    /// Answered requests for `/api/stats`.
    pub total: u64,
    /// Those whose `User-Agent` names Android.
    pub android: u64,
    /// When the latest one was answered.
    pub last: Option<Instant>,
    /// When the latest one from an Android browser was answered.
    pub last_android: Option<Instant>,
}

struct Shared {
    port: u16,
    has_ipv6: bool,
    cell: StatsCell,
    options: ServerOptions,
    polls: Mutex<PollStats>,
    stop: AtomicBool,
}

struct Job {
    stream: TcpStream,
    accepted: Instant,
}

struct Acceptor {
    address: SocketAddr,
    thread: JoinHandle<()>,
}

/// A running server; `stop` shuts it down.
pub struct ServerHandle {
    shared: Arc<Shared>,
    acceptors: Vec<Acceptor>,
    workers: Vec<JoinHandle<()>>,
}

impl ServerHandle {
    /// The port the server listens on.
    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// False when only `127.0.0.1` is served because this machine has no IPv6 loopback.
    pub fn has_ipv6(&self) -> bool {
        self.shared.has_ipv6
    }

    /// The `/api/stats` requests answered so far.
    pub fn polls(&self) -> PollStats {
        *lock(&self.shared.polls)
    }

    /// Stops accepting, lets the workers finish the connections they hold and waits for the
    /// threads to end.
    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let mut all_joined = true;
        for acceptor in self.acceptors {
            // The accept thread is blocked in `accept`: one connection wakes it up.
            // When a client got there first, the thread has already left and closed its
            // listener: the wake-up connection is refused and the thread ends by itself.
            let woken = TcpStream::connect_timeout(&acceptor.address, WAKE_TIMEOUT);
            if woken.is_ok() || ends_soon(&acceptor.thread) {
                let _ = acceptor.thread.join();
            } else {
                all_joined = false;
                log::warn!("an HTTP accept thread could not be woken up");
            }
        }
        // The workers end when every accept thread has dropped its end of the queue.
        if all_joined {
            for worker in self.workers {
                let _ = worker.join();
            }
        }
    }
}

/// Starts the accept threads and the workers on listeners that are already bound.
pub fn serve(
    listeners: BoundListeners,
    cell: StatsCell,
    options: ServerOptions,
) -> io::Result<ServerHandle> {
    let shared = Arc::new(Shared {
        port: listeners.port(),
        has_ipv6: listeners.has_ipv6(),
        cell,
        options,
        polls: Mutex::new(PollStats::default()),
        stop: AtomicBool::new(false),
    });
    let (sender, receiver) = mpsc::sync_channel::<Job>(QUEUE_LEN);
    let receiver = Arc::new(Mutex::new(receiver));
    let mut workers = Vec::with_capacity(WORKERS);
    for index in 0..WORKERS {
        let shared = Arc::clone(&shared);
        let receiver = Arc::clone(&receiver);
        let builder = thread::Builder::new().name(format!("pulso-http-{index}"));
        workers.push(builder.spawn(move || worker_loop(&shared, &receiver))?);
    }
    let mut acceptors = Vec::new();
    for listener in listeners.into_listeners() {
        let address = listener.local_addr()?;
        let shared = Arc::clone(&shared);
        let sender = sender.clone();
        let builder = thread::Builder::new().name("pulso-http-accept".to_string());
        let thread = builder.spawn(move || accept_loop(&listener, &shared, &sender))?;
        acceptors.push(Acceptor { address, thread });
    }
    Ok(ServerHandle {
        shared,
        acceptors,
        workers,
    })
}

/// True when `thread` has ended, or ends within `END_TIMEOUT`.
fn ends_soon(thread: &JoinHandle<()>) -> bool {
    let give_up = Instant::now() + END_TIMEOUT;
    while !thread.is_finished() {
        if Instant::now() >= give_up {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn accept_loop(listener: &TcpListener, shared: &Shared, sender: &SyncSender<Job>) {
    loop {
        let result = listener.accept();
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let stream = match result {
            Ok((stream, _peer)) => stream,
            Err(error) => {
                log::debug!("accept failed: {error}");
                thread::sleep(ACCEPT_RETRY);
                continue;
            }
        };
        let job = Job {
            stream,
            accepted: Instant::now(),
        };
        match sender.try_send(job) {
            Ok(()) => {}
            // Dropping the job closes the connection.
            Err(TrySendError::Full(_)) => log::debug!("connection queue full"),
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
}

fn next_job(receiver: &Mutex<Receiver<Job>>) -> Option<Job> {
    let queue = lock(receiver);
    queue.recv().ok()
}

fn worker_loop(shared: &Shared, receiver: &Mutex<Receiver<Job>>) {
    while let Some(job) = next_job(receiver) {
        let outcome = catch_unwind(AssertUnwindSafe(|| handle_connection(shared, job)));
        if outcome.is_err() {
            log::error!("an HTTP worker recovered from a failure");
        }
    }
}

fn handle_connection(shared: &Shared, job: Job) {
    let deadline = job.accepted + DEADLINE;
    let mut stream = job.stream;
    let _ = stream.set_nodelay(true);
    let mut head = Vec::with_capacity(1024);
    let outcome = request::read_head(&mut stream, deadline, &mut head);
    // A HEAD request gets no body on any status, also when its head never became complete.
    let head_only = request::is_head_request(&head);
    let bytes = match outcome {
        Ok(()) => respond(shared, &head),
        Err(HeadError::TimedOut) => response::encode(&Reply::timeout(), head_only),
        Err(HeadError::TooLarge) => response::encode(&Reply::too_large(), head_only),
        Err(HeadError::Closed | HeadError::Io) => return,
    };
    send(stream, &bytes, deadline);
}

/// Builds the whole response for a complete request head.
fn respond(shared: &Shared, bytes: &[u8]) -> Vec<u8> {
    let head = match request::parse_head(bytes) {
        Ok(head) => head,
        Err(ParseError::TooManyHeaders) => {
            let head_only = request::is_head_request(bytes);
            return response::encode(&Reply::too_large(), head_only);
        }
        // The method is not known here, so the text is sent.
        Err(ParseError::Malformed) => return response::encode(&Reply::bad_request(), false),
    };
    let head_only = head.method == "HEAD";
    match policy::decide(&head, shared.port) {
        Verdict::Serve(Route::Stats) => {
            record_poll(shared, head.user_agent);
            let body = shared.cell.get();
            response::encode(&Reply::json(body.as_bytes()), head_only)
        }
        Verdict::Serve(Route::Page) => {
            let page_policy = shared.options.page_csp.then(csp::page_csp);
            let reply = Reply::page(crate::INDEX_HTML, page_policy);
            response::encode(&reply, head_only)
        }
        Verdict::Serve(Route::Sky(photo)) => response::encode(&Reply::photo(photo), head_only),
        Verdict::Reject(rejection) => response::encode(&Reply::rejection(rejection), head_only),
    }
}

fn record_poll(shared: &Shared, user_agent: HeaderValue<'_>) {
    let android = match user_agent {
        HeaderValue::One(value) => contains(value, b"Android"),
        HeaderValue::Absent | HeaderValue::Repeated => false,
    };
    let now = Some(Instant::now());
    let mut polls = lock(&shared.polls);
    polls.total += 1;
    polls.last = now;
    if android {
        polls.android += 1;
        polls.last_android = now;
    }
}

/// Writes all of `bytes` and returns true, or gives up at `deadline` and returns false. The
/// first write gets at least `WRITE_GRACE`, so a response to a request that used up the whole
/// deadline (408) can still leave; every later write only gets the time that is left.
fn write_until(stream: &mut TcpStream, bytes: &[u8], deadline: Instant) -> bool {
    let mut rest = bytes;
    let mut least = WRITE_GRACE;
    while !rest.is_empty() {
        let left = request::time_left(deadline).unwrap_or(Duration::ZERO);
        let timeout = left.max(least).min(IO_TIMEOUT);
        least = Duration::ZERO;
        if timeout.is_zero() {
            return false;
        }
        if stream.set_write_timeout(Some(timeout)).is_err() {
            return false;
        }
        match stream.write(rest) {
            Ok(0) => return false,
            Ok(count) => rest = &rest[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|part| part == needle)
}

/// Writes the response, then closes in the order that lets the client read all of it.
fn send(mut stream: TcpStream, bytes: &[u8], deadline: Instant) {
    if !write_until(&mut stream, bytes, deadline) {
        return;
    }
    if stream.shutdown(Shutdown::Write).is_err() {
        return;
    }
    let end = Instant::now() + LINGER;
    let mut scratch = [0u8; 1024];
    let mut discarded = 0;
    while discarded < LINGER_BYTES {
        let left = match request::time_left(end) {
            Some(left) => left,
            None => break,
        };
        if stream.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(count) => discarded += count,
        }
    }
}

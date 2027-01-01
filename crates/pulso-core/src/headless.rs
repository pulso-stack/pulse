//! `run_headless`: server + collector + phone loop without any UI. Shared by `pulso --headless`
//! and `pulso-headless`, so it lives in the one crate both binaries depend on; the metrics source
//! and the phone loop are handed in as trait objects because their crates depend on this one.
//!
//! `start` does the same work and returns as soon as everything runs, for callers that need
//! the chosen port (to show it, or to store it as `last_port`).

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};

use crate::config::Config;
use crate::error::CoreError;
use crate::http::listen;
use crate::http::{self, PollStats, ServerHandle, ServerOptions};
use crate::publish::StatsCell;
use crate::sampler::{STOP_POLL, Sampler, spawn_collector};
use crate::status::{AppStatus, StatusSender};

/// Shared flag that asks every worker to stop; set it to true to shut down.
pub type StopFlag = std::sync::Arc<std::sync::atomic::AtomicBool>;

/// The phone-side loop (track devices, reverse, stay awake, landscape, open page, restore);
/// implemented in `pulso-adb`.
pub trait PhoneService: Send {
    /// Runs until `stop` is set; `port` is the port the HTTP server listens on.
    fn run(&mut self, port: u16, status: &StatusSender, stop: &StopFlag);
}

/// Everything `run_headless` needs from its caller.
pub struct HeadlessParts {
    /// Settings, after command-line overrides.
    pub config: Config,
    /// Metrics source.
    pub sampler: Box<dyn Sampler>,
    /// Phone loop; `None` serves the dashboard on this PC only.
    pub phone: Option<Box<dyn PhoneService>>,
    /// Where status changes are reported.
    pub status: StatusSender,
    /// Set to true to make `run_headless` return.
    pub stop: StopFlag,
}

/// The running server, collector and optional phone loop.
pub struct Running {
    stop: StopFlag,
    server: ServerHandle,
    collector: JoinHandle<()>,
    phone: Option<JoinHandle<()>>,
}

impl Running {
    /// The port the dashboard is served on.
    pub fn port(&self) -> u16 {
        self.server.port()
    }

    /// False when only `127.0.0.1` is served because this machine has no IPv6 loopback.
    pub fn has_ipv6(&self) -> bool {
        self.server.has_ipv6()
    }

    /// The `/api/stats` requests answered so far (a hint for "showing on your phone").
    pub fn polls(&self) -> PollStats {
        self.server.polls()
    }

    /// Blocks until the stop flag is set, then shuts everything down.
    pub fn wait(self) {
        while !self.stop.load(Ordering::SeqCst) {
            thread::sleep(STOP_POLL);
        }
        self.finish();
    }

    /// Sets the stop flag and shuts everything down.
    pub fn shutdown(self) {
        self.stop.store(true, Ordering::SeqCst);
        self.finish();
    }

    /// Shutdown order of plan 3.3: stop accepting, let the phone loop restore the phone, stop
    /// the collector.
    fn finish(self) {
        self.server.stop();
        if let Some(phone) = self.phone {
            let _ = phone.join();
        }
        let _ = self.collector.join();
        log::info!("Pulso: stopped.");
    }
}

/// Binds both loopbacks, starts the collector, the HTTP workers and the optional phone loop,
/// and returns while they run.
pub fn start(parts: HeadlessParts) -> Result<Running, CoreError> {
    let status = parts.status;
    let stop = parts.stop;
    let _ = status.send(AppStatus::Starting);
    parts.config.validate()?;
    let ports = listen::candidates(parts.config.port, parts.config.last_port);
    let listeners = match listen::bind_first_free(&ports) {
        Ok(listeners) => listeners,
        Err(error) => {
            let _ = status.send(AppStatus::PcPortsTaken);
            return Err(CoreError::Port(error));
        }
    };
    let port = listeners.port();
    let cell = StatsCell::new();
    let server = http::serve(listeners, cell.clone(), ServerOptions::default())?;
    let collector = match spawn_collector(parts.sampler, cell, Arc::clone(&stop)) {
        Ok(collector) => collector,
        Err(error) => {
            server.stop();
            return Err(CoreError::Io(error));
        }
    };
    log::info!("Pulso: server at http://localhost:{port}/");
    let phone = match parts.phone {
        Some(service) => {
            let spawned = spawn_phone(service, port, status, Arc::clone(&stop));
            spawned.ok()
        }
        None => {
            let _ = status.send(AppStatus::PcOnly);
            None
        }
    };
    Ok(Running {
        stop,
        server,
        collector,
        phone,
    })
}

/// Runs the HTTP server, the collector and the optional phone loop until `stop` is set.
pub fn run_headless(parts: HeadlessParts) -> Result<(), CoreError> {
    start(parts)?.wait();
    Ok(())
}

fn spawn_phone(
    mut service: Box<dyn PhoneService>,
    port: u16,
    status: StatusSender,
    stop: StopFlag,
) -> io::Result<JoinHandle<()>> {
    let builder = thread::Builder::new().name("pulso-phone".to_string());
    builder.spawn(move || service.run(port, &status, &stop))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PortSetting;
    use crate::http::client::{self, LoopbackUrl};
    use crate::model::{Cpu, Net, Ram, Stats};
    use crate::status::{StatusReceiver, status_channel};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    struct Fixed;

    impl Sampler for Fixed {
        fn sample(&mut self, tick: u64) -> Stats {
            Stats {
                ready: true,
                time: format!("2026-01-01T00:00:{:02}", tick % 60),
                host: "TEST".to_string(),
                uptime: Some(1),
                cpu: Cpu {
                    total: Some(1.0),
                    cores: Vec::new(),
                },
                ram: Ram { used: 1, total: 2 },
                disks: Vec::new(),
                net: Net { down: 0, up: 0 },
                gpu: None,
                error: None,
                ai: None,
                processes: None,
                hidden: Vec::new(),
                theme: Default::default(),
                order: Default::default(),
                clock_shape: Default::default(),
                ai_shape: crate::model::Shape::Wide,
                boxes: Default::default(),
                weather: None,
            }
        }
    }

    struct Waiting;

    impl PhoneService for Waiting {
        fn run(&mut self, _port: u16, status: &StatusSender, stop: &StopFlag) {
            let _ = status.send(AppStatus::NoPhone);
            while !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn test_parts(phone: Option<Box<dyn PhoneService>>, status: StatusSender) -> HeadlessParts {
        let config = Config {
            port: PortSetting::Fixed(free_port()),
            ..Config::default()
        };
        HeadlessParts {
            config,
            sampler: Box::new(Fixed),
            phone,
            status,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    fn free_port() -> u16 {
        listen::bind_ephemeral().unwrap().port()
    }

    /// Starts on a port that was free a moment ago. Another test may take that port before
    /// the bind, so a taken port is tried again with a new one and a new status channel.
    fn start_on_a_free_port(with_phone: bool) -> (Running, StatusReceiver) {
        let mut attempt = 1;
        loop {
            let (status, statuses) = status_channel();
            let phone: Option<Box<dyn PhoneService>> = match with_phone {
                true => Some(Box::new(Waiting)),
                false => None,
            };
            match start(test_parts(phone, status)) {
                Ok(running) => return (running, statuses),
                Err(CoreError::Port(_)) if attempt < 5 => attempt += 1,
                Err(error) => panic!("start failed: {error}"),
            }
        }
    }

    fn fetch_stats(port: u16) -> String {
        let url = LoopbackUrl::parse(&format!("http://localhost:{port}/api/stats")).unwrap();
        let give_up = Instant::now() + Duration::from_secs(10);
        loop {
            let response = client::get(&url, Duration::from_secs(5)).unwrap();
            let body = String::from_utf8(response.body).unwrap();
            if body.contains("\"ready\":true") || Instant::now() > give_up {
                return body;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn serves_this_pc_only_without_a_phone_service() {
        let (running, statuses) = start_on_a_free_port(false);
        assert!(fetch_stats(running.port()).contains("\"host\":\"TEST\""));
        assert!(running.polls().total >= 1);
        running.shutdown();
        let seen: Vec<AppStatus> = statuses.try_iter().collect();
        assert_eq!(seen, [AppStatus::Starting, AppStatus::PcOnly]);
    }

    #[test]
    fn runs_the_phone_service_until_stopped() {
        let (running, statuses) = start_on_a_free_port(true);
        let port = running.port();
        assert!(fetch_stats(port).contains("\"ready\":true"));
        running.shutdown();
        let seen: Vec<AppStatus> = statuses.try_iter().collect();
        assert_eq!(seen, [AppStatus::Starting, AppStatus::NoPhone]);
        // The port is free again once everything has stopped.
        let again = listen::bind_loopback(port);
        assert!(again.is_ok());
    }

    #[test]
    fn a_taken_port_is_reported() {
        let holder = listen::bind_ephemeral().unwrap();
        let (status, statuses) = status_channel();
        let mut parts = test_parts(None, status);
        parts.config.port = PortSetting::Fixed(holder.port());
        let result = start(parts);
        assert!(matches!(result, Err(CoreError::Port(_))));
        let seen: Vec<AppStatus> = statuses.try_iter().collect();
        assert_eq!(seen, [AppStatus::Starting, AppStatus::PcPortsTaken]);
    }

    #[test]
    fn invalid_settings_are_refused() {
        let (status, _statuses) = status_channel();
        let mut parts = test_parts(None, status);
        parts.config.port = PortSetting::Fixed(80);
        let result = start(parts);
        assert!(matches!(result, Err(CoreError::InvalidConfig(_))));
    }
}

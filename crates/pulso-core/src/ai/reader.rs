//! Reads the AI folder for `/api/stats`. The collector calls it once per tick (1 s), so a state
//! the hook writes reaches the phone, which polls every second, within about 2 s.
//!
//! A session is shown for a limited time after it entered its state, because a terminal that is
//! closed or killed sends no `SessionEnd`: `working` for 6 h, `waiting` for 2 h, `done` and
//! `idle` for 1 h. Sessions waiting for the user come first.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::state::{self, SessionFile};
use super::{SHORT_ID_LEN, unix_now};
use crate::model::{Ai, AiSession, AiState, Stats};
use crate::sampler::Sampler;

/// Most sessions sent to the page.
pub const MAX_SESSIONS: usize = 6;

/// How long a session stays on the page after it entered `state`, in seconds.
pub fn shown_for(state: AiState) -> u64 {
    match state {
        AiState::Working => 6 * 3600,
        AiState::Waiting => 2 * 3600,
        AiState::Done | AiState::Idle => 3600,
    }
}

fn rank(state: AiState) -> u8 {
    match state {
        AiState::Waiting => 0,
        AiState::Working => 1,
        AiState::Done => 2,
        AiState::Idle => 3,
    }
}

/// Which AI features are on in Pulso's settings, shared by the window and the collector. Data
/// of a feature that is off is never shown, even if a hook that is still configured somewhere
/// wrote it.
#[derive(Debug)]
pub struct AiSwitches {
    waiting: AtomicBool,
}

impl AiSwitches {
    /// Switches with "Show when Claude Code is waiting" set to `waiting`.
    pub fn new(waiting: bool) -> Arc<Self> {
        Arc::new(Self {
            waiting: AtomicBool::new(waiting),
        })
    }

    /// "Show when Claude Code is waiting" is on.
    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::SeqCst)
    }

    /// Turns "Show when Claude Code is waiting" on or off.
    pub fn set_waiting(&self, on: bool) {
        self.waiting.store(on, Ordering::SeqCst);
    }
}

/// Reads the state files of one folder.
#[derive(Debug, Clone)]
pub struct AiReader {
    dir: PathBuf,
    switches: Arc<AiSwitches>,
}

impl AiReader {
    /// A reader of `dir` (the folder does not need to exist) with every feature on.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            switches: AiSwitches::new(true),
        }
    }

    /// Follows `switches` instead.
    pub fn with_switches(mut self, switches: Arc<AiSwitches>) -> Self {
        self.switches = switches;
        self
    }

    /// The folder read.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The `ai` section at time `now` (Unix seconds); `None` when nothing is to be shown.
    pub fn read(&self, now: u64) -> Option<Ai> {
        if !self.switches.waiting() {
            return None;
        }
        summarize(state::read_all(&self.dir), now)
    }
}

/// Turns state files into the `ai` section: drops expired sessions, orders and caps the rest.
pub fn summarize(files: Vec<SessionFile>, now: u64) -> Option<Ai> {
    let mut sessions: Vec<AiSession> = files
        .into_iter()
        .filter_map(|file| {
            // A `since` in the future (a clock moved back) counts as just now.
            let age = now.saturating_sub(file.since);
            (age <= shown_for(file.state)).then(|| AiSession {
                tool: file.tool,
                id: file.session.chars().take(SHORT_ID_LEN).collect(),
                state: file.state,
                age,
            })
        })
        .collect();
    if sessions.is_empty() {
        return None;
    }
    sessions.sort_by(|a, b| {
        let by_rank = rank(a.state).cmp(&rank(b.state));
        by_rank.then(a.age.cmp(&b.age)).then(a.id.cmp(&b.id))
    });
    sessions.truncate(MAX_SESSIONS);
    Some(Ai { sessions })
}

/// A sampler that adds the `ai` section to every sample of another one.
pub struct WithAi {
    inner: Box<dyn Sampler>,
    reader: AiReader,
}

impl Sampler for WithAi {
    fn sample(&mut self, tick: u64) -> Stats {
        let mut stats = self.inner.sample(tick);
        stats.ai = self.reader.read(unix_now());
        stats
    }
}

/// Wraps `inner` so its samples carry what `reader` finds.
pub fn with_reader(inner: Box<dyn Sampler>, reader: AiReader) -> Box<dyn Sampler> {
    Box::new(WithAi { inner, reader })
}

/// Wraps `inner` so its samples carry the sessions found in `dir` (every feature on).
pub fn with_ai(inner: Box<dyn Sampler>, dir: impl Into<PathBuf>) -> Box<dyn Sampler> {
    with_reader(inner, AiReader::new(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AiTool, Cpu, Net, Ram};
    use std::fs;

    fn file(session: &str, state: AiState, since: u64) -> SessionFile {
        SessionFile {
            tool: AiTool::Claude,
            session: session.to_string(),
            state,
            since,
        }
    }

    #[test]
    fn nothing_to_show_is_none() {
        assert_eq!(summarize(Vec::new(), 100), None);
        let expired = vec![file("a", AiState::Done, 0)];
        assert_eq!(summarize(expired, 3601), None);
    }

    #[test]
    fn sessions_expire_by_state() {
        let now = 100_000;
        let files = vec![
            file("working", AiState::Working, now - 6 * 3600),
            file("working-old", AiState::Working, now - 6 * 3600 - 1),
            file("waiting", AiState::Waiting, now - 2 * 3600),
            file("waiting-old", AiState::Waiting, now - 2 * 3600 - 1),
            file("done", AiState::Done, now - 3600),
            file("idle-old", AiState::Idle, now - 3601),
        ];
        let ai = summarize(files, now).unwrap();
        let ids: Vec<&str> = ai.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["waiting", "working", "done"]);
    }

    #[test]
    fn waiting_comes_first_then_newest() {
        let files = vec![
            file("idle", AiState::Idle, 90),
            file("done", AiState::Done, 95),
            file("work-old", AiState::Working, 10),
            file("work-new", AiState::Working, 80),
            file("wait", AiState::Waiting, 50),
        ];
        let ai = summarize(files, 100).unwrap();
        let order: Vec<(&str, u64)> = ai.sessions.iter().map(|s| (s.id.as_str(), s.age)).collect();
        assert_eq!(
            order,
            [
                ("wait", 50),
                ("work-new", 20),
                ("work-old", 90),
                ("done", 5),
                ("idle", 10)
            ]
        );
    }

    #[test]
    fn ids_are_shortened_and_sessions_capped() {
        let files: Vec<SessionFile> = (0..10)
            .map(|n| file(&format!("2f3c1a9e-7b4d-{n}"), AiState::Working, 100 - n))
            .collect();
        let ai = summarize(files, 100).unwrap();
        assert_eq!(ai.sessions.len(), MAX_SESSIONS);
        assert!(ai.sessions.iter().all(|s| s.id == "2f3c1a9e"));
        let future = summarize(vec![file("f", AiState::Done, 500)], 100).unwrap();
        assert_eq!(future.sessions[0].age, 0);
    }

    struct Plain;

    impl Sampler for Plain {
        fn sample(&mut self, tick: u64) -> Stats {
            Stats {
                ready: true,
                time: format!("2026-01-01T00:00:{:02}", tick % 60),
                host: "TEST".to_string(),
                uptime: None,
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
            }
        }
    }

    #[test]
    fn the_wrapper_adds_the_folder_to_each_sample() {
        let dir = std::env::temp_dir().join(format!("pulso-core-ai-reader-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut sampler = with_ai(Box::new(Plain), &dir);
        assert_eq!(sampler.sample(1).ai, None);
        state::write(&dir, &file("s1", AiState::Waiting, unix_now())).unwrap();
        let ai = sampler.sample(2).ai.unwrap();
        assert_eq!(ai.sessions.len(), 1);
        assert_eq!(ai.sessions[0].state, AiState::Waiting);
        assert!(ai.sessions[0].age <= 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_shown_while_turned_off() {
        let dir =
            std::env::temp_dir().join(format!("pulso-core-ai-reader-off-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        state::write(&dir, &file("s1", AiState::Waiting, unix_now())).unwrap();
        let switches = AiSwitches::new(false);
        let reader = AiReader::new(&dir).with_switches(switches.clone());
        assert_eq!(reader.read(unix_now()), None);
        switches.set_waiting(true);
        assert!(reader.read(unix_now()).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}

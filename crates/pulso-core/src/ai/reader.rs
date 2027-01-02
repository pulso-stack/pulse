//! Reads what the AI coding agents reported, for `/api/stats`. The collector calls it once per
//! tick (1 s), so a state the hook writes reaches the phone, which polls every second, within
//! about 2 s.
//!
//! A session is shown for a limited time after it entered its state, because a terminal that is
//! closed or killed sends no `SessionEnd`: `working` for 6 h, `waiting` for 2 h, `done` and
//! `idle` for 1 h. Sessions waiting for the user come first.
//!
//! Plan usage ([`super::usage`]) comes from `usage-claude.json` in the same folder (read every
//! tick, it is tiny) and, only while the Codex switch is on, from Codex's logs (read every 15 s
//! at most). An agent whose numbers are older than 24 hours is not shown. Claude Code tells its
//! limits only while it runs in a terminal: without numbers, but with a session on the card, its
//! entry is sent without windows, and the page says where the numbers come from.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use super::codex_sessions::{self, CodexSessions};
use super::state::{self, SessionFile};
use super::usage::{self, CLAUDE_USAGE_FILE, Snapshot};
use super::{SHORT_ID_LEN, codex, kiro, unix_now};
use crate::model::{Ai, AiSession, AiState, AiTool, AiUsage, Stats};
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
/// of a feature that is off is never shown, even if an entry that is still configured
/// somewhere wrote it, and Codex's folder is not read at all while both of its switches are off.
#[derive(Debug)]
pub struct AiSwitches {
    waiting: AtomicBool,
    usage: AtomicBool,
    codex: AtomicBool,
    codex_sessions: AtomicBool,
    kiro: AtomicBool,
}

impl AiSwitches {
    /// Switches for "Show when Claude Code is waiting" (`waiting`), "Show Claude Code's usage
    /// limits" (`usage`) and "Show Codex's usage limits" (`codex`). "Show what Codex is doing"
    /// starts off.
    pub fn new(waiting: bool, usage: bool, codex: bool) -> Arc<Self> {
        Arc::new(Self {
            waiting: AtomicBool::new(waiting),
            usage: AtomicBool::new(usage),
            codex: AtomicBool::new(codex),
            codex_sessions: AtomicBool::new(false),
            kiro: AtomicBool::new(false),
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

    /// "Show Claude Code's usage limits" is on.
    pub fn usage(&self) -> bool {
        self.usage.load(Ordering::SeqCst)
    }

    /// Turns "Show Claude Code's usage limits" on or off.
    pub fn set_usage(&self, on: bool) {
        self.usage.store(on, Ordering::SeqCst);
    }

    /// "Show Codex's usage limits" is on: only then are usage events parsed.
    pub fn codex(&self) -> bool {
        self.codex.load(Ordering::SeqCst)
    }

    /// Turns "Show Codex's usage limits" on or off.
    pub fn set_codex(&self, on: bool) {
        self.codex.store(on, Ordering::SeqCst);
    }

    /// "Show what Codex is doing" is on: only then are the task events in its logs read.
    pub fn codex_sessions(&self) -> bool {
        self.codex_sessions.load(Ordering::SeqCst)
    }

    /// Turns "Show what Codex is doing" on or off.
    pub fn set_codex_sessions(&self, on: bool) {
        self.codex_sessions.store(on, Ordering::SeqCst);
    }

    /// Read Kiro's local session events and reported turn credits.
    pub fn set_kiro(&self, on: bool) {
        self.kiro.store(on, Ordering::SeqCst);
    }

    pub fn kiro(&self) -> bool {
        self.kiro.load(Ordering::SeqCst)
    }
}

/// When Codex's logs were last read, and what they said.
type CodexRead = (Instant, Option<Snapshot>);

/// The followed logs of Codex, when they were last read, and the sessions found.
type CodexTasks = (CodexSessions, Instant, Vec<SessionFile>);

/// Reads the AI folder and, while one of its two switches is on, Codex's folder.
#[derive(Debug, Clone)]
pub struct AiReader {
    dir: PathBuf,
    switches: Arc<AiSwitches>,
    codex_home: Option<PathBuf>,
    codex: Arc<Mutex<Option<CodexRead>>>,
    codex_tasks: Arc<Mutex<Option<CodexTasks>>>,
    kiro_homes: Option<fn() -> Vec<PathBuf>>,
    kiro: Arc<Mutex<kiro::Monitor>>,
}

impl AiReader {
    /// A reader of `dir` (the folder does not need to exist) with the default reader switches and no
    /// Codex folder.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            switches: AiSwitches::new(true, true, true),
            codex_home: None,
            codex: Arc::default(),
            codex_tasks: Arc::default(),
            kiro_homes: None,
            kiro: Arc::default(),
        }
    }

    /// Follows `switches` instead.
    pub fn with_switches(mut self, switches: Arc<AiSwitches>) -> Self {
        self.switches = switches;
        self
    }

    /// Reads usage and task events from `home` (see [`codex::home`]) under separate switches.
    pub fn with_codex(mut self, home: Option<PathBuf>) -> Self {
        self.codex_home = home;
        self
    }

    /// Discover native and WSL Kiro stores only when the user opts in.
    pub fn with_kiro(mut self, homes: fn() -> Vec<PathBuf>) -> Self {
        self.kiro_homes = Some(homes);
        self
    }

    fn kiro_tasks(&self, now: u64) -> Vec<(SessionFile, Option<f64>)> {
        let mut monitor = self.kiro.lock().unwrap_or_else(PoisonError::into_inner);
        if self.switches.kiro()
            && let Some(homes) = self.kiro_homes
        {
            return monitor.poll(homes, now, Arc::clone(&self.switches));
        }
        *monitor = kiro::Monitor::default();
        Vec::new()
    }

    /// The folder read.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Codex's latest snapshot, read again when the last read is `codex::READ_EVERY` old.
    /// Nothing is read, and nothing is kept, while the Codex switch is off.
    fn codex_snapshot(&self, now: u64) -> Option<Snapshot> {
        let lock = || self.codex.lock().unwrap_or_else(PoisonError::into_inner);
        let home = match (self.switches.codex(), self.codex_home.as_ref()) {
            (true, Some(home)) => home,
            _ => {
                *lock() = None;
                return None;
            }
        };
        {
            let cache = lock();
            let fresh = cache
                .as_ref()
                .is_some_and(|(read_at, _)| read_at.elapsed() < codex::READ_EVERY);
            if fresh {
                return cache.as_ref().and_then(|(_, snapshot)| snapshot.clone());
            }
        }
        // The logs are read without holding the lock (at most `codex::MAX_TOTAL_BYTES`).
        let snapshot = codex::read(home, now);
        *lock() = Some((Instant::now(), snapshot.clone()));
        snapshot
    }

    /// Codex's sessions, read again when the last read is `codex_sessions::READ_EVERY` old.
    /// Nothing is read, and nothing is kept, while their switch is off.
    fn codex_tasks(&self, now: u64) -> Vec<SessionFile> {
        let mut kept = self
            .codex_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let home = match (self.switches.codex_sessions(), self.codex_home.as_ref()) {
            (true, Some(home)) => home,
            _ => {
                *kept = None;
                return Vec::new();
            }
        };
        let mut logs = match kept.take() {
            Some((logs, read_at, found)) if read_at.elapsed() < codex_sessions::READ_EVERY => {
                *kept = Some((logs, read_at, found.clone()));
                return found;
            }
            Some((logs, _, _)) => logs,
            None => CodexSessions::default(),
        };
        let found = logs.read(home, now);
        *kept = Some((logs, Instant::now(), found.clone()));
        found
    }

    /// The `ai` section at time `now` (Unix seconds); `None` when nothing is to be shown.
    pub fn read(&self, now: u64) -> Option<Ai> {
        let mut files = match self.switches.waiting() {
            true => state::read_all(&self.dir)
                .into_iter()
                .filter(|f| f.tool == AiTool::Claude)
                .collect(),
            false => Vec::new(),
        };
        files.extend(self.codex_tasks(now));
        let sessions = ordered_sessions(
            files
                .into_iter()
                .map(|f| (f, None))
                .chain(self.kiro_tasks(now)),
            now,
        );
        let claude = match self.switches.usage() {
            true => usage::read(&self.dir.join(CLAUDE_USAGE_FILE)),
            false => None,
        };
        let codex = self.codex_snapshot(now);
        let mut usage: Vec<AiUsage> = [claude, codex]
            .iter()
            .flatten()
            .filter_map(|snapshot| snapshot.at(now))
            .collect();
        let seen = sessions.iter().any(|one| one.tool == AiTool::Claude);
        let told = usage.iter().any(|one| one.tool == AiTool::Claude);
        if self.switches.usage() && seen && !told {
            let no_numbers = AiUsage {
                tool: AiTool::Claude,
                model: None,
                five_hour: None,
                week: None,
                age: 0,
            };
            usage.insert(0, no_numbers);
        }
        if sessions.is_empty() && usage.is_empty() {
            return None;
        }
        Some(Ai { sessions, usage })
    }
}

/// The sessions to show: expired ones dropped, the rest ordered and capped.
pub fn sessions_of(files: Vec<SessionFile>, now: u64) -> Vec<AiSession> {
    ordered_sessions(files.into_iter().map(|f| (f, None)), now)
}

fn ordered_sessions(
    files: impl Iterator<Item = (SessionFile, Option<f64>)>,
    now: u64,
) -> Vec<AiSession> {
    let mut sessions: Vec<AiSession> = files
        .filter_map(|(file, last_turn_credits)| {
            // A `since` in the future (a clock moved back) counts as just now.
            let age = now.saturating_sub(file.since);
            (age <= shown_for(file.state)).then(|| AiSession {
                tool: file.tool,
                id: file.session.chars().take(SHORT_ID_LEN).collect(),
                state: file.state,
                age,
                last_turn_credits,
            })
        })
        .collect();
    sessions.sort_by(|a, b| {
        let by_rank = rank(a.state).cmp(&rank(b.state));
        by_rank.then(a.age.cmp(&b.age)).then(a.id.cmp(&b.id))
    });
    sessions.truncate(MAX_SESSIONS);
    sessions
}

/// Turns state files into the `ai` section (sessions only); `None` when none is to be shown.
pub fn summarize(files: Vec<SessionFile>, now: u64) -> Option<Ai> {
    let sessions = sessions_of(files, now);
    (!sessions.is_empty()).then_some(Ai {
        sessions,
        usage: Vec::new(),
    })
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

/// Wraps `inner` so its samples carry the sessions and Claude Code usage found in `dir`
/// (every feature on, no Codex).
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
    fn kiro_requires_opt_in_and_turning_it_off_clears_the_card() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn homes() -> Vec<PathBuf> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            vec![std::env::temp_dir().join(format!("pulso-kiro-switch-{}", std::process::id()))]
        }
        let dir = homes().pop().unwrap();
        let session = dir.join("sessions/0123456789abcdef/sess_12345678-hide");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("session.json"),
            r#"{"id":"sess_12345678-hide","title":"secret"}"#,
        )
        .unwrap();
        fs::write(session.join("messages.jsonl"), concat!(
            r#"{"timestamp":"2025-12-10T20:53:19Z","payload":{"type":"usage_summary","promptTurnSummaries":[{"unit":"credit","usage":0.25}]}}"#, "\n",
            r#"{"timestamp":"2025-12-10T20:53:20Z","payload":{"type":"pending_interaction","question":"secret"}}"#, "\n"
        )).unwrap();
        let switches = AiSwitches::new(false, false, false);
        let reader = AiReader::new(&dir)
            .with_switches(switches.clone())
            .with_kiro(homes);
        let now = 1_765_400_001;
        assert_eq!(reader.read(now), None);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        switches.set_kiro(true);
        let start = Instant::now();
        let ai = loop {
            if let Some(ai) = reader.read(now) {
                break ai;
            }
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(
            serde_json::to_value(ai).unwrap(),
            serde_json::json!({
                "sessions":[{"tool":"kiro","id":"12345678","state":"waiting","age":1,"lastTurnCredits":0.25}]
            })
        );
        switches.set_kiro(false);
        assert_eq!(reader.read(now), None);
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
        let _ = fs::remove_dir_all(dir);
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
        let switches = AiSwitches::new(false, true, true);
        let reader = AiReader::new(&dir).with_switches(switches.clone());
        assert_eq!(reader.read(unix_now()), None);
        switches.set_waiting(true);
        assert!(reader.read(unix_now()).is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_comes_from_the_folder() {
        let dir =
            std::env::temp_dir().join(format!("pulso-core-ai-reader-usage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let now = 1_765_400_000;
        let claude = Snapshot {
            tool: AiTool::Claude,
            time: now - 10,
            model: Some("Opus".to_string()),
            five_hour: usage::StoredWindow::new(10.0, usage::FIVE_HOURS_SECS, Some(now + 100)),
            week: None,
        };
        usage::write_claude(&dir, &claude, now - 10).unwrap();
        let switches = AiSwitches::new(true, true, false);
        let reader = AiReader::new(&dir).with_switches(switches.clone());
        let ai = reader.read(now).unwrap();
        assert!(ai.sessions.is_empty());
        assert_eq!(ai.usage.len(), 1);
        assert_eq!(ai.usage[0].age, 10);
        let five = ai.usage[0].five_hour.clone().unwrap();
        assert_eq!(five.resets_in, Some(100));
        assert_eq!(reader.read(now + 100), None, "the only window has reset");
        switches.set_usage(false);
        assert_eq!(reader.read(now), None, "turned off: not shown");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_claude_session_without_numbers_says_so() {
        let dir =
            std::env::temp_dir().join(format!("pulso-core-ai-reader-none-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let now = 1_765_400_000;
        let switches = AiSwitches::new(true, true, false);
        let reader = AiReader::new(&dir).with_switches(switches.clone());
        assert_eq!(reader.read(now), None, "no session: nothing to explain");
        state::write(&dir, &file("s1", AiState::Working, now)).unwrap();
        let ai = reader.read(now).unwrap();
        assert_eq!(ai.usage.len(), 1);
        assert_eq!(ai.usage[0].tool, AiTool::Claude);
        assert_eq!(ai.usage[0].five_hour, None);
        assert_eq!(ai.usage[0].week, None);
        // The switch is off: the user did not ask for the numbers.
        switches.set_usage(false);
        assert!(reader.read(now).unwrap().usage.is_empty());
        switches.set_usage(true);
        // With numbers there is one entry, the real one.
        let claude = Snapshot {
            tool: AiTool::Claude,
            time: now,
            model: None,
            five_hour: None,
            week: usage::StoredWindow::new(41.0, usage::WEEK_SECS, Some(now + 100)),
        };
        usage::write_claude(&dir, &claude, now).unwrap();
        let ai = reader.read(now).unwrap();
        assert_eq!(ai.usage.len(), 1);
        assert!(ai.usage[0].week.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_sessions_have_a_switch_of_their_own() {
        let base =
            std::env::temp_dir().join(format!("pulso-core-ai-reader-tasks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("codex");
        let now = unix_now();
        let folder = codex::day_folder(&home, now);
        fs::create_dir_all(&folder).unwrap();
        let started = r#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
        let name = "rollout-2025-12-10T20-53-00-019cd000-0000-7000-8000-0123456789ab.jsonl";
        fs::write(folder.join(name), format!("{started}\n")).unwrap();
        let switches = AiSwitches::new(false, false, true);
        let reader = AiReader::new(base.join("ai"))
            .with_switches(switches.clone())
            .with_codex(Some(home));
        assert_eq!(reader.read(now), None, "the usage switch shows no session");
        switches.set_codex_sessions(true);
        let ai = reader.read(now).unwrap();
        assert_eq!(ai.sessions.len(), 1);
        assert_eq!(ai.sessions[0].tool, AiTool::Codex);
        assert_eq!(ai.sessions[0].state, AiState::Working);
        assert_eq!(ai.sessions[0].id, "01234567");
        assert!(ai.usage.is_empty());
        switches.set_codex_sessions(false);
        assert_eq!(reader.read(now), None, "turned off: dropped at once");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn codex_is_read_only_while_its_switch_is_on() {
        let base =
            std::env::temp_dir().join(format!("pulso-core-ai-reader-codex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("codex");
        let now = unix_now();
        let folder = codex::day_folder(&home, now);
        fs::create_dir_all(&folder).unwrap();
        let line = format!(
            r#"{{"type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":30,"window_minutes":300,"resets_at":{}}}}}}}}}"#,
            now + 600
        );
        fs::write(folder.join("rollout-test.jsonl"), format!("{line}\n")).unwrap();
        let switches = AiSwitches::new(false, false, false);
        let reader = AiReader::new(base.join("ai"))
            .with_switches(switches.clone())
            .with_codex(Some(home));
        assert_eq!(reader.read(now), None, "off: Codex's folder is not read");
        switches.set_codex(true);
        let ai = reader.read(now).unwrap();
        assert_eq!(ai.usage.len(), 1);
        assert_eq!(ai.usage[0].tool, AiTool::Codex);
        switches.set_codex(false);
        assert_eq!(
            reader.read(now),
            None,
            "turned off: Codex data is dropped at once"
        );
        let _ = fs::remove_dir_all(&base);
    }
}

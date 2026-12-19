//! Asks Windows for its list of processes, for the Top processes card.
//!
//! One call gives the names, processor times and memory of all processes. No process is opened,
//! so protected programs are counted like any other, and there is nothing a security product
//! could take for an attempt to look into them. The list is asked for only while the card is
//! shown (`CardSwitches`): with the card off, which is the default, Pulso does not look at the
//! processes at all.

use std::ffi::c_void;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use pulso_core::cards::CardSwitches;
use pulso_core::model::{Card, Program, Stats};
use pulso_core::sampler::Sampler;

use crate::programs::{Listed, Usage, parse_list};

/// The processes are read on every second tick.
pub const EVERY_TICKS: u64 = 2;

/// First size of the buffer for the list, and the room added when it was too small.
const SPARE_BYTES: usize = 256 * 1024;
/// A list larger than this is not read.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// `SystemProcessInformation`.
const PROCESS_LIST: u32 = 5;
/// `STATUS_INFO_LENGTH_MISMATCH`: the buffer is too small.
const TOO_SMALL: i32 = 0xC000_0004_u32 as i32;

// `programs::parse_list` knows the 64-bit form of the list only.
const _: () = assert!(usize::BITS == 64);

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: u32,
        buffer: *mut c_void,
        size: u32,
        needed: *mut u32,
    ) -> i32;
}

/// Every process of this PC. `buffer` is kept between two calls, so it rarely has to grow.
fn processes(buffer: &mut Vec<u64>) -> Option<Vec<Listed>> {
    for _ in 0..5 {
        let size = u32::try_from(buffer.len() * 8).ok()?;
        let mut needed = 0u32;
        let target = buffer.as_mut_ptr().cast::<c_void>();
        // SAFETY: `target` is writable for `size` bytes, aligned to 8 bytes, and outlives the
        // call; `needed` is a valid out pointer. The call only writes into these two.
        let status =
            unsafe { NtQuerySystemInformation(PROCESS_LIST, target, size, &raw mut needed) };
        if status == TOO_SMALL {
            let bytes = usize::try_from(needed.max(size)).ok()? + SPARE_BYTES;
            if bytes > MAX_BYTES {
                return None;
            }
            buffer.resize(bytes.div_ceil(8), 0);
            continue;
        }
        if status != 0 {
            return None;
        }
        let written = usize::try_from(needed.min(size)).ok()?;
        let start = buffer.as_ptr().cast::<u8>();
        // SAFETY: the first `written` bytes lie inside `buffer`, which holds initialized integers
        // and is neither changed nor freed while the slice is in use.
        let list = unsafe { std::slice::from_raw_parts(start, written) };
        return Some(parse_list(list, start.addr() as u64));
    }
    None
}

/// What is kept between two reads, and dropped when the card is turned off.
struct Reader {
    buffer: Vec<u64>,
    usage: Usage,
    last: Instant,
    processors: f64,
}

impl Reader {
    fn new() -> Self {
        let processors = thread::available_parallelism().map_or(1, usize::from);
        Self {
            buffer: vec![0; SPARE_BYTES / 8],
            usage: Usage::default(),
            last: Instant::now(),
            processors: processors as f64,
        }
    }

    /// The busiest programs since the last read; `None` on the first one, because the use is the
    /// difference between two reads, and when Windows gives no list.
    fn read(&mut self) -> Option<Vec<Program>> {
        let list = processes(&mut self.buffer)?;
        let now = Instant::now();
        let passed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.usage.update(list, passed * 1e7 * self.processors)
    }
}

/// Adds the busiest programs to the samples of another sampler while their card is shown.
struct WithPrograms {
    inner: Box<dyn Sampler>,
    switches: Arc<CardSwitches>,
    reader: Option<Reader>,
    latest: Option<Vec<Program>>,
}

impl Sampler for WithPrograms {
    fn sample(&mut self, tick: u64) -> Stats {
        let mut stats = self.inner.sample(tick);
        if !self.switches.shows(Card::Processes) {
            self.reader = None;
            self.latest = None;
            return stats;
        }
        if tick.is_multiple_of(EVERY_TICKS) || self.latest.is_none() {
            let reader = self.reader.get_or_insert_with(Reader::new);
            if let Some(list) = reader.read() {
                self.latest = Some(list);
            }
        }
        stats.processes = self.latest.clone();
        stats
    }
}

/// Wraps `inner` so its samples carry the busiest programs while `switches` shows their card.
pub fn with_programs(inner: Box<dyn Sampler>, switches: Arc<CardSwitches>) -> Box<dyn Sampler> {
    Box::new(WithPrograms {
        inner,
        switches,
        reader: None,
        latest: None,
    })
}

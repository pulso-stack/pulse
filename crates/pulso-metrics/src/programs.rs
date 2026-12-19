//! The Top processes card: the programs that use the most processor time and memory.
//!
//! Processes of the same program are added up, so a browser with thirty processes is one line.
//! Only the program's name is taken: no path, no command line, no window title, no user. Pure
//! code, built and tested on every OS: `windows::programs` asks Windows for its list of processes
//! (no process is opened for it), and this module reads that list and does the sums.

use std::collections::{BTreeMap, HashMap};

use pulso_core::model::{MAX_PROGRAM_NAME_CHARS, MAX_PROGRAMS, Program, round1};

/// The name shown for the executable `raw`: without `.exe` and control characters, and not
/// longer than the contract allows. `None` when nothing is left.
pub fn shown_name(raw: &str) -> Option<String> {
    let text: String = raw.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    let stem = match text.len().checked_sub(4) {
        Some(at) if text.is_char_boundary(at) && text[at..].eq_ignore_ascii_case(".exe") => {
            &text[..at]
        }
        _ => text,
    };
    let name: String = stem.chars().take(MAX_PROGRAM_NAME_CHARS).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Adds the processes up by program and returns the busiest programs, at most `MAX_PROGRAMS`.
/// Each process is its executable's name, its share of the whole processor in percent and its
/// memory in bytes. The order goes by whole percents of processor time, then by memory, so the
/// list is calm while the PC is idle.
pub fn top(processes: impl IntoIterator<Item = (String, f64, u64)>) -> Vec<Program> {
    let mut programs: BTreeMap<String, Program> = BTreeMap::new();
    for (raw, cpu, ram) in processes {
        let Some(name) = shown_name(&raw) else {
            continue;
        };
        let key = name.to_lowercase();
        let program = programs.entry(key).or_insert_with(|| Program {
            name,
            cpu: 0.0,
            ram: 0,
        });
        program.cpu += match cpu.is_finite() {
            true => cpu.max(0.0),
            false => 0.0,
        };
        program.ram = program.ram.saturating_add(ram);
    }
    let mut list: Vec<Program> = programs.into_values().collect();
    for program in &mut list {
        program.cpu = round1(program.cpu.min(100.0));
    }
    let whole = |program: &Program| program.cpu.round() as u64;
    list.sort_by(|a, b| whole(b).cmp(&whole(a)).then(b.ram.cmp(&a.ram)));
    list.truncate(MAX_PROGRAMS);
    list
}

/// One process as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Process id; 0 is the idle time of the processor.
    pub pid: u64,
    /// When it started. With the id it names one process for good: ids are used again.
    pub created: u64,
    /// Processor time since it started, in units of 100 ns.
    pub busy: u64,
    /// Memory that belongs to this process alone, bytes (the number Task Manager shows).
    pub private: u64,
    /// Name of the executable.
    pub name: String,
}

fn bytes_at<const N: usize>(buffer: &[u8], at: usize, offset: usize) -> Option<[u8; N]> {
    let start = at.checked_add(offset)?;
    buffer.get(start..start.checked_add(N)?)?.try_into().ok()
}

fn long_at(buffer: &[u8], at: usize, offset: usize) -> Option<u64> {
    bytes_at(buffer, at, offset).map(u64::from_le_bytes)
}

/// The entry that starts at `at`, or `None` when it does not lie inside `buffer`. The offsets
/// are those of `SYSTEM_PROCESS_INFORMATION` on 64-bit Windows.
fn entry(buffer: &[u8], base: u64, at: usize) -> Option<Listed> {
    let private = long_at(buffer, at, 8)?;
    let created = long_at(buffer, at, 32)?;
    let user = long_at(buffer, at, 40)?;
    let kernel = long_at(buffer, at, 48)?;
    let name_bytes = usize::from(bytes_at(buffer, at, 56).map(u16::from_le_bytes)?);
    let name_address = long_at(buffer, at, 64)?;
    let pid = long_at(buffer, at, 80)?;
    // The name lies in the same buffer; any other address gives no name.
    let start = name_address.checked_sub(base);
    let start = start.and_then(|start| usize::try_from(start).ok());
    let name = start
        .and_then(|start| buffer.get(start..start.checked_add(name_bytes)?))
        .map(|raw| {
            let units = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|two| u16::from_le_bytes(*two));
            String::from_utf16_lossy(&units.collect::<Vec<u16>>())
        });
    Some(Listed {
        pid,
        created,
        busy: user.saturating_add(kernel),
        private,
        name: name.unwrap_or_default(),
    })
}

/// Reads the list Windows wrote into `buffer`, which starts at the address `base`. Nothing
/// outside `buffer` is looked at, whatever the list says.
pub fn parse_list(buffer: &[u8], base: u64) -> Vec<Listed> {
    let mut list = Vec::new();
    let mut at = 0usize;
    while let Some(process) = entry(buffer, base, at) {
        list.push(process);
        let next = bytes_at(buffer, at, 0).map_or(0, u32::from_le_bytes);
        match usize::try_from(next)
            .ok()
            .and_then(|next| at.checked_add(next))
        {
            Some(after) if after > at => at = after,
            _ => break,
        }
    }
    list
}

/// Turns the processor time of each process into its use since the list before.
#[derive(Debug, Default)]
pub struct Usage {
    before: Option<HashMap<(u64, u64), u64>>,
}

impl Usage {
    /// The busiest programs since the last call, or `None` on the first one. `capacity` is the
    /// time all processors together had since then, in units of 100 ns.
    pub fn update(&mut self, list: Vec<Listed>, capacity: f64) -> Option<Vec<Program>> {
        let now = list.iter().map(|one| ((one.pid, one.created), one.busy));
        let before = self.before.replace(now.collect())?;
        let running = list.into_iter().filter(|one| one.pid != 0);
        Some(top(running.map(|one| {
            // A process that is not in the list before has started since: all its time counts.
            let earlier = before.get(&(one.pid, one.created)).copied().unwrap_or(0);
            let used = one.busy.saturating_sub(earlier) as f64;
            (one.name, 100.0 * used / capacity, one.private)
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(name: &str, cpu: f64, ram: u64) -> (String, f64, u64) {
        (name.to_string(), cpu, ram)
    }

    #[test]
    fn processes_of_one_program_are_added_up() {
        let list = top([
            process("chrome.exe", 1.24, 100),
            process("Chrome.EXE", 2.0, 50),
            process("System", 0.5, 10),
        ]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "chrome");
        assert_eq!(list[0].cpu, 3.2);
        assert_eq!(list[0].ram, 150);
        assert_eq!(list[1].name, "System");
    }

    #[test]
    fn the_busiest_come_first_and_memory_decides_when_idle() {
        let list = top([
            process("small.exe", 0.4, 1),
            process("large.exe", 0.1, 900),
            process("busy.exe", 30.0, 5),
        ]);
        let names: Vec<&str> = list.iter().map(|program| program.name.as_str()).collect();
        assert_eq!(names, ["busy", "large", "small"]);
    }

    #[test]
    fn the_list_is_short_and_the_numbers_stay_in_range() {
        let many = (0..20).map(|n| process(&format!("p{n}.exe"), 200.0, u64::MAX));
        let list = top(many);
        assert_eq!(list.len(), MAX_PROGRAMS);
        assert!(list.iter().all(|program| program.cpu == 100.0));
        let odd = top([
            process("a.exe", f64::NAN, u64::MAX),
            process("a.exe", -5.0, 1),
        ]);
        assert_eq!(odd[0].cpu, 0.0);
        assert_eq!(odd[0].ram, u64::MAX);
        assert!(top([]).is_empty());
    }

    #[test]
    fn only_a_clean_name_is_shown() {
        assert_eq!(shown_name("Code.exe").as_deref(), Some("Code"));
        assert_eq!(
            shown_name("Memory Compression").as_deref(),
            Some("Memory Compression")
        );
        assert_eq!(shown_name("a\u{7}b\n.exe").as_deref(), Some("ab"));
        assert_eq!(shown_name("\u{e9}.exe").as_deref(), Some("\u{e9}"));
        assert_eq!(
            shown_name("\u{4f60}\u{597d}").as_deref(),
            Some("\u{4f60}\u{597d}")
        );
        assert_eq!(shown_name(".exe"), None);
        assert_eq!(shown_name(" \t"), None);
        let long = shown_name(&"x".repeat(90)).unwrap();
        assert_eq!(long.chars().count(), MAX_PROGRAM_NAME_CHARS);
    }

    const BASE: u64 = 0x7000_0000;

    /// One entry as Windows writes it, its name behind it. `last` ends the list.
    fn listed(
        at: usize,
        pid: u64,
        created: u64,
        busy: u64,
        private: u64,
        name: &str,
        last: bool,
    ) -> Vec<u8> {
        let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let size = (256 + units.len()).next_multiple_of(8);
        let mut bytes = vec![0u8; size];
        let mut put = |offset: usize, value: &[u8]| {
            bytes[offset..offset + value.len()].copy_from_slice(value);
        };
        let next = if last { 0 } else { size as u32 };
        put(0, &next.to_le_bytes());
        put(8, &private.to_le_bytes());
        put(32, &created.to_le_bytes());
        put(40, &(busy / 2).to_le_bytes());
        put(48, &(busy - busy / 2).to_le_bytes());
        put(56, &(units.len() as u16).to_le_bytes());
        put(64, &(BASE + (at + 256) as u64).to_le_bytes());
        put(80, &pid.to_le_bytes());
        put(256, &units);
        bytes
    }

    fn kernel_list(processes: &[(u64, u64, u64, u64, &str)]) -> Vec<u8> {
        let mut buffer = Vec::new();
        for (index, (pid, created, busy, private, name)) in processes.iter().enumerate() {
            let last = index + 1 == processes.len();
            let entry = listed(buffer.len(), *pid, *created, *busy, *private, name, last);
            buffer.extend(entry);
        }
        buffer
    }

    #[test]
    fn the_kernel_list_is_read() {
        let buffer = kernel_list(&[
            (0, 0, 900, 1, ""),
            (4, 1, 50, 2, "System"),
            (812, 9, 7, 4096, "caf\u{e9}.exe"),
        ]);
        let list = parse_list(&buffer, BASE);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "");
        let expected = Listed {
            pid: 812,
            created: 9,
            busy: 7,
            private: 4096,
            name: "caf\u{e9}.exe".to_string(),
        };
        assert_eq!(list[2], expected);
    }

    #[test]
    fn the_kernel_list_is_read_within_its_bounds() {
        let buffer = kernel_list(&[(4, 1, 50, 2, "System"), (812, 9, 7, 4096, "editor.exe")]);
        for end in 0..buffer.len() {
            assert!(parse_list(&buffer[..end], BASE).len() <= 2, "cut at {end}");
        }
        // A name outside the buffer, before it, and one that runs over its end.
        for address in [0u64, BASE - 1, BASE + buffer.len() as u64, u64::MAX] {
            let mut wrong = buffer.clone();
            wrong[64..72].copy_from_slice(&address.to_le_bytes());
            assert_eq!(parse_list(&wrong, BASE)[0].name, "", "{address:#x}");
        }
        // A next entry far outside ends the list.
        let mut wrong = buffer.clone();
        wrong[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_list(&wrong, BASE).len(), 1);
    }

    #[test]
    fn usage_is_the_time_since_the_list_before() {
        let mut usage = Usage::default();
        let first = kernel_list(&[
            (0, 0, 10_000, 0, ""),
            (8, 1, 500, 10, "old.exe"),
            (12, 2, 400, 20, "gone.exe"),
        ]);
        assert_eq!(usage.update(parse_list(&first, BASE), 0.0), None);
        // Process 12 ended; its id now belongs to a new process with a later start.
        let second = kernel_list(&[
            (0, 0, 90_000, 0, ""),
            (8, 1, 750, 11, "old.exe"),
            (12, 7, 100, 30, "new.exe"),
        ]);
        let list = usage.update(parse_list(&second, BASE), 1000.0).unwrap();
        let seen: Vec<(&str, f64, u64)> = list
            .iter()
            .map(|p| (p.name.as_str(), p.cpu, p.ram))
            .collect();
        assert_eq!(seen, [("old", 25.0, 11), ("new", 10.0, 30)]);
        // No time has passed: no use, and no number that is not one.
        let list = usage.update(parse_list(&second, BASE), 0.0).unwrap();
        assert!(list.iter().all(|program| program.cpu == 0.0), "{list:?}");
    }
}

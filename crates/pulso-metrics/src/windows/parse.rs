//! Pure parsers and decisions for the Windows collectors: no FFI, built and tested on every OS.
//!
//! Every rule that turns raw OS output into a contract value lives here, so it can be tested
//! with the S3 fixtures (`tests/fixtures/windows/`) on any runner: nvidia-smi CSV, GPU counter
//! instance names and their aggregation, the network interface filter and rates, disk rows,
//! the clock format, the `GetSystemTimes` CPU fallback and the nvidia-smi signer rule.

use std::collections::BTreeMap;
use std::time::Duration;

use pulso_core::model::{Disk, Gpu, Net, round1};

/// Bytes in one MiB (nvidia-smi reports memory in MiB with `nounits`).
pub const MIB: u64 = 1024 * 1024;

/// The v0 query, unchanged: `name,temperature.gpu,utilization.gpu,memory.used,memory.total`.
pub const NVIDIA_SMI_ARGS: [&str; 2] = [
    "--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total",
    "--format=csv,noheader,nounits",
];

// ---------------------------------------------------------------------------------------------
// nvidia-smi

/// Parses the stdout of nvidia-smi run with `NVIDIA_SMI_ARGS`.
///
/// Only the first non-empty line is used (the first GPU). The line is split from the right,
/// so a comma inside the GPU name does not shift the numbers. Fields nvidia-smi cannot read
/// (`[N/A]`, `[Not Supported]`, `N/A`) become null. Returns `None` for output that is not
/// such a line, or when none of the four numbers is readable.
pub fn parse_nvidia_smi(stdout: &str) -> Option<Gpu> {
    let line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let mut fields = line.rsplitn(5, ',');
    let mem_total = fields.next()?;
    let mem_used = fields.next()?;
    let usage = fields.next()?;
    let temp = fields.next()?;
    let name = fields.next()?;
    let usage = smi_number(usage).map(|value| round1(value.clamp(0.0, 100.0)));
    let temp = smi_number(temp).map(|value| value.round() as i64);
    let mem_used = smi_number(mem_used).and_then(mib_to_bytes);
    let mem_total = smi_number(mem_total).and_then(mib_to_bytes);
    if usage.is_none() && temp.is_none() && mem_used.is_none() && mem_total.is_none() {
        return None;
    }
    let name = name.trim();
    let name = match name.is_empty() || is_not_available(name) {
        true => None,
        false => Some(name.to_string()),
    };
    Some(Gpu {
        name,
        usage,
        temp,
        mem_used,
        mem_total,
    })
}

fn is_not_available(field: &str) -> bool {
    field.starts_with('[') || field.eq_ignore_ascii_case("N/A")
}

fn smi_number(field: &str) -> Option<f64> {
    let field = field.trim();
    if field.is_empty() || is_not_available(field) {
        return None;
    }
    field.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn mib_to_bytes(mib: f64) -> Option<u64> {
    (mib >= 0.0).then(|| (mib * MIB as f64).round() as u64)
}

// ---------------------------------------------------------------------------------------------
// GPU performance counters ("GPU Engine", "GPU Adapter Memory")

/// Adapter key of a "GPU Engine" instance and its engine number.
///
/// Instance names look like `pid_1234_luid_0x00000000_0x00010DA6_phys_0_eng_3_engtype_Copy`
/// (the type after `engtype_` can be empty). The key is the `0xHIGH_0xLOW` LUID pair in
/// upper case, the same key `adapter_luid` gives for the memory counter.
pub fn engine_instance(name: &str) -> Option<(String, u32)> {
    let luid = luid_of(name)?;
    let rest = &name[name.find("_eng_")? + "_eng_".len()..];
    let digits = rest.split('_').next()?;
    let engine = digits.parse::<u32>().ok()?;
    rest.get(digits.len()..)?
        .starts_with("_engtype_")
        .then_some((luid, engine))
}

/// Adapter key of a "GPU Adapter Memory" instance (`luid_0x00000000_0x00010DA6_phys_0`).
pub fn adapter_luid(name: &str) -> Option<String> {
    luid_of(name)
}

fn luid_of(name: &str) -> Option<String> {
    let start = name.find("luid_")? + "luid_".len();
    let rest = &name[start..];
    let mut parts = rest.splitn(3, '_');
    let high = parts.next()?;
    let low = parts.next()?;
    if !is_hex_word(high) || !is_hex_word(low) {
        return None;
    }
    Some(format!("{high}_{low}").to_ascii_uppercase())
}

fn is_hex_word(text: &str) -> bool {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    matches!(digits, Some(d) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Builds the generic (any vendor) GPU sample from one read of the two counters.
///
/// - `engines`: "GPU Engine(*)\Utilization Percentage" per instance, or `None` when that
///   counter could not be read this time (usage is then null).
/// - `memory`: "GPU Adapter Memory(*)\Dedicated Usage" per instance, in bytes.
///
/// As in v0, the main adapter is the one using the most dedicated memory (usually the
/// discrete GPU), chosen again on every read; processes are summed per engine of that
/// adapter, its usage is its busiest engine, capped at 100. `name`, `temp` and `memTotal`
/// are null on this path. No adapter in `memory` gives `None` (`gpu: null`).
pub fn gpu_from_counters(
    engines: Option<&[(String, f64)]>,
    memory: &[(String, u64)],
) -> Option<Gpu> {
    let mut dedicated: BTreeMap<String, u64> = BTreeMap::new();
    for (name, bytes) in memory {
        if let Some(luid) = adapter_luid(name) {
            let total = dedicated.entry(luid).or_insert(0);
            *total = total.saturating_add(*bytes);
        }
    }
    // Ties go to the first LUID in sorted order, so the choice does not depend on read order.
    let mut main: Option<(&String, u64)> = None;
    for (luid, bytes) in &dedicated {
        if main.is_none_or(|(_, best)| *bytes > best) {
            main = Some((luid, *bytes));
        }
    }
    let (main_luid, mem_used) = main?;
    let usage = engines.filter(|rows| !rows.is_empty()).map(|rows| {
        let mut per_engine: BTreeMap<u32, f64> = BTreeMap::new();
        for (name, value) in rows {
            if let Some((luid, engine)) = engine_instance(name)
                && luid == *main_luid
                && value.is_finite()
            {
                *per_engine.entry(engine).or_insert(0.0) += value.max(0.0);
            }
        }
        let busiest = per_engine.values().copied().fold(0.0_f64, f64::max);
        round1(busiest.min(100.0))
    });
    Some(Gpu {
        name: None,
        usage,
        temp: None,
        mem_used: Some(mem_used),
        mem_total: None,
    })
}

// ---------------------------------------------------------------------------------------------
// Network

/// The `InterfaceAndOperStatusFlags` and status fields of one `MIB_IF_ROW2` that decide
/// whether its traffic counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IfFlags {
    /// `HardwareInterface`: a physical adapter (not a tunnel, loopback or software switch).
    pub hardware: bool,
    /// `FilterInterface`: a lightweight-filter row stacked on another adapter (duplicate).
    pub filter: bool,
    /// `ConnectorPresent`: the adapter has a physical connector.
    pub connector_present: bool,
    /// `EndPointInterface`: the far end of a link (for example a USB tethering endpoint).
    pub endpoint: bool,
    /// `OperStatus` is `IfOperStatusUp`.
    pub oper_up: bool,
    /// `MediaConnectState` is `MediaConnectStateConnected`.
    pub media_connected: bool,
}

impl IfFlags {
    /// Decodes the `MIB_IF_ROW2_0` bit field (bit 0 hardware, 1 filter, 2 connector
    /// present, 7 endpoint) plus the two status fields.
    pub fn from_bits(bits: u8, oper_up: bool, media_connected: bool) -> Self {
        Self {
            hardware: bits & 0x01 != 0,
            filter: bits & 0x02 != 0,
            connector_present: bits & 0x04 != 0,
            endpoint: bits & 0x80 != 0,
            oper_up,
            media_connected,
        }
    }
}

/// True when the interface's traffic is part of `net`: physical, connected and up, and not a
/// filter or endpoint row (those would count the same bytes twice).
pub fn counts_for_traffic(flags: &IfFlags) -> bool {
    flags.hardware
        && flags.connector_present
        && !flags.filter
        && !flags.endpoint
        && flags.oper_up
        && flags.media_connected
}

/// Byte counters of one counted interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IfCounters {
    /// `InterfaceIndex`, used to pair two reads.
    pub index: u32,
    /// `InOctets`.
    pub received: u64,
    /// `OutOctets`.
    pub sent: u64,
}

/// Bytes per second between two reads taken `elapsed` apart. Interfaces that are not in both
/// reads add nothing; a counter that went down (adapter reset) adds 0.
pub fn net_rates(previous: &[IfCounters], current: &[IfCounters], elapsed: Duration) -> Net {
    let seconds = elapsed.as_secs_f64();
    if seconds <= 0.0 {
        return Net { down: 0, up: 0 };
    }
    let mut received: u64 = 0;
    let mut sent: u64 = 0;
    for now in current {
        if let Some(before) = previous.iter().find(|row| row.index == now.index) {
            // saturating_sub: a counter that went down counts as 0.
            received = received.saturating_add(now.received.saturating_sub(before.received));
            sent = sent.saturating_add(now.sent.saturating_sub(before.sent));
        }
    }
    Net {
        down: (received as f64 / seconds).round() as u64,
        up: (sent as f64 / seconds).round() as u64,
    }
}

// ---------------------------------------------------------------------------------------------
// Disks, clock, CPU fallback

/// One fixed drive as the contract shows it, or `None` for a drive of size 0.
/// An empty volume label becomes null (v0 sent `""` from CIM; the contract says null).
pub fn disk(name: String, label: Option<String>, total: u64, free: u64) -> Option<Disk> {
    if total == 0 {
        return None;
    }
    let free = free.min(total);
    let usage = round1(100.0 * (1.0 - free as f64 / total as f64));
    Some(Disk {
        name,
        label: label.filter(|text| !text.is_empty()),
        total,
        free,
        usage,
    })
}

/// Text of a NUL-terminated UTF-16 buffer.
pub fn utf16_until_nul(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// `YYYY-MM-DDTHH:MM:SS`, the format of `time` (PC local time, no zone).
pub fn format_local_time(
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> String {
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// One `GetSystemTimes` reading, in 100 ns units. Kernel time includes idle time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemTimes {
    /// Idle time of all processors.
    pub idle: u64,
    /// Kernel time of all processors (idle included).
    pub kernel: u64,
    /// User time of all processors.
    pub user: u64,
}

/// Whole-machine CPU usage between two `GetSystemTimes` readings (same idle-time semantics
/// as v0), or `None` when no time passed.
pub fn cpu_from_times(before: SystemTimes, now: SystemTimes) -> Option<f64> {
    let idle = now.idle.checked_sub(before.idle)?;
    let kernel = now.kernel.checked_sub(before.kernel)?;
    let user = now.user.checked_sub(before.user)?;
    let total = kernel.checked_add(user)?;
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle);
    Some(round1(
        (100.0 * busy as f64 / total as f64).clamp(0.0, 100.0),
    ))
}

// ---------------------------------------------------------------------------------------------
// nvidia-smi signer rule

/// The signer of a file as `WinVerifyTrust` reported it (leaf certificate of the signature).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// Leaf certificate subject CN (simple display name).
    pub common_name: String,
    /// Leaf certificate subject O.
    pub organization: String,
    /// True when the file is signed through a catalog (driver package), not embedded.
    pub catalog: bool,
}

/// Catalog signer of driver files (S3: `nvidia-smi.exe` in System32 on the owner's PC).
pub const WHCP_COMMON_NAME: &str = "Microsoft Windows Hardware Compatibility Publisher";
/// Organization of the catalog signer.
pub const MICROSOFT_ORGANIZATION: &str = "Microsoft Corporation";
/// Organization of an embedded NVIDIA Authenticode signature (older, non-DCH drivers).
pub const NVIDIA_ORGANIZATION: &str = "NVIDIA Corporation";

/// True when `signer` may sign the nvidia-smi.exe that Pulso runs: the driver catalog signer
/// (exact CN and O) or an embedded signature whose O is NVIDIA's. Any other Microsoft
/// signature (for example "Microsoft Windows" on OS binaries) is refused.
pub fn nvidia_smi_signer_allowed(signer: &Signer) -> bool {
    match signer.catalog {
        true => {
            signer.common_name == WHCP_COMMON_NAME && signer.organization == MICROSOFT_ORGANIZATION
        }
        false => signer.organization == NVIDIA_ORGANIZATION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_line_is_parsed_from_the_right() {
        let gpu =
            parse_nvidia_smi("NVIDIA GeForce, Special Edition, 44.5, 7, 1024, 4096\r\n").unwrap();
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GeForce, Special Edition"));
        assert_eq!(gpu.temp, Some(45));
        assert_eq!(gpu.usage, Some(7.0));
        assert_eq!(gpu.mem_used, Some(1024 * MIB));
        assert_eq!(gpu.mem_total, Some(4096 * MIB));
    }

    #[test]
    fn nvidia_smi_unreadable_fields_are_null() {
        let gpu = parse_nvidia_smi("Tesla T4, [N/A], 12, [Not Supported], 15360").unwrap();
        assert_eq!(gpu.temp, None);
        assert_eq!(gpu.usage, Some(12.0));
        assert_eq!(gpu.mem_used, None);
        assert_eq!(gpu.mem_total, Some(15360 * MIB));
    }

    #[test]
    fn nvidia_smi_garbage_is_refused() {
        assert_eq!(parse_nvidia_smi(""), None);
        assert_eq!(parse_nvidia_smi("\r\n\r\n"), None);
        assert_eq!(
            parse_nvidia_smi("NVIDIA-SMI has failed because it couldn't communicate"),
            None
        );
        assert_eq!(parse_nvidia_smi("a, b, c, d, e"), None);
        assert_eq!(parse_nvidia_smi("1, 2, 3"), None);
    }

    #[test]
    fn nvidia_smi_usage_is_capped() {
        let gpu = parse_nvidia_smi("X, 40, 250, 1, 2").unwrap();
        assert_eq!(gpu.usage, Some(100.0));
    }

    #[test]
    fn engine_and_adapter_instances() {
        assert_eq!(
            engine_instance(
                "pid_10300_luid_0x00000000_0x00010da6_phys_0_eng_13_engtype_Security_1"
            ),
            Some(("0X00000000_0X00010DA6".to_string(), 13))
        );
        assert_eq!(
            engine_instance("pid_13780_luid_0x00000000_0x00013DDC_phys_0_eng_4_engtype_"),
            Some(("0X00000000_0X00013DDC".to_string(), 4))
        );
        assert_eq!(
            engine_instance("pid_1_luid_0x0_0x1_phys_0_eng_x_engtype_3D"),
            None
        );
        assert_eq!(engine_instance("_Total"), None);
        assert_eq!(
            adapter_luid("luid_0x00000000_0x00010DA6_phys_0"),
            Some("0X00000000_0X00010DA6".to_string())
        );
        assert_eq!(adapter_luid("luid_0x00000000_phys_0"), None);
    }

    fn rows(items: &[(&str, f64)]) -> Vec<(String, f64)> {
        items
            .iter()
            .map(|(name, value)| ((*name).to_string(), *value))
            .collect()
    }

    #[test]
    fn counters_pick_the_adapter_with_most_dedicated_memory() {
        let engines = rows(&[
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 25.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_1_engtype_Copy", 70.0),
            ("pid_3_luid_0x0_0xB_phys_0_eng_0_engtype_3D", 90.0),
        ]);
        let memory = vec![
            ("luid_0x0_0xA_phys_0".to_string(), 2048),
            ("luid_0x0_0xB_phys_0".to_string(), 1024),
        ];
        let gpu = gpu_from_counters(Some(engines.as_slice()), &memory).unwrap();
        assert_eq!(gpu.usage, Some(70.0));
        assert_eq!(gpu.mem_used, Some(2048));
        assert_eq!((gpu.name, gpu.temp, gpu.mem_total), (None, None, None));
    }

    #[test]
    fn counters_sum_processes_and_cap_at_100() {
        let engines = rows(&[
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 80.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 60.0),
        ]);
        let memory = vec![("luid_0x0_0xA_phys_0".to_string(), 1)];
        assert_eq!(
            gpu_from_counters(Some(engines.as_slice()), &memory)
                .unwrap()
                .usage,
            Some(100.0)
        );
    }

    #[test]
    fn counters_without_adapters_give_no_gpu() {
        let engines = rows(&[("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 5.0)]);
        assert_eq!(gpu_from_counters(Some(engines.as_slice()), &[]), None);
    }

    #[test]
    fn counters_without_engine_data_give_null_usage() {
        let memory = vec![("luid_0x0_0xA_phys_0".to_string(), 7)];
        assert_eq!(gpu_from_counters(None, &memory).unwrap().usage, None);
        assert_eq!(
            gpu_from_counters(Some(&[][..]), &memory).unwrap().usage,
            None
        );
        let other = rows(&[("pid_1_luid_0x0_0xB_phys_0_eng_0_engtype_3D", 5.0)]);
        assert_eq!(
            gpu_from_counters(Some(other.as_slice()), &memory)
                .unwrap()
                .usage,
            Some(0.0)
        );
    }

    #[test]
    fn counters_tie_goes_to_the_first_luid() {
        let memory = vec![
            ("luid_0x0_0xB_phys_0".to_string(), 0),
            ("luid_0x0_0xA_phys_0".to_string(), 0),
        ];
        let engines = rows(&[
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 1.0),
            ("pid_1_luid_0x0_0xB_phys_0_eng_0_engtype_3D", 2.0),
        ]);
        assert_eq!(
            gpu_from_counters(Some(engines.as_slice()), &memory)
                .unwrap()
                .usage,
            Some(1.0)
        );
    }

    #[test]
    fn interface_filter() {
        let ethernet = IfFlags::from_bits(0x01 | 0x04, true, true);
        assert!(counts_for_traffic(&ethernet));
        assert!(!counts_for_traffic(&IfFlags::from_bits(
            0x01 | 0x02 | 0x04,
            true,
            true
        )));
        assert!(!counts_for_traffic(&IfFlags::from_bits(
            0x01 | 0x04 | 0x80,
            true,
            true
        )));
        assert!(!counts_for_traffic(&IfFlags::from_bits(0x04, true, true)));
        assert!(!counts_for_traffic(&IfFlags::from_bits(0x01, true, true)));
        assert!(!counts_for_traffic(&IfFlags::from_bits(0x05, false, true)));
        assert!(!counts_for_traffic(&IfFlags::from_bits(0x05, true, false)));
    }

    #[test]
    fn net_rates_pair_interfaces_and_ignore_resets() {
        let before = [
            IfCounters {
                index: 1,
                received: 1000,
                sent: 100,
            },
            IfCounters {
                index: 2,
                received: 5000,
                sent: 500,
            },
            IfCounters {
                index: 9,
                received: 1,
                sent: 1,
            },
        ];
        let now = [
            IfCounters {
                index: 1,
                received: 3000,
                sent: 300,
            },
            IfCounters {
                index: 2,
                received: 10,
                sent: 10,
            },
            IfCounters {
                index: 3,
                received: 999_999,
                sent: 999_999,
            },
        ];
        let net = net_rates(&before, &now, Duration::from_secs(2));
        assert_eq!(
            net,
            Net {
                down: 1000,
                up: 100
            }
        );
        assert_eq!(
            net_rates(&before, &now, Duration::ZERO),
            Net { down: 0, up: 0 }
        );
    }

    #[test]
    fn disks_rows() {
        let disk = disk("C:".to_string(), Some(String::new()), 1000, 250).unwrap();
        assert_eq!(disk.label, None);
        assert_eq!(disk.usage, 75.0);
        let labelled = super::disk("D:".to_string(), Some("Data".to_string()), 3, 1).unwrap();
        assert_eq!(labelled.label.as_deref(), Some("Data"));
        assert_eq!(labelled.usage, 66.7);
        assert_eq!(super::disk("E:".to_string(), None, 0, 0), None);
        assert_eq!(
            super::disk("F:".to_string(), None, 10, 20).unwrap().usage,
            0.0
        );
    }

    #[test]
    fn utf16_buffers() {
        let buffer: Vec<u16> = "Data\0junk".encode_utf16().collect();
        assert_eq!(utf16_until_nul(&buffer), "Data");
        let full: Vec<u16> = "ABC".encode_utf16().collect();
        assert_eq!(utf16_until_nul(&full), "ABC");
    }

    #[test]
    fn local_time_format() {
        assert_eq!(
            format_local_time(2026, 1, 2, 3, 4, 5),
            "2026-01-02T03:04:05"
        );
    }

    #[test]
    fn cpu_from_system_times() {
        let before = SystemTimes {
            idle: 100,
            kernel: 200,
            user: 100,
        };
        let now = SystemTimes {
            idle: 175,
            kernel: 300,
            user: 200,
        };
        // 200 units passed, 75 of them idle: 62.5 % busy.
        assert_eq!(cpu_from_times(before, now), Some(62.5));
        assert_eq!(cpu_from_times(now, now), None);
        assert_eq!(cpu_from_times(now, before), None);
    }

    #[test]
    fn signer_rule() {
        let catalog = Signer {
            common_name: WHCP_COMMON_NAME.to_string(),
            organization: MICROSOFT_ORGANIZATION.to_string(),
            catalog: true,
        };
        assert!(nvidia_smi_signer_allowed(&catalog));
        let embedded_whcp = Signer {
            catalog: false,
            ..catalog.clone()
        };
        assert!(!nvidia_smi_signer_allowed(&embedded_whcp));
        let os_binary = Signer {
            common_name: "Microsoft Windows".to_string(),
            ..catalog.clone()
        };
        assert!(!nvidia_smi_signer_allowed(&os_binary));
        let nvidia = Signer {
            common_name: "NVIDIA Corporation".to_string(),
            organization: NVIDIA_ORGANIZATION.to_string(),
            catalog: false,
        };
        assert!(nvidia_smi_signer_allowed(&nvidia));
        let nvidia_catalog = Signer {
            catalog: true,
            ..nvidia
        };
        assert!(!nvidia_smi_signer_allowed(&nvidia_catalog));
    }
}

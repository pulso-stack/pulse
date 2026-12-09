//! The Windows parsers against real output captured on the owner's PC (plan S3,
//! `tests/fixtures/windows/`). Pure code: runs on every OS.
//!
//! The fixtures are JSON with one row per line where rows repeat (see the fixtures README).
//! This crate has no JSON dependency, so the few fields needed are read with a small line
//! reader; it fails loudly if the fixture layout changes.

use pulso_metrics::windows::parse::{
    self, IfFlags, MIB, MICROSOFT_ORGANIZATION, Signer, WHCP_COMMON_NAME, counts_for_traffic,
};

const NVIDIA_SMI_CSV: &str = include_str!("fixtures/windows/nvidia-smi.csv");
const GPU_ENGINE_JSON: &str = include_str!("fixtures/windows/gpu-engine.json");
const GPU_MEMORY_JSON: &str = include_str!("fixtures/windows/gpu-memory.json");
const NET_ADAPTERS_JSON: &str = include_str!("fixtures/windows/net-adapters.json");
const DISKS_JSON: &str = include_str!("fixtures/windows/disks.json");
const SIGNER_JSON: &str = include_str!("fixtures/windows/signer.json");

/// The discrete GPU (RTX 4050) of the capture machine.
const NVIDIA_LUID: &str = "0X00000000_0X00010DA6";
/// The Intel UHD adapter of the capture machine (no dedicated memory).
const INTEL_LUID: &str = "0X00000000_0X00013DDC";

/// The text value of `"key":"value"` on `line`.
fn text_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("\"{key}\":");
    let start = line.find(&marker)? + marker.len();
    let rest = line[start..].trim_start().strip_prefix('"')?;
    Some(&rest[..rest.find('"')?])
}

/// The number value of `"key":123` on `line`.
fn number_field(line: &str, key: &str) -> Option<f64> {
    let marker = format!("\"{key}\":");
    let start = line.find(&marker)? + marker.len();
    let rest = line[start..].trim_start();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

fn bool_field(line: &str, key: &str) -> Option<bool> {
    let marker = format!("\"{key}\":");
    let start = line.find(&marker)? + marker.len();
    let rest = line[start..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------------------------

#[test]
fn nvidia_smi_capture_parses() {
    let gpu = parse::parse_nvidia_smi(NVIDIA_SMI_CSV).expect("the captured CSV must parse");
    assert_eq!(
        gpu.name.as_deref(),
        Some("NVIDIA GeForce RTX 4050 Laptop GPU")
    );
    // temperature.gpu is a decimal with this driver (44.88): rounded to an integer.
    assert_eq!(gpu.temp, Some(45));
    assert_eq!(gpu.usage, Some(48.0));
    assert_eq!(gpu.mem_used, Some(3284 * MIB));
    assert_eq!(gpu.mem_total, Some(6141 * MIB));
}

#[test]
fn nvidia_smi_capture_every_line_parses() {
    let lines: Vec<&str> = NVIDIA_SMI_CSV
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 3);
    for line in lines {
        let gpu = parse::parse_nvidia_smi(line).unwrap();
        assert!(
            gpu.usage.is_some()
                && gpu.temp.is_some()
                && gpu.mem_used.is_some()
                && gpu.mem_total.is_some()
        );
    }
}

/// Formatted "GPU Engine" rows of each sample of `gpu-engine.json`.
fn engine_samples() -> Vec<Vec<(String, f64)>> {
    let mut samples: Vec<Vec<(String, f64)>> = Vec::new();
    let mut in_formatted = false;
    for line in GPU_ENGINE_JSON.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("\"elapsedMs\"") {
            samples.push(Vec::new());
        } else if trimmed.starts_with("\"formatted\"") {
            in_formatted = true;
        } else if trimmed.starts_with("\"raw\"") {
            in_formatted = false;
        } else if in_formatted && trimmed.starts_with("{\"Name\"") {
            let name = text_field(trimmed, "Name").unwrap();
            let value = number_field(trimmed, "UtilizationPercentage").unwrap();
            samples.last_mut().unwrap().push((name.to_string(), value));
        }
    }
    samples
}

/// "GPU Adapter Memory" Dedicated Usage rows (formatted) of each sample of `gpu-memory.json`.
fn memory_samples() -> Vec<Vec<(String, u64)>> {
    let mut samples: Vec<Vec<(String, u64)>> = Vec::new();
    let mut in_adapter = false;
    for line in GPU_MEMORY_JSON.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("\"elapsedMs\"") {
            samples.push(Vec::new());
        } else if trimmed.starts_with('"') {
            in_adapter = trimmed.starts_with("\"adapterFormatted\"");
        } else if in_adapter && trimmed.starts_with("{\"Name\"") {
            let name = text_field(trimmed, "Name").unwrap();
            let bytes = number_field(trimmed, "DedicatedUsage").unwrap();
            samples
                .last_mut()
                .unwrap()
                .push((name.to_string(), bytes as u64));
        }
    }
    samples
}

#[test]
fn gpu_counter_names_of_the_capture_parse() {
    let samples = engine_samples();
    assert_eq!(samples.len(), 3);
    for rows in &samples {
        assert_eq!(rows.len(), 437);
        for (name, _) in rows {
            assert!(parse::engine_instance(name).is_some(), "{name}");
        }
    }
    // Engine type can be empty ("engtype_" at the end).
    assert!(
        samples[0]
            .iter()
            .any(|(name, _)| name.ends_with("_engtype_"))
    );
    for rows in memory_samples() {
        assert_eq!(rows.len(), 3, "three adapter LUIDs on a two-GPU machine");
        for (name, _) in rows {
            assert!(parse::adapter_luid(&name).is_some(), "{name}");
        }
    }
}

#[test]
fn gpu_counters_of_the_capture_give_the_discrete_gpu() {
    let engines = engine_samples();
    let memory = memory_samples();
    assert_eq!(memory.len(), 3);
    // Busiest engine of the RTX 4050 (3D engine 0, summed over processes) per sample, and its
    // dedicated memory. Expected values computed independently from the fixture.
    let expected = [
        (17.0, 3_454_373_888_u64),
        (19.0, 3_455_029_248),
        (16.0, 3_455_029_248),
    ];
    for (index, (usage, mem_used)) in expected.into_iter().enumerate() {
        let gpu =
            parse::gpu_from_counters(Some(engines[index].as_slice()), &memory[index]).unwrap();
        assert_eq!(gpu.usage, Some(usage), "sample {index}");
        assert_eq!(gpu.mem_used, Some(mem_used), "sample {index}");
        assert_eq!((gpu.name, gpu.temp, gpu.mem_total), (None, None, None));
    }
}

#[test]
fn gpu_counters_pick_the_main_adapter_by_dedicated_memory() {
    let engines = engine_samples();
    let memory = memory_samples();
    let main = memory[0]
        .iter()
        .max_by_key(|(_, bytes)| *bytes)
        .and_then(|(name, _)| parse::adapter_luid(name))
        .unwrap();
    assert_eq!(main, NVIDIA_LUID);
    // Only the Intel adapter reporting memory: its engines are all idle in the capture.
    let intel_only: Vec<(String, u64)> = memory[0]
        .iter()
        .filter(|(name, _)| parse::adapter_luid(name).as_deref() == Some(INTEL_LUID))
        .cloned()
        .collect();
    let gpu = parse::gpu_from_counters(Some(engines[0].as_slice()), &intel_only).unwrap();
    assert_eq!(gpu.usage, Some(0.0));
    assert_eq!(gpu.mem_used, Some(0));
}

#[test]
fn gpu_counters_without_engine_data_still_give_memory() {
    let memory = memory_samples();
    let gpu = parse::gpu_from_counters(None, &memory[0]).unwrap();
    assert_eq!(gpu.usage, None);
    assert_eq!(gpu.mem_used, Some(3_454_373_888));
}

/// (Name, flags) of each `getNetAdapterIncludeHidden` row (multi-line objects).
fn adapters() -> Vec<(String, IfFlags)> {
    let mut rows = Vec::new();
    let mut in_section = false;
    let mut name: Option<String> = None;
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in NET_ADAPTERS_JSON.lines() {
        if line.starts_with("  \"") {
            in_section = line.starts_with("  \"getNetAdapterIncludeHidden\"");
            continue;
        }
        if !in_section {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('}') {
            if let Some(adapter) = name.take() {
                let get = |key: &str| {
                    fields
                        .iter()
                        .find(|(field, _)| field == key)
                        .map(|(_, value)| value.as_str())
                        .unwrap_or_else(|| panic!("{adapter}: no {key}"))
                };
                let bits = u8::from(get("HardwareInterface") == "true")
                    | (u8::from(get("IMFilter") == "true") << 1)
                    | (u8::from(get("ConnectorPresent") == "true") << 2)
                    | (u8::from(get("EndPointInterface") == "true") << 7);
                let flags = IfFlags::from_bits(
                    bits,
                    get("InterfaceOperationalStatus") == "1",
                    get("MediaConnectState") == "1",
                );
                rows.push((adapter, flags));
            }
            fields.clear();
            continue;
        }
        if let Some(value) = text_field(trimmed, "Name") {
            name = Some(value.to_string());
        }
        for key in [
            "HardwareInterface",
            "IMFilter",
            "ConnectorPresent",
            "EndPointInterface",
        ] {
            if let Some(value) = bool_field(trimmed, key) {
                fields.push((key.to_string(), value.to_string()));
            }
        }
        for key in ["InterfaceOperationalStatus", "MediaConnectState"] {
            if let Some(value) = number_field(trimmed, key) {
                fields.push((key.to_string(), format!("{value}")));
            }
        }
    }
    rows
}

#[test]
fn network_filter_on_the_captured_adapters() {
    let rows = adapters();
    assert!(rows.len() >= 10, "{} rows", rows.len());
    let counted: Vec<&str> = rows
        .iter()
        .filter(|(_, flags)| counts_for_traffic(flags))
        .map(|(name, _)| name.as_str())
        .collect();
    // Wired Ethernet and the USB Ethernet adapter were up; Wi-Fi was disconnected; Wi-Fi
    // Direct, Bluetooth, Teredo, 6to4, IP-HTTPS and the kernel-debugger adapter are virtual.
    assert_eq!(counted, ["Ethernet", "Ethernet 2"]);
}

#[test]
fn disks_of_the_capture() {
    let mut disks = Vec::new();
    let mut in_logical = false;
    for line in DISKS_JSON.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('"') {
            in_logical = trimmed.starts_with("\"win32LogicalDisk\"");
        } else if in_logical && trimmed.starts_with("{\"DeviceID\"") {
            let name = text_field(trimmed, "DeviceID").unwrap().to_string();
            let label = text_field(trimmed, "VolumeName").map(str::to_string);
            let total = number_field(trimmed, "Size").unwrap() as u64;
            let free = number_field(trimmed, "FreeSpace").unwrap() as u64;
            disks.push(parse::disk(name, label, total, free).unwrap());
        }
    }
    assert_eq!(disks.len(), 2);
    assert_eq!(disks[0].name, "C:");
    assert_eq!(disks[0].label, None, "an empty label is null");
    assert_eq!(disks[0].usage, 24.9);
    assert_eq!(disks[1].name, "D:");
    assert_eq!(disks[1].label.as_deref(), Some("New Volume"));
    assert_eq!(disks[1].usage, 0.4);
}

/// The `key=value` part of an X.500 subject such as `CN=x, O=y, L=z`.
fn rdn<'a>(subject: &'a str, key: &str) -> Option<&'a str> {
    subject.split(", ").find_map(|part| {
        part.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
    })
}

#[test]
fn captured_nvidia_smi_signer_is_accepted_and_adb_signer_is_not() {
    let subjects: Vec<&str> = SIGNER_JSON
        .lines()
        .filter_map(|line| text_field(line.trim_start(), "subject"))
        .collect();
    // nvidia-smi: signer, time stamper, then the chain; adb comes after.
    let nvidia_signer = subjects[0];
    assert!(SIGNER_JSON.contains("\"signatureType\": \"Catalog\""));
    let signer = Signer {
        common_name: rdn(nvidia_signer, "CN").unwrap().to_string(),
        organization: rdn(nvidia_signer, "O").unwrap().to_string(),
        catalog: true,
    };
    assert_eq!(signer.common_name, WHCP_COMMON_NAME);
    assert_eq!(signer.organization, MICROSOFT_ORGANIZATION);
    assert!(parse::nvidia_smi_signer_allowed(&signer));

    let google = subjects
        .iter()
        .find(|subject| subject.starts_with("CN=Google LLC"))
        .unwrap();
    let adb = Signer {
        common_name: rdn(google, "CN").unwrap().to_string(),
        organization: rdn(google, "O").unwrap().to_string(),
        catalog: false,
    };
    assert!(!parse::nvidia_smi_signer_allowed(&adb));
}

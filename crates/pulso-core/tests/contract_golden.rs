//! Golden tests of the `/api/stats` contract (plan section 3.5).
//!
//! `golden/stats.rust.json` is the exact text the Rust model serializes for a fixed sample.
//! `golden/stats.v0-windows.json` and `golden/stats.v0-macos.json` show the shapes the v0
//! servers produce (written from `windows/server.ps1` and `macos/server.pl`: floats where the
//! Rust server sends integers, empty `cores`, an empty label). The live comparison against
//! running v0 servers is the `contract` job of `rust-core.yml`.

use pulso_core::contract::{Level, check_document};
use pulso_core::model::{COLLECTOR_RESTARTING_JSON, Cpu, Disk, Gpu, INITIAL_JSON, Net, Ram, Stats};

const RUST_SAMPLE: &str = include_str!("golden/stats.rust.json");
const V0_WINDOWS_SAMPLE: &str = include_str!("golden/stats.v0-windows.json");
const V0_MACOS_SAMPLE: &str = include_str!("golden/stats.v0-macos.json");

fn sample() -> Stats {
    let system_disk = Disk {
        name: "C:".to_string(),
        label: None,
        total: 511_101_104_128,
        free: 201_332_518_912,
        usage: 60.6,
    };
    let data_disk = Disk {
        name: "D:".to_string(),
        label: Some("Data".to_string()),
        total: 1_000_202_039_296,
        free: 1_000_202_039_296,
        usage: 0.0,
    };
    let gpu = Gpu {
        name: Some("Example GPU".to_string()),
        usage: Some(4.0),
        temp: Some(47),
        mem_used: Some(612_368_384),
        mem_total: Some(6_439_305_216),
    };
    Stats {
        ready: true,
        time: "2026-12-07T21:40:03".to_string(),
        host: "EXAMPLE-PC".to_string(),
        uptime: Some(93_784),
        cpu: Cpu {
            total: Some(7.3),
            cores: vec![12.5, 3.1, 0.0, 9.4],
        },
        ram: Ram {
            used: 9_163_214_848,
            total: 17_179_869_184,
        },
        disks: vec![system_disk, data_disk],
        net: Net {
            down: 18_231,
            up: 2_044,
        },
        gpu: Some(gpu),
        error: None,
    }
}

fn json_of(stats: &Stats) -> String {
    serde_json::to_string(stats).expect("serialize the sample")
}

fn assert_clean(json: &str, level: Level) {
    let problems = check_document(json, level);
    assert!(problems.is_empty(), "{level:?}: {problems:#?}");
}

fn strict_problems(stats: &Stats) -> Vec<String> {
    check_document(&json_of(stats), Level::Strict)
}

#[test]
fn the_rust_sample_serializes_to_the_golden_text() {
    assert_eq!(json_of(&sample()), RUST_SAMPLE.trim_end());
}

#[test]
fn the_golden_text_parses_back_to_the_sample() {
    let parsed: Stats = serde_json::from_str(RUST_SAMPLE).expect("parse the golden text");
    assert_eq!(parsed, sample());
}

#[test]
fn the_rust_sample_keeps_both_schemas() {
    assert_clean(RUST_SAMPLE, Level::V0Compat);
    assert_clean(RUST_SAMPLE, Level::Strict);
}

#[test]
fn null_sections_keep_both_schemas() {
    let mut stats = sample();
    stats.gpu = None;
    stats.uptime = None;
    stats.disks.clear();
    stats.cpu.cores.clear();
    stats.error = Some("disks: access denied".to_string());
    assert_clean(&json_of(&stats), Level::V0Compat);
    assert_clean(&json_of(&stats), Level::Strict);

    let mut partial_gpu = sample();
    partial_gpu.gpu = Some(Gpu {
        name: None,
        usage: Some(12.5),
        temp: None,
        mem_used: Some(1024),
        mem_total: None,
    });
    assert_clean(&json_of(&partial_gpu), Level::V0Compat);
    assert_clean(&json_of(&partial_gpu), Level::Strict);
}

#[test]
fn the_v0_shapes_keep_the_compat_schema_only() {
    for json in [V0_WINDOWS_SAMPLE, V0_MACOS_SAMPLE] {
        assert_clean(json, Level::V0Compat);
        let strict = check_document(json, Level::Strict);
        assert!(!strict.is_empty(), "{json}");
    }
}

#[test]
fn the_v0_macos_float_uptime_is_named_by_the_strict_schema() {
    let problems = check_document(V0_MACOS_SAMPLE, Level::Strict);
    let names_uptime = problems.iter().any(|text| text.starts_with("$.uptime:"));
    assert!(names_uptime, "{problems:#?}");
}

#[test]
fn a_missing_or_extra_key_breaks_both_schemas() {
    let mut value: serde_json::Value = serde_json::from_str(RUST_SAMPLE).expect("golden text");
    let object = value.as_object_mut().expect("an object");
    object.remove("error");
    object.insert("media".to_string(), serde_json::Value::Null);
    let json = value.to_string();
    for level in [Level::V0Compat, Level::Strict] {
        let problems = check_document(&json, level);
        let missing = "$: key \"error\" is missing".to_string();
        let extra = "$: key \"media\" is not part of the contract".to_string();
        assert!(problems.contains(&missing), "{level:?}: {problems:#?}");
        assert!(problems.contains(&extra), "{level:?}: {problems:#?}");
    }
}

#[test]
fn nested_keys_and_types_are_checked() {
    let renamed = RUST_SAMPLE.replace("\"memUsed\"", "\"mem_used\"");
    let problems = check_document(&renamed, Level::V0Compat);
    assert!(problems.contains(&"$.gpu: key \"memUsed\" is missing".to_string()));
    let text_number = RUST_SAMPLE.replace("\"down\":18231", "\"down\":\"18231\"");
    let problems = check_document(&text_number, Level::V0Compat);
    assert_eq!(problems, ["$.net.down: expected number, found string"]);
    let over = RUST_SAMPLE.replace("\"usage\":60.6", "\"usage\":160.6");
    let problems = check_document(&over, Level::V0Compat);
    assert_eq!(problems, ["$.disks[0].usage: 160.6 is above 100"]);
}

#[test]
fn the_strict_rules_beyond_the_schema() {
    let mut stats = sample();
    stats.time = "2026-12-07 21:40:03".to_string();
    let expected = ["$.time: not in the form YYYY-MM-DDTHH:MM:SS"];
    assert_eq!(strict_problems(&stats), expected);

    let mut stats = sample();
    stats.cpu.total = None;
    let expected = ["$.cpu.total: null although ready is true"];
    assert_eq!(strict_problems(&stats), expected);

    let mut stats = sample();
    stats.ram.used = stats.ram.total + 1;
    let expected = ["$.ram.used: more than ram.total"];
    assert_eq!(strict_problems(&stats), expected);

    let mut stats = sample();
    stats.cpu.total = Some(7.34);
    let expected = ["$.cpu.total: 7.34 has more than one decimal"];
    assert_eq!(strict_problems(&stats), expected);

    let mut stats = sample();
    stats.disks[0].free = stats.disks[0].total + 1;
    let expected = ["$.disks[]: C: has more free space than its size"];
    assert_eq!(strict_problems(&stats), expected);
}

#[test]
fn the_documents_served_before_the_first_sample_are_not_samples() {
    for json in [INITIAL_JSON, COLLECTOR_RESTARTING_JSON] {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(value["ready"], false);
        assert!(!check_document(json, Level::V0Compat).is_empty());
    }
}

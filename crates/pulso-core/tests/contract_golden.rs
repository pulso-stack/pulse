//! Golden tests of the `/api/stats` contract (plan section 3.5).
//!
//! `golden/stats.rust.json` is the exact text the Rust model serializes for a fixed sample.
//! `golden/stats.rust-ai.json` is the same sample with the optional `ai` section.
//! `golden/stats.v0-windows.json` and `golden/stats.v0-macos.json` show the shapes the v0
//! servers produce (written from `windows/server.ps1` and `macos/server.pl`: floats where the
//! Rust server sends integers, empty `cores`, an empty label). The live comparison against
//! running v0 servers is the `contract` job of `rust-core.yml`.

use pulso_core::cards;
use pulso_core::contract::{Level, check_document};
use pulso_core::model::{
    Ai, AiSession, AiState, AiTool, AiUsage, AiWindow, COLLECTOR_RESTARTING_JSON, Card, Cpu, Disk,
    Gpu, INITIAL_JSON, Net, Ram, Stats,
};

const RUST_SAMPLE: &str = include_str!("golden/stats.rust.json");
const RUST_AI_SAMPLE: &str = include_str!("golden/stats.rust-ai.json");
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
        ai: None,
        processes: None,
        hidden: Vec::new(),
        theme: Default::default(),
        order: Default::default(),
        clock_shape: Default::default(),
        ai_shape: pulso_core::model::Shape::Wide,
        boxes: Default::default(),
        weather: None,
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

fn ai_sample() -> Stats {
    let session = |id: &str, state, age| AiSession {
        tool: AiTool::Claude,
        id: id.to_string(),
        state,
        age,
        last_turn_credits: None,
    };
    Stats {
        ai: Some(Ai {
            sessions: vec![
                session("2f3c1a9e", AiState::Waiting, 42),
                session("7b4d4c3e", AiState::Working, 610),
            ],
            usage: vec![
                AiUsage {
                    tool: AiTool::Claude,
                    model: Some("Opus".to_string()),
                    five_hour: Some(AiWindow {
                        used: 23.5,
                        length: 18_000,
                        resets_in: Some(3_500),
                    }),
                    week: Some(AiWindow {
                        used: 41.0,
                        length: 604_800,
                        resets_in: Some(86_300),
                    }),
                    age: 12,
                },
                AiUsage {
                    tool: AiTool::Codex,
                    model: None,
                    five_hour: Some(AiWindow {
                        used: 12.5,
                        length: 18_000,
                        resets_in: None,
                    }),
                    week: None,
                    age: 30,
                },
            ],
        }),
        ..sample()
    }
}

#[test]
fn the_ai_sample_serializes_to_its_golden_text_and_back() {
    assert_eq!(json_of(&ai_sample()), RUST_AI_SAMPLE.trim_end());
    let parsed: Stats = serde_json::from_str(RUST_AI_SAMPLE).expect("parse the golden text");
    assert_eq!(parsed, ai_sample());
}

#[test]
fn the_ai_section_keeps_both_schemas_and_is_optional() {
    assert_clean(RUST_AI_SAMPLE, Level::V0Compat);
    assert_clean(RUST_AI_SAMPLE, Level::Strict);
    // Without agents the section is left out, so the sample is the v0 shape exactly.
    assert!(!json_of(&sample()).contains("\"ai\""));
    let mut empty = ai_sample();
    empty.ai = Some(Ai {
        sessions: Vec::new(),
        usage: Vec::new(),
    });
    assert_clean(&json_of(&empty), Level::Strict);
    // The shape of the first version (sessions only) keeps both schemas.
    let mut sessions_only = ai_sample();
    if let Some(ai) = sessions_only.ai.as_mut() {
        ai.usage.clear();
    }
    let text = json_of(&sessions_only);
    assert!(!text.contains("\"usage\":["));
    assert_clean(&text, Level::V0Compat);
    assert_clean(&text, Level::Strict);
}

#[test]
fn kiro_turn_credits_are_optional_and_nonnegative() {
    let mut stats = ai_sample();
    let first = &mut stats.ai.as_mut().unwrap().sessions[0];
    first.tool = AiTool::Kiro;
    first.last_turn_credits = Some(0.125);
    let text = json_of(&stats);
    assert_eq!(text.matches("lastTurnCredits").count(), 1);
    assert!(text.contains("\"tool\":\"kiro\""));
    for level in [Level::Strict, Level::V0Compat] {
        assert_clean(&text, level);
        assert!(!check_document(&text.replace("0.125", "-0.125"), level).is_empty());
    }
}

#[test]
fn ai_sessions_are_checked() {
    let unknown_state = RUST_AI_SAMPLE.replace("\"waiting\"", "\"asleep\"");
    assert_clean(&unknown_state, Level::V0Compat);
    let problems = check_document(&unknown_state, Level::Strict);
    assert!(
        problems.iter().any(|p| p.contains("Rust model")),
        "{problems:#?}"
    );
    let unknown_tool = RUST_AI_SAMPLE.replace("\"claude\"", "\"cursor\"");
    assert!(!check_document(&unknown_tool, Level::Strict).is_empty());
    let long_id = RUST_AI_SAMPLE.replace("2f3c1a9e", "2f3c1a9e-7b4d");
    let problems = check_document(&long_id, Level::V0Compat);
    assert_eq!(problems, ["$.ai.sessions[0].id: length 13 is above 8"]);
    let negative = RUST_AI_SAMPLE.replace("\"age\":42", "\"age\":-1");
    let problems = check_document(&negative, Level::V0Compat);
    assert_eq!(problems, ["$.ai.sessions[0].age: -1 is below 0"]);
    let extra = RUST_AI_SAMPLE.replace("\"age\":42", "\"age\":42,\"cwd\":\"C:/work\"");
    let problems = check_document(&extra, Level::V0Compat);
    let named = "$.ai.sessions[0]: key \"cwd\" is not part of the contract".to_string();
    assert!(problems.contains(&named), "{problems:#?}");
    let null = RUST_SAMPLE.replace("\"error\":null}", "\"error\":null,\"ai\":null}");
    let problems = check_document(&null, Level::V0Compat);
    assert_eq!(problems, ["$.ai: expected object, found null"]);
}

#[test]
fn ai_usage_is_checked() {
    let over = RUST_AI_SAMPLE.replace("\"used\":41.0", "\"used\":141.0");
    let problems = check_document(&over, Level::V0Compat);
    assert_eq!(problems, ["$.ai.usage[0].week.used: 141 is above 100"]);
    let decimals = RUST_AI_SAMPLE.replace("\"used\":41.0", "\"used\":41.25");
    let problems = check_document(&decimals, Level::Strict);
    assert_eq!(
        problems,
        ["$.ai.usage[].used: 41.25 has more than one decimal"]
    );
    let cost = RUST_AI_SAMPLE.replace("\"age\":12", "\"age\":12,\"cost\":1.5");
    let problems = check_document(&cost, Level::V0Compat);
    let named = "$.ai.usage[0]: key \"cost\" is not part of the contract".to_string();
    assert!(problems.contains(&named), "{problems:#?}");
    let zero_length = RUST_AI_SAMPLE.replace("\"length\":604800", "\"length\":0");
    assert!(!check_document(&zero_length, Level::V0Compat).is_empty());
    let missing = RUST_AI_SAMPLE.replace("\"week\":null,", "");
    let problems = check_document(&missing, Level::V0Compat);
    assert_eq!(problems, ["$.ai.usage[1]: key \"week\" is missing"]);
}

#[test]
fn hidden_cards_are_optional_and_keep_both_schemas() {
    // With every card shown the list is left out, so the sample is the v0 shape exactly.
    assert!(!json_of(&sample()).contains("\"hidden\""));
    assert!(!json_of(&ai_sample()).contains("\"hidden\""));
    let mut some = ai_sample();
    cards::hide(&mut some, &[Card::Ai, Card::Gpu, Card::Disks]);
    let json = json_of(&some);
    let tail = ",\"hidden\":[\"ai\",\"gpu\",\"disks\"]}";
    assert!(json.ends_with(tail), "{json}");
    assert!(!json.contains("\"ai\":"));
    assert_clean(&json, Level::V0Compat);
    assert_clean(&json, Level::Strict);
    let mut all = ai_sample();
    cards::hide(&mut all, &Card::ALL);
    assert_clean(&json_of(&all), Level::V0Compat);
    assert_clean(&json_of(&all), Level::Strict);
}

#[test]
fn programs_are_optional_and_checked() {
    assert!(!json_of(&sample()).contains("\"processes\""));
    let program = |name: &str, cpu: f64| pulso_core::model::Program {
        name: name.to_string(),
        cpu,
        ram: 1024,
    };
    let with = |list: Vec<pulso_core::model::Program>| {
        let mut stats = sample();
        stats.processes = Some(list);
        stats
    };
    let good = json_of(&with(vec![
        program("editor", 12.5),
        program("browser", 0.0),
    ]));
    assert_clean(&good, Level::V0Compat);
    assert_clean(&good, Level::Strict);
    assert_clean(&json_of(&with(Vec::new())), Level::Strict);
    let decimals = with(vec![program("editor", 12.25)]);
    let expected = ["$.processes[].cpu: 12.25 has more than one decimal"];
    assert_eq!(strict_problems(&decimals), expected);
    let many = with(vec![program("editor", 1.0); 6]);
    assert_eq!(
        strict_problems(&many),
        ["$.processes: more than 5 programs"]
    );
    // Only these three values: a path or a command line can never be added unnoticed.
    let path = good.replace("\"ram\":1024}", "\"ram\":1024,\"path\":\"C:/x\"}");
    let problems = check_document(&path, Level::V0Compat);
    let named = "$.processes[0]: key \"path\" is not part of the contract".to_string();
    assert!(problems.contains(&named), "{problems:#?}");
    let long = with(vec![program(&"x".repeat(41), 1.0)]);
    let expected = ["$.processes[0].name: length 41 is above 40"];
    assert_eq!(strict_problems(&long), expected);
}

#[test]
fn hidden_cards_are_checked() {
    let sample_text = RUST_SAMPLE.trim_end();
    let unknown = sample_text.replace(
        "\"error\":null}",
        "\"error\":null,\"hidden\":[\"battery\"]}",
    );
    assert_ne!(unknown, sample_text);
    assert_clean(&unknown, Level::V0Compat);
    let problems = check_document(&unknown, Level::Strict);
    assert_eq!(problems.len(), 1, "{problems:#?}");
    assert!(problems[0].starts_with("$: does not match the Rust model"));
    let not_a_list = unknown.replace("[\"battery\"]", "\"gpu\"");
    for level in [Level::V0Compat, Level::Strict] {
        let problems = check_document(&not_a_list, level);
        assert_eq!(problems, ["$.hidden: expected array, found string"]);
    }

    // A hidden card that still has data, and a card named twice.
    let mut stats = sample();
    stats.hidden = vec![Card::Gpu];
    let expected = ["$.hidden: a hidden card still has data in its section"];
    assert_eq!(strict_problems(&stats), expected);
    let mut stats = sample();
    cards::hide(&mut stats, &[Card::Net, Card::Net]);
    assert_eq!(strict_problems(&stats), ["$.hidden: a card is named twice"]);

    // An empty host and no memory size are for hidden cards only.
    let mut stats = sample();
    stats.host.clear();
    let expected = ["$.host: empty although the clock card is shown"];
    assert_eq!(strict_problems(&stats), expected);
    let mut stats = sample();
    stats.ram = Ram { used: 0, total: 0 };
    let expected = ["$.ram.total: 0 although the memory card is shown"];
    assert_eq!(strict_problems(&stats), expected);
}

//! Checks a `/api/stats` document against the contract (plan section 3.5).
//!
//! Two levels, each with a golden schema in `tests/golden/`:
//! `V0Compat` is as loose as the v0 servers (numbers may be floats, `cores` may be empty, a
//! disk label may be null or empty) and must hold for the PowerShell, the Perl and the Rust
//! server. `Strict` is the Rust server only: the strict schema, then the serde model with
//! unknown keys refused, then the rules a schema cannot say (time format, one decimal,
//! used <= total).
//!
//! The schemas use a small part of JSON Schema. `validate` knows exactly the keywords listed
//! in its `match`; any other keyword is reported as a problem, so a rule can never sit in a
//! schema without being enforced.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::cards;
use crate::http::client::{self, LoopbackUrl};
use crate::model::{Card, MAX_PROGRAMS, Stats, round1};

/// Schema for every server, v0 included.
pub const V0_COMPAT_SCHEMA: &str = include_str!("../tests/golden/stats.v0-compat.schema.json");

/// Schema for the Rust server.
pub const STRICT_SCHEMA: &str = include_str!("../tests/golden/stats.strict.schema.json");

/// Path checked when the URL names none.
pub const STATS_PATH: &str = "/api/stats";

/// Time given to each request of `check_url`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

/// Pause between two attempts while the server has no complete sample yet.
const RETRY_PAUSE: Duration = Duration::from_millis(500);

/// Longest wait, at the strict level, for a sample whose `time` differs from the first one.
/// A tick is one second; a collector on a busy machine may be late.
const SECOND_SAMPLE_WAIT: Duration = Duration::from_secs(5);

/// How strictly a document is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// What the v0 servers and the Rust server all satisfy.
    V0Compat,
    /// What only the Rust server promises.
    Strict,
}

impl Level {
    /// The golden schema of this level.
    pub fn schema(self) -> &'static str {
        match self {
            Self::V0Compat => V0_COMPAT_SCHEMA,
            Self::Strict => STRICT_SCHEMA,
        }
    }
}

/// Why `check_url` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    /// The URL is not a loopback URL.
    Url(String),
    /// No complete sample arrived in time; the text says what happened last.
    NoSample(String),
    /// The sample breaks the contract; one line per problem.
    Violations(Vec<String>),
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(problem) => write!(f, "{problem}"),
            Self::NoSample(last) => write!(f, "no complete sample arrived: {last}"),
            Self::Violations(problems) => {
                let list = problems.join("\n  ");
                write!(f, "the sample breaks the contract:\n  {list}")
            }
        }
    }
}

impl std::error::Error for ContractError {}

/// Checks one document (the text of a response body) and returns every problem found; an
/// empty list means the document keeps the contract at this level.
pub fn check_document(json: &str, level: Level) -> Vec<String> {
    let value: Value = match serde_json::from_str(json) {
        Ok(value) => value,
        Err(error) => return vec![format!("the body is not JSON: {error}")],
    };
    let schema: Value = match serde_json::from_str(level.schema()) {
        Ok(schema) => schema,
        Err(error) => return vec![format!("the built-in schema is not JSON: {error}")],
    };
    let mut problems = Vec::new();
    validate(&schema, &value, "$", &mut problems);
    if level == Level::Strict && problems.is_empty() {
        strict_rules(json, &mut problems);
    }
    problems
}

/// Polls `url` (path `/api/stats` when the URL has none) until a sample with `ready` = true
/// arrives or `wait` is over, then checks it. Returns the checked document.
pub fn check_url(url: &str, level: Level, wait: Duration) -> Result<String, ContractError> {
    let parsed = LoopbackUrl::parse(url).map_err(ContractError::Url)?;
    let names_a_path = parsed.path != "/";
    let target = match names_a_path {
        true => parsed,
        false => parsed.with_path(STATS_PATH),
    };
    let document = first_ready_sample(&target, wait)?;
    let mut problems = check_document(&document, level);
    if level == Level::Strict && problems.is_empty() {
        check_later_sample(&target, &document, &mut problems);
    }
    if problems.is_empty() {
        return Ok(document);
    }
    Err(ContractError::Violations(problems))
}

fn first_ready_sample(target: &LoopbackUrl, wait: Duration) -> Result<String, ContractError> {
    let give_up = Instant::now() + wait;
    loop {
        let last = match fetch(target) {
            Ok(body) if is_ready(&body) => return Ok(body),
            Ok(body) => format!("the server is not ready yet: {body}"),
            Err(problem) => problem,
        };
        if Instant::now() >= give_up {
            return Err(ContractError::NoSample(last));
        }
        thread::sleep(RETRY_PAUSE);
    }
}

/// One GET; the answer must be `200` with a JSON content type.
fn fetch(target: &LoopbackUrl) -> Result<String, String> {
    let response = match client::get(target, REQUEST_TIMEOUT) {
        Ok(response) => response,
        Err(error) => return Err(format!("the request failed: {error}")),
    };
    if response.status != 200 {
        let status = response.status;
        return Err(format!("the server answered {status}"));
    }
    let content_type = response.header("content-type").unwrap_or("");
    if !content_type.starts_with("application/json") {
        return Err(format!("Content-Type is \"{content_type}\", not JSON"));
    }
    String::from_utf8(response.body).map_err(|_| "the body is not UTF-8".to_string())
}

fn is_ready(body: &str) -> bool {
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => return false,
    };
    value.get("ready").and_then(Value::as_bool) == Some(true)
}

/// `time` must change with the ticks. Polls until a sample with another `time` than `first`
/// arrives and checks that one too; a `time` that never changes is a problem.
fn check_later_sample(target: &LoopbackUrl, first: &str, problems: &mut Vec<String>) {
    let first_time = time_of(first);
    let give_up = Instant::now() + SECOND_SAMPLE_WAIT;
    loop {
        thread::sleep(RETRY_PAUSE);
        match fetch(target) {
            Ok(second) if time_of(&second) != first_time => {
                problems.extend(check_document(&second, Level::Strict));
                return;
            }
            Ok(_) => {}
            Err(problem) => {
                problems.push(format!("second sample: {problem}"));
                return;
            }
        }
        if Instant::now() >= give_up {
            let waited = SECOND_SAMPLE_WAIT.as_secs();
            problems.push(format!("$.time: did not change in {waited} s"));
            return;
        }
    }
}

/// The `time` of a document, when it has one.
fn time_of(document: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(document).ok()?;
    value.get("time").cloned()
}

/// Checks `value` against `schema` and appends one line per problem. `path` names the place
/// in the document (`$` is the root).
pub fn validate(schema: &Value, value: &Value, path: &str, problems: &mut Vec<String>) {
    let rules = match schema.as_object() {
        Some(rules) => rules,
        None => {
            problems.push(format!("{path}: the schema is not an object"));
            return;
        }
    };
    for (keyword, rule) in rules {
        match keyword.as_str() {
            "$schema" | "$comment" | "title" | "description" => {}
            "type" => check_type(rule, value, path, problems),
            "required" => check_required(rule, value, path, problems),
            "properties" => check_properties(rule, value, path, problems),
            "additionalProperties" => check_additional(rules, rule, value, path, problems),
            "items" => check_items(rule, value, path, problems),
            "minimum" => check_number(rule, value, path, problems, Bound::Minimum),
            "maximum" => check_number(rule, value, path, problems, Bound::Maximum),
            "minLength" => check_length(rule, value, path, problems, Bound::Minimum),
            "maxLength" => check_length(rule, value, path, problems, Bound::Maximum),
            other => problems.push(format!("{path}: schema keyword \"{other}\" is unknown")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Minimum,
    Maximum,
}

impl Bound {
    fn holds(self, actual: f64, limit: f64) -> bool {
        match self {
            Self::Minimum => actual >= limit,
            Self::Maximum => actual <= limit,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Minimum => "below",
            Self::Maximum => "above",
        }
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn has_type(value: &Value, name: &str) -> bool {
    match name {
        // A number without a fractional part, however it is written (`3`, `3.0`, `3E+0`).
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        other => type_name(value) == other,
    }
}

fn check_type(rule: &Value, value: &Value, path: &str, problems: &mut Vec<String>) {
    let names: Vec<&str> = match rule {
        Value::String(name) => vec![name.as_str()],
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !names.iter().any(|name| has_type(value, name)) {
        let wanted = names.join(" or ");
        let found = type_name(value);
        problems.push(format!("{path}: expected {wanted}, found {found}"));
    }
}

fn check_required(rule: &Value, value: &Value, path: &str, problems: &mut Vec<String>) {
    let (names, object) = match (rule.as_array(), value.as_object()) {
        (Some(names), Some(object)) => (names, object),
        _ => return,
    };
    for name in names.iter().filter_map(Value::as_str) {
        if !object.contains_key(name) {
            problems.push(format!("{path}: key \"{name}\" is missing"));
        }
    }
}

fn check_properties(rule: &Value, value: &Value, path: &str, problems: &mut Vec<String>) {
    let (schemas, object) = match (rule.as_object(), value.as_object()) {
        (Some(schemas), Some(object)) => (schemas, object),
        _ => return,
    };
    for (name, schema) in schemas {
        if let Some(child) = object.get(name) {
            validate(schema, child, &format!("{path}.{name}"), problems);
        }
    }
}

fn check_additional(
    rules: &Map<String, Value>,
    rule: &Value,
    value: &Value,
    path: &str,
    problems: &mut Vec<String>,
) {
    let object = match value.as_object() {
        Some(object) if rule.as_bool() == Some(false) => object,
        _ => return,
    };
    let known = rules.get("properties").and_then(Value::as_object);
    for name in object.keys() {
        if !known.is_some_and(|known| known.contains_key(name)) {
            problems.push(format!(
                "{path}: key \"{name}\" is not part of the contract"
            ));
        }
    }
}

fn check_items(rule: &Value, value: &Value, path: &str, problems: &mut Vec<String>) {
    let items = match value.as_array() {
        Some(items) => items,
        None => return,
    };
    for (index, item) in items.iter().enumerate() {
        validate(rule, item, &format!("{path}[{index}]"), problems);
    }
}

fn check_number(rule: &Value, value: &Value, path: &str, out: &mut Vec<String>, bound: Bound) {
    let (limit, actual) = match (rule.as_f64(), value.as_f64()) {
        (Some(limit), Some(actual)) => (limit, actual),
        _ => return,
    };
    if !bound.holds(actual, limit) {
        let word = bound.word();
        out.push(format!("{path}: {actual} is {word} {limit}"));
    }
}

fn check_length(rule: &Value, value: &Value, path: &str, out: &mut Vec<String>, bound: Bound) {
    let (limit, text) = match (rule.as_f64(), value.as_str()) {
        (Some(limit), Some(text)) => (limit, text),
        _ => return,
    };
    let length = text.chars().count() as f64;
    if !bound.holds(length, limit) {
        let word = bound.word();
        out.push(format!("{path}: length {length} is {word} {limit}"));
    }
}

/// The strict rules a schema cannot express, checked on the serde model.
fn strict_rules(json: &str, problems: &mut Vec<String>) {
    let stats: Stats = match serde_json::from_str(json) {
        Ok(stats) => stats,
        Err(error) => {
            problems.push(format!("$: does not match the Rust model: {error}"));
            return;
        }
    };
    if !is_contract_time(&stats.time) {
        problems.push("$.time: not in the form YYYY-MM-DDTHH:MM:SS".to_string());
    }
    if stats.ready && stats.cpu.total.is_none() {
        problems.push("$.cpu.total: null although ready is true".to_string());
    }
    if stats.ram.used > stats.ram.total {
        problems.push("$.ram.used: more than ram.total".to_string());
    }
    hidden_rules(&stats, problems);
    let programs = stats.processes.as_deref().unwrap_or_default();
    if programs.len() > MAX_PROGRAMS {
        problems.push(format!("$.processes: more than {MAX_PROGRAMS} programs"));
    }
    let gpu_usage = stats.gpu.as_ref().and_then(|gpu| gpu.usage);
    let mut percentages: Vec<(&str, f64)> = Vec::new();
    percentages.extend(stats.cpu.total.map(|total| ("$.cpu.total", total)));
    percentages.extend(gpu_usage.map(|usage| ("$.gpu.usage", usage)));
    for core in &stats.cpu.cores {
        percentages.push(("$.cpu.cores[]", *core));
    }
    for disk in &stats.disks {
        percentages.push(("$.disks[].usage", disk.usage));
    }
    for program in programs {
        percentages.push(("$.processes[].cpu", program.cpu));
    }
    let usage = stats.ai.iter().flat_map(|ai| ai.usage.iter());
    for window in usage
        .flat_map(|usage| [&usage.five_hour, &usage.week])
        .flatten()
    {
        percentages.push(("$.ai.usage[].used", window.used));
    }
    for (place, value) in percentages {
        if round1(value) != value {
            problems.push(format!("{place}: {value} has more than one decimal"));
        }
    }
    for disk in &stats.disks {
        if disk.free > disk.total {
            let name = &disk.name;
            problems.push(format!(
                "$.disks[]: {name} has more free space than its size"
            ));
        }
    }
}

/// The rules of the `hidden` list: no card twice, no data in the section of a hidden card, and
/// a shown card must have the two values the schema allows to be empty (`host`, `ram.total`).
fn hidden_rules(stats: &Stats, problems: &mut Vec<String>) {
    let shows = |card: Card| !stats.hidden.contains(&card);
    if shows(Card::Clock) && stats.host.is_empty() {
        problems.push("$.host: empty although the clock card is shown".to_string());
    }
    if shows(Card::Ram) && stats.ram.total == 0 {
        problems.push("$.ram.total: 0 although the memory card is shown".to_string());
    }
    let repeated = |(index, card): (usize, &Card)| stats.hidden[..index].contains(card);
    if stats.hidden.iter().enumerate().any(repeated) {
        problems.push("$.hidden: a card is named twice".to_string());
    }
    let mut emptied = stats.clone();
    cards::hide(&mut emptied, &stats.hidden);
    if emptied != *stats {
        problems.push("$.hidden: a hidden card still has data in its section".to_string());
    }
}

/// True for `YYYY-MM-DDTHH:MM:SS` with digits in every digit position.
pub fn is_contract_time(text: &str) -> bool {
    let pattern = b"dddd-dd-ddTdd:dd:dd";
    let bytes = text.as_bytes();
    if bytes.len() != pattern.len() {
        return false;
    }
    let mut pairs = pattern.iter().zip(bytes);
    pairs.all(|(kind, byte)| is_time_byte(*kind, *byte))
}

fn is_time_byte(kind: u8, byte: u8) -> bool {
    match kind {
        b'd' => byte.is_ascii_digit(),
        other => other == byte,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn problems_of(schema: Value, value: Value) -> Vec<String> {
        let mut problems = Vec::new();
        validate(&schema, &value, "$", &mut problems);
        problems
    }

    #[test]
    fn both_schemas_are_valid_and_use_known_keywords_only() {
        for level in [Level::V0Compat, Level::Strict] {
            let schema: Value = serde_json::from_str(level.schema()).unwrap();
            let problems = problems_of(schema, json!({}));
            let unknown = problems.iter().any(|problem| problem.contains("unknown"));
            assert!(!unknown, "{problems:?}");
            assert_eq!(problems.len(), 10, "one per required key: {problems:?}");
        }
    }

    #[test]
    fn types_are_checked() {
        let schema = json!({ "type": ["integer", "null"] });
        assert!(problems_of(schema.clone(), json!(3)).is_empty());
        assert!(problems_of(schema.clone(), json!(3.0)).is_empty());
        assert!(problems_of(schema.clone(), json!(null)).is_empty());
        let problems = problems_of(schema, json!(3.5));
        assert_eq!(problems, ["$: expected integer or null, found number"]);
        let problems = problems_of(json!({ "type": "string" }), json!(true));
        assert_eq!(problems, ["$: expected string, found boolean"]);
    }

    #[test]
    fn objects_are_checked() {
        let schema = json!({
            "type": "object",
            "required": ["a", "b"],
            "additionalProperties": false,
            "properties": { "a": { "type": "number", "minimum": 0, "maximum": 10 }, "b": {} }
        });
        assert!(problems_of(schema.clone(), json!({ "a": 1, "b": null })).is_empty());
        let problems = problems_of(schema, json!({ "a": 11, "c": 1 }));
        assert!(problems.contains(&"$: key \"b\" is missing".to_string()));
        assert!(problems.contains(&"$: key \"c\" is not part of the contract".to_string()));
        assert!(problems.contains(&"$.a: 11 is above 10".to_string()));
        assert_eq!(problems.len(), 3);
    }

    #[test]
    fn arrays_and_lengths_are_checked() {
        let schema = json!({ "type": "array", "items": { "type": "string", "minLength": 2 } });
        assert!(problems_of(schema.clone(), json!(["ab", "abc"])).is_empty());
        let problems = problems_of(schema, json!(["ab", "a", 7]));
        assert_eq!(problems.len(), 2);
        assert!(problems[0].starts_with("$[1]: length 1 is below 2"));
        assert!(problems[1].starts_with("$[2]: expected string"));
    }

    #[test]
    fn an_unknown_keyword_is_a_problem() {
        let problems = problems_of(json!({ "pattern": "^a$" }), json!("a"));
        assert_eq!(problems, ["$: schema keyword \"pattern\" is unknown"]);
    }

    #[test]
    fn contract_times_are_recognised() {
        assert!(is_contract_time("2026-12-07T21:40:03"));
        assert!(!is_contract_time("2026-12-07 21:40:03"));
        assert!(!is_contract_time("2026-12-07T21:40:03Z"));
        assert!(!is_contract_time("2026-12-07T21:40:0x"));
        assert!(!is_contract_time(""));
    }

    #[test]
    fn body_that_is_not_json_is_one_problem() {
        let problems = check_document("<html>", Level::V0Compat);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("the body is not JSON"));
    }

    #[test]
    fn the_time_of_a_document_is_found() {
        let first = time_of("{\"time\":\"2026-12-07T21:40:03\"}");
        assert_eq!(first, Some(json!("2026-12-07T21:40:03")));
        assert_ne!(first, time_of("{\"time\":\"2026-12-07T21:40:04\"}"));
        assert_eq!(time_of("{\"ready\":false}"), None);
        assert_eq!(time_of("not json"), None);
    }

    #[test]
    fn readiness_is_read_from_the_body() {
        assert!(is_ready("{\"ready\":true}"));
        assert!(!is_ready("{\"ready\":false}"));
        assert!(!is_ready("{\"ready\":\"true\"}"));
        assert!(!is_ready("not json"));
    }

    #[test]
    fn a_url_outside_this_machine_is_refused() {
        let result = check_url("http://example.com:8080", Level::Strict, Duration::ZERO);
        assert!(matches!(result, Err(ContractError::Url(_))));
    }
}

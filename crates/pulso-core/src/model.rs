//! The `/api/stats` contract (plan section 3.5). Key names, nesting and types are frozen:
//! `tests/smoke.ps1` and the page in `index.html` depend on them. Nullable fields are
//! `Option` and are always written (as `null`), never skipped.

use serde::{Deserialize, Serialize};

/// The exact body served before the first sample exists.
pub const INITIAL_JSON: &str = r#"{"ready":false}"#;

/// The exact body served while a hung collector is being restarted.
pub const COLLECTOR_RESTARTING_JSON: &str = r#"{"ready":false,"error":"collector restarting"}"#;

/// One complete sample, serialized as the `/api/stats` response body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    /// True once `cpu.total` is known (from the second tick on).
    pub ready: bool,
    /// PC local time as `YYYY-MM-DDTHH:MM:SS`, no zone; changes on every tick.
    pub time: String,
    /// Computer name.
    pub host: String,
    /// Seconds since boot, or null when unknown.
    pub uptime: Option<u64>,
    /// Processor usage.
    pub cpu: Cpu,
    /// Memory usage.
    pub ram: Ram,
    /// Fixed disks / data volumes.
    pub disks: Vec<Disk>,
    /// Network throughput.
    pub net: Net,
    /// Main graphics adapter, or null when none is readable.
    pub gpu: Option<Gpu>,
    /// Error of the current tick, or null.
    pub error: Option<String>,
}

/// Processor usage in percent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cpu {
    /// Whole-machine usage, 0..=100 with one decimal, or null before the second tick.
    pub total: Option<f64>,
    /// Usage per logical core, one decimal each.
    pub cores: Vec<f64>,
}

/// Memory in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ram {
    /// Bytes in use.
    pub used: u64,
    /// Bytes installed.
    pub total: u64,
}

/// One disk or volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    /// Drive name (`C:` on Windows, the volume name on macOS).
    pub name: String,
    /// Volume label; null when the drive has none (Windows), `""` on macOS.
    pub label: Option<String>,
    /// Size in bytes.
    pub total: u64,
    /// Free bytes.
    pub free: u64,
    /// Used space in percent, one decimal.
    pub usage: f64,
}

/// Network throughput in bytes per second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Net {
    /// Received bytes per second.
    pub down: u64,
    /// Sent bytes per second.
    pub up: u64,
}

/// Graphics adapter; every field is nullable because each source knows only some of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gpu {
    /// Adapter name.
    pub name: Option<String>,
    /// Usage in percent, one decimal.
    pub usage: Option<f64>,
    /// Temperature in degrees Celsius.
    pub temp: Option<i64>,
    /// Dedicated memory in use, bytes.
    #[serde(rename = "memUsed")]
    pub mem_used: Option<u64>,
    /// Dedicated memory installed, bytes.
    #[serde(rename = "memTotal")]
    pub mem_total: Option<u64>,
}

/// Rounds a percentage to the one decimal the contract promises.
pub fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn sample() -> Stats {
        let gpu = Gpu {
            name: Some("Example GPU".to_string()),
            usage: Some(7.5),
            temp: Some(41),
            mem_used: Some(1_048_576),
            mem_total: None,
        };
        let disk = Disk {
            name: "C:".to_string(),
            label: None,
            total: 1000,
            free: 250,
            usage: 75.0,
        };
        Stats {
            ready: true,
            time: "2026-01-01T00:00:01".to_string(),
            host: "EXAMPLE-PC".to_string(),
            uptime: Some(3600),
            cpu: Cpu {
                total: Some(12.5),
                cores: vec![10.0, 15.0],
            },
            ram: Ram {
                used: 4_294_967_296,
                total: 17_179_869_184,
            },
            disks: vec![disk],
            net: Net {
                down: 1_048_576,
                up: 524_288,
            },
            gpu: Some(gpu),
            error: None,
        }
    }

    #[test]
    fn sample_serializes_with_contract_keys() {
        let value = serde_json::to_value(sample()).unwrap();
        let expected = json!({
            "ready": true,
            "time": "2026-01-01T00:00:01",
            "host": "EXAMPLE-PC",
            "uptime": 3600,
            "cpu": { "total": 12.5, "cores": [10.0, 15.0] },
            "ram": { "used": 4_294_967_296_u64, "total": 17_179_869_184_u64 },
            "disks": [
                { "name": "C:", "label": null, "total": 1000, "free": 250, "usage": 75.0 }
            ],
            "net": { "down": 1_048_576, "up": 524_288 },
            "gpu": {
                "name": "Example GPU",
                "usage": 7.5,
                "temp": 41,
                "memUsed": 1_048_576,
                "memTotal": null
            },
            "error": null
        });
        assert_eq!(value, expected);
    }

    #[test]
    fn sample_round_trips() {
        let text = serde_json::to_string(&sample()).unwrap();
        let back: Stats = serde_json::from_str(&text).unwrap();
        assert_eq!(back, sample());
    }

    #[test]
    fn absent_gpu_is_null_not_missing() {
        let mut stats = sample();
        stats.gpu = None;
        let value = serde_json::to_value(stats).unwrap();
        assert_eq!(value.get("gpu"), Some(&Value::Null));
    }

    #[test]
    fn initial_value_is_exactly_ready_false() {
        assert_eq!(INITIAL_JSON, "{\"ready\":false}");
        let value: Value = serde_json::from_str(INITIAL_JSON).unwrap();
        assert_eq!(value, json!({ "ready": false }));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text = r#"{"used":1,"total":2,"extra":3}"#;
        assert!(serde_json::from_str::<Ram>(text).is_err());
    }

    #[test]
    fn round1_keeps_one_decimal() {
        assert_eq!(round1(12.34), 12.3);
        assert_eq!(round1(99.96), 100.0);
    }
}

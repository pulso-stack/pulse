//! Device list parsing and selection (plan section 5.4).
//!
//! The list comes from an untrusted adb server (plan 3.6 item 14): lines are capped, serials
//! and model names must match their grammar, and anything else is dropped.

use crate::backend::{DeviceInfo, DeviceState};
use crate::commands;

/// Most devices kept from one list.
pub const MAX_DEVICES: usize = 16;

/// Longest line of a device list that is looked at.
pub const MAX_LINE: usize = 512;

/// Longest model name shown to the user.
pub const MAX_MODEL_LEN: usize = 40;

/// Returns true for a model name matching `^[\w .()+\-]{1,40}$` (ASCII).
pub fn is_valid_model(model: &str) -> bool {
    let length_ok = !model.is_empty() && model.len() <= MAX_MODEL_LEN;
    length_ok && model.bytes().all(is_model_byte)
}

fn is_model_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b' ' | b'.' | b'(' | b')' | b'+' | b'-')
}

fn parse_state(word: &str) -> DeviceState {
    match word {
        "device" => DeviceState::Device,
        "unauthorized" => DeviceState::Unauthorized,
        "offline" => DeviceState::Offline,
        _ => DeviceState::Other,
    }
}

/// Parses one line: `<serial> <state> [key:value]...`. adb writes spaces of a model name as
/// underscores; they are shown as spaces again.
fn parse_line(line: &str) -> Option<DeviceInfo> {
    if line.len() > MAX_LINE {
        return None;
    }
    let mut fields = line.split_ascii_whitespace();
    let serial = fields.next()?;
    let state = fields.next()?;
    if !commands::is_valid_serial(serial) {
        return None;
    }
    let raw_model = fields.find_map(|field| field.strip_prefix("model:"));
    let model = raw_model
        .map(|raw| raw.replace('_', " "))
        .filter(|name| is_valid_model(name));
    Some(DeviceInfo {
        serial: serial.to_owned(),
        state: parse_state(state),
        model,
    })
}

/// Parses the answer of `host:devices-l`, or one frame of `host:track-devices-l`.
///
/// Lines that fail the grammar and repeated serials are dropped.
pub fn parse_device_list(block: &[u8]) -> Vec<DeviceInfo> {
    let text = String::from_utf8_lossy(block);
    let mut devices: Vec<DeviceInfo> = Vec::new();
    for line in text.lines() {
        if devices.len() == MAX_DEVICES {
            break;
        }
        if let Some(device) = parse_line(line) {
            let known = devices.iter().any(|d| d.serial == device.serial);
            if !known {
                devices.push(device);
            }
        }
    }
    devices
}

/// Returns true for the serial of an emulator (`emulator-N`) or a network device (`host:port`).
pub fn is_emulator_serial(serial: &str) -> bool {
    serial.starts_with("emulator-") || serial.contains(':')
}

/// What to do with the devices that are connected right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// No eligible device is connected.
    NoDevice,
    /// Use this device: it is ready.
    Use(DeviceInfo),
    /// The device to use is connected but not ready (unauthorized, offline, ...).
    NotReady(DeviceInfo),
    /// Two or more devices are ready and none is configured: the user chooses.
    Choose(Vec<DeviceInfo>),
    /// The configured device is not connected.
    ConfiguredAbsent {
        /// The only other ready device, offered as "use this phone instead?".
        candidate: Option<DeviceInfo>,
    },
}

fn single(ready: &[DeviceInfo]) -> Option<DeviceInfo> {
    match ready {
        [only] => Some(only.clone()),
        _ => None,
    }
}

fn pick(device: &DeviceInfo) -> Selection {
    if device.state == DeviceState::Device {
        Selection::Use(device.clone())
    } else {
        Selection::NotReady(device.clone())
    }
}

/// Chooses the device to use. `configured` is the serial from the settings; `emulators`
/// makes emulators and network devices eligible (CI only).
///
/// The configured serial wins when it is connected. Without one, a single ready device is
/// used and two or more are never guessed ("first in the list" is not a choice).
pub fn select(devices: &[DeviceInfo], configured: Option<&str>, emulators: bool) -> Selection {
    let eligible: Vec<DeviceInfo> = devices
        .iter()
        .filter(|device| emulators || !is_emulator_serial(&device.serial))
        .cloned()
        .collect();
    let ready: Vec<DeviceInfo> = eligible
        .iter()
        .filter(|device| device.state == DeviceState::Device)
        .cloned()
        .collect();
    if let Some(serial) = configured {
        let found = eligible.iter().find(|device| device.serial == serial);
        return match found {
            Some(device) => pick(device),
            None => {
                let candidate = single(&ready);
                Selection::ConfiguredAbsent { candidate }
            }
        };
    }
    if ready.len() > 1 {
        return Selection::Choose(ready);
    }
    if let Some(device) = ready.into_iter().next() {
        return Selection::Use(device);
    }
    match eligible.into_iter().next() {
        Some(device) => Selection::NotReady(device),
        None => Selection::NoDevice,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: &str = "a1b2c3d4               device usb:1-4 product:chiron model:Mi_MIX_2 \
                         device:chiron transport_id:3";

    fn device(serial: &str, state: DeviceState) -> DeviceInfo {
        DeviceInfo {
            serial: serial.to_owned(),
            state,
            model: None,
        }
    }

    #[test]
    fn real_line() {
        let devices = parse_device_list(PHONE.as_bytes());
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "a1b2c3d4");
        assert_eq!(devices[0].state, DeviceState::Device);
        assert_eq!(devices[0].model.as_deref(), Some("Mi MIX 2"));
    }

    #[test]
    fn states() {
        let text = "a unauthorized usb:1 transport_id:1\nb offline\nc recovery\nd device\n";
        let devices = parse_device_list(text.as_bytes());
        assert_eq!(devices.len(), 4);
        assert_eq!(devices[0].state, DeviceState::Unauthorized);
        assert_eq!(devices[1].state, DeviceState::Offline);
        assert_eq!(devices[2].state, DeviceState::Other);
        assert_eq!(devices[3].state, DeviceState::Device);
        assert!(devices.iter().all(|d| d.model.is_none()));
    }

    #[test]
    fn bad_lines_are_dropped() {
        assert!(parse_device_list(b"").is_empty());
        assert!(parse_device_list(b"\n\n").is_empty());
        assert!(parse_device_list(b"onlyserial\n").is_empty());
        assert!(parse_device_list(b"bad;serial device\n").is_empty());
        assert!(parse_device_list(b"???????? no permissions\n").is_empty());
        let long = format!("abc device {}\n", "x".repeat(MAX_LINE));
        assert!(parse_device_list(long.as_bytes()).is_empty());
        assert!(parse_device_list(&[0xff, 0xfe, b' ', b'd', b'\n']).is_empty());
    }

    #[test]
    fn bad_models_are_dropped_but_the_device_stays() {
        let devices = parse_device_list(b"abc device model:<script>\n");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].model, None);

        let long = format!("abc device model:{}\n", "m".repeat(MAX_MODEL_LEN + 1));
        let devices = parse_device_list(long.as_bytes());
        assert_eq!(devices[0].model, None);

        let devices = parse_device_list(b"abc device model:SM-G991B_(5G)+\n");
        assert_eq!(devices[0].model.as_deref(), Some("SM-G991B (5G)+"));
    }

    #[test]
    fn duplicates_and_floods_are_bounded() {
        let devices = parse_device_list(b"abc device\nabc offline\n");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].state, DeviceState::Device);

        let mut text = String::new();
        for index in 0..MAX_DEVICES + 5 {
            text.push_str(&format!("serial{index} device\n"));
        }
        assert_eq!(parse_device_list(text.as_bytes()).len(), MAX_DEVICES);
    }

    #[test]
    fn emulator_serials() {
        assert!(is_emulator_serial("emulator-5554"));
        assert!(is_emulator_serial("192.168.0.10:5555"));
        assert!(!is_emulator_serial("a1b2c3d4"));
    }

    #[test]
    fn single_ready_device_is_used() {
        let devices = [device("abc", DeviceState::Device)];
        let expected = Selection::Use(devices[0].clone());
        assert_eq!(select(&devices, None, false), expected);
    }

    #[test]
    fn nothing_connected() {
        assert_eq!(select(&[], None, false), Selection::NoDevice);
        let absent = Selection::ConfiguredAbsent { candidate: None };
        assert_eq!(select(&[], Some("abc"), false), absent);
    }

    #[test]
    fn emulators_need_the_ci_switch() {
        let devices = [device("emulator-5554", DeviceState::Device)];
        assert_eq!(select(&devices, None, false), Selection::NoDevice);
        let expected = Selection::Use(devices[0].clone());
        assert_eq!(select(&devices, None, true), expected);
        let absent = Selection::ConfiguredAbsent { candidate: None };
        assert_eq!(select(&devices, Some("emulator-5554"), false), absent);
    }

    #[test]
    fn two_ready_devices_are_never_guessed() {
        let devices = [
            device("abc", DeviceState::Device),
            device("def", DeviceState::Device),
        ];
        let expected = Selection::Choose(devices.to_vec());
        assert_eq!(select(&devices, None, false), expected);
        let expected = Selection::Use(devices[1].clone());
        assert_eq!(select(&devices, Some("def"), false), expected);
    }

    #[test]
    fn unready_devices() {
        let devices = [device("abc", DeviceState::Unauthorized)];
        let expected = Selection::NotReady(devices[0].clone());
        assert_eq!(select(&devices, None, false), expected);
        assert_eq!(select(&devices, Some("abc"), false), expected);

        let devices = [
            device("abc", DeviceState::Offline),
            device("def", DeviceState::Device),
        ];
        let expected = Selection::Use(devices[1].clone());
        assert_eq!(select(&devices, None, false), expected);
    }

    #[test]
    fn configured_device_absent() {
        let devices = [device("def", DeviceState::Device)];
        let expected = Selection::ConfiguredAbsent {
            candidate: Some(devices[0].clone()),
        };
        assert_eq!(select(&devices, Some("abc"), false), expected);

        let devices = [
            device("def", DeviceState::Device),
            device("ghi", DeviceState::Device),
        ];
        let expected = Selection::ConfiguredAbsent { candidate: None };
        assert_eq!(select(&devices, Some("abc"), false), expected);
    }
}

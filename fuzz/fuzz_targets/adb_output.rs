//! Everything Pulso parses from the adb server (wire protocol blocks, device lists,
//! `reverse --list`) and from shell commands run on the phone. None of it may panic.
#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use pulso_adb::commands::RotationSetting;
use pulso_adb::{browser, devices, phone, pin, wire};

/// Same order of magnitude as the caps the client uses, small enough to keep runs fast.
const CAP: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    // Framed reads, as from the socket.
    let _ = wire::read_status(&mut Cursor::new(data));
    let _ = wire::read_length(&mut Cursor::new(data));
    let _ = wire::read_block(&mut Cursor::new(data), CAP);
    let _ = wire::read_until_eof(&mut Cursor::new(data), CAP);

    // Payloads.
    let _ = wire::sanitize_message(data);
    let _ = wire::parse_version(data);
    let _ = wire::parse_reverse_list(data);
    let _ = devices::parse_device_list(data);

    // Shell output with the exit-status marker, then the parsers of its stdout.
    let output = wire::split_shell_output(data);
    let _ = phone::parse_stay_on(&output);
    let _ = phone::parse_rotation(RotationSetting::Auto, &output);
    let _ = phone::parse_rotation(RotationSetting::User, &output);
    let _ = browser::parse_enabled_packages(&output.stdout);

    // Text read from a local platform-tools folder and the pin file format.
    let text = String::from_utf8_lossy(data);
    let _ = pin::parse_version(&text);
    let _ = pin::parse_pin_file(&text);
});

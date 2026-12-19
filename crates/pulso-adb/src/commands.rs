//! Fixed `shell:` templates; each ends with an exit-status marker because legacy shell has none.
//!
//! Nothing here takes free text. The only variable parts are a port (a `u16`), a stay-awake
//! value (0..=7), a rotation value (0..=1 or 0..=3) and a package name that already passed
//! [`is_valid_package`], so no value can change the shape of a command (plan 3.6 item 11).

use std::fmt;

/// Text printed before the exit status by every template.
pub const RC_MARKER: &str = "__pulso_rc=";

/// What every template ends with: the legacy `shell:` service returns only the merged output.
pub const RC_SUFFIX: &str = "; echo __pulso_rc=$?";

/// Longest serial number accepted.
pub const MAX_SERIAL_LEN: usize = 64;

/// Longest package name accepted.
pub const MAX_PACKAGE_LEN: usize = 128;

/// Name of the Android setting behind "Stay awake".
const STAY_ON_SETTING: &str = "stay_on_while_plugged_in";

/// Returns true for a serial matching `^[\w.:\-]+$` (ASCII) of a sane length.
pub fn is_valid_serial(serial: &str) -> bool {
    let length_ok = !serial.is_empty() && serial.len() <= MAX_SERIAL_LEN;
    length_ok && serial.bytes().all(is_serial_byte)
}

fn is_serial_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-')
}

/// Returns true for a package name matching `^[A-Za-z0-9_.]+$` of a sane length.
pub fn is_valid_package(package: &str) -> bool {
    let length_ok = !package.is_empty() && package.len() <= MAX_PACKAGE_LEN;
    length_ok && package.bytes().all(is_package_byte)
}

fn is_package_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')
}

/// One complete command line for the legacy `shell:` service, built only by this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommand(String);

impl ShellCommand {
    fn from_template(body: &str) -> Self {
        Self(format!("{body}{RC_SUFFIX}"))
    }

    /// The command line, including the exit-status marker.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ShellCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The `svc power stayon` forms Pulso uses (AOSP `PowerCommand.java`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvcStayOn {
    /// Writes 0: never stay awake.
    Off,
    /// Writes 1: stay awake on AC power.
    Ac,
    /// Writes 2: stay awake on USB power.
    Usb,
    /// Writes 4: stay awake on wireless power.
    Wireless,
}

impl SvcStayOn {
    fn argument(self) -> &'static str {
        match self {
            Self::Off => "false",
            Self::Ac => "ac",
            Self::Usb => "usb",
            Self::Wireless => "wireless",
        }
    }

    /// The value of `stay_on_while_plugged_in` this form writes.
    pub fn value(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Ac => 1,
            Self::Usb => 2,
            Self::Wireless => 4,
        }
    }
}

/// `settings get global stay_on_while_plugged_in`.
pub fn get_stay_on() -> ShellCommand {
    let body = format!("settings get global {STAY_ON_SETTING}");
    ShellCommand::from_template(&body)
}

/// `settings put global stay_on_while_plugged_in <value>`; `None` when `value` is above 7.
pub fn put_stay_on(value: u8) -> Option<ShellCommand> {
    if value > 7 {
        return None;
    }
    let body = format!("settings put global {STAY_ON_SETTING} {value}");
    Some(ShellCommand::from_template(&body))
}

/// `svc power stayon <usb|ac|wireless|false>`.
pub fn svc_stay_on(mode: SvcStayOn) -> ShellCommand {
    let body = format!("svc power stayon {}", mode.argument());
    ShellCommand::from_template(&body)
}

/// The two Android settings that decide which way the screen is turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationSetting {
    /// `accelerometer_rotation`: 1 = the screen follows the sensor (auto-rotate), 0 = it is
    /// held at `user_rotation`.
    Auto,
    /// `user_rotation`: where the screen is held while auto-rotate is off, in quarter turns
    /// (0 = upright, 1 = landscape, 2 = upside down, 3 = the other landscape).
    User,
}

impl RotationSetting {
    /// The name of the setting in Android's `system` table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "accelerometer_rotation",
            Self::User => "user_rotation",
        }
    }

    /// The largest value the setting can hold; the smallest is 0.
    pub fn max_value(self) -> u8 {
        match self {
            Self::Auto => 1,
            Self::User => 3,
        }
    }
}

/// `settings get system <accelerometer_rotation|user_rotation>`.
pub fn get_rotation(setting: RotationSetting) -> ShellCommand {
    let body = format!("settings get system {}", setting.name());
    ShellCommand::from_template(&body)
}

/// `settings put system <accelerometer_rotation|user_rotation> <value>`; `None` when `value`
/// is above [`RotationSetting::max_value`].
pub fn put_rotation(setting: RotationSetting, value: u8) -> Option<ShellCommand> {
    if value > setting.max_value() {
        return None;
    }
    let body = format!("settings put system {} {value}", setting.name());
    Some(ShellCommand::from_template(&body))
}

/// `input keyevent KEYCODE_WAKEUP`.
pub fn wake_up() -> ShellCommand {
    ShellCommand::from_template("input keyevent KEYCODE_WAKEUP")
}

/// `pm list packages -e`: the enabled packages.
pub fn list_enabled_packages() -> ShellCommand {
    ShellCommand::from_template("pm list packages -e")
}

/// `am start -a android.intent.action.VIEW -d http://localhost:<port> [-p <package>]`.
///
/// Returns `None` when `port` is 0 or `package` fails [`is_valid_package`].
pub fn open_page(port: u16, package: Option<&str>) -> Option<ShellCommand> {
    if port == 0 {
        return None;
    }
    let mut body = format!("am start -a android.intent.action.VIEW -d http://localhost:{port}");
    if let Some(name) = package {
        if !is_valid_package(name) {
            return None;
        }
        body.push_str(" -p ");
        body.push_str(name);
    }
    Some(ShellCommand::from_template(&body))
}

fn is_template_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'.' | b'-' | b':' | b'/')
}

/// Returns true when `command` has the shape every template has: a body made only of the
/// characters the templates use (letters, digits, space and `_ . - : /`), then the marker.
/// Nothing with a line break, a quote, `;`, `$`, a backtick or a pipe gets through.
pub fn is_template(command: &str) -> bool {
    let body = command.strip_suffix(RC_SUFFIX);
    body.is_some_and(|body| !body.is_empty() && body.bytes().all(is_template_byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_grammar() {
        assert!(is_valid_serial("a1b2c3d4"));
        assert!(is_valid_serial("emulator-5554"));
        assert!(is_valid_serial("192.168.0.10:5555"));
        assert!(is_valid_serial("R58M_12.ab-c"));
        assert!(!is_valid_serial(""));
        assert!(!is_valid_serial("abc def"));
        assert!(!is_valid_serial("abc;reboot"));
        assert!(!is_valid_serial("abc$(id)"));
        assert!(!is_valid_serial("s\u{e9}rie"));
        assert!(!is_valid_serial(&"a".repeat(MAX_SERIAL_LEN + 1)));
    }

    #[test]
    fn package_grammar() {
        assert!(is_valid_package("com.android.chrome"));
        assert!(is_valid_package("org.mozilla.firefox_beta"));
        assert!(!is_valid_package(""));
        assert!(!is_valid_package("com.android.chrome;id"));
        assert!(!is_valid_package("com android"));
        assert!(!is_valid_package("com.android-chrome"));
        assert!(!is_valid_package(&"a".repeat(MAX_PACKAGE_LEN + 1)));
    }

    #[test]
    fn every_template_ends_with_the_marker() {
        let commands = [
            get_stay_on(),
            put_stay_on(7).expect("7 is valid"),
            svc_stay_on(SvcStayOn::Usb),
            svc_stay_on(SvcStayOn::Off),
            get_rotation(RotationSetting::Auto),
            get_rotation(RotationSetting::User),
            put_rotation(RotationSetting::Auto, 1).expect("1 is valid"),
            put_rotation(RotationSetting::User, 3).expect("3 is valid"),
            wake_up(),
            list_enabled_packages(),
            open_page(8080, None).expect("valid port"),
            open_page(8080, Some("com.android.chrome")).expect("valid package"),
        ];
        for command in &commands {
            assert!(is_template(command.as_str()), "{command}");
            assert_eq!(command.as_str().matches(RC_MARKER).count(), 1, "{command}");
        }
    }

    #[test]
    fn exact_command_lines() {
        let expected = "settings get global stay_on_while_plugged_in; echo __pulso_rc=$?";
        assert_eq!(get_stay_on().as_str(), expected);

        let expected = "settings put global stay_on_while_plugged_in 3; echo __pulso_rc=$?";
        let command = put_stay_on(3).expect("valid");
        assert_eq!(command.as_str(), expected);

        let expected = "svc power stayon usb; echo __pulso_rc=$?";
        assert_eq!(svc_stay_on(SvcStayOn::Usb).as_str(), expected);

        let expected = "svc power stayon false; echo __pulso_rc=$?";
        assert_eq!(svc_stay_on(SvcStayOn::Off).as_str(), expected);

        let expected = "settings get system accelerometer_rotation; echo __pulso_rc=$?";
        assert_eq!(get_rotation(RotationSetting::Auto).as_str(), expected);

        let expected = "settings get system user_rotation; echo __pulso_rc=$?";
        assert_eq!(get_rotation(RotationSetting::User).as_str(), expected);

        let expected = "settings put system accelerometer_rotation 0; echo __pulso_rc=$?";
        let command = put_rotation(RotationSetting::Auto, 0).expect("valid");
        assert_eq!(command.as_str(), expected);

        let expected = "settings put system user_rotation 1; echo __pulso_rc=$?";
        let command = put_rotation(RotationSetting::User, 1).expect("valid");
        assert_eq!(command.as_str(), expected);

        let intent = "am start -a android.intent.action.VIEW -d http://localhost";
        let expected = format!("{intent}:8081 -p org.mozilla.firefox; echo __pulso_rc=$?");
        let command = open_page(8081, Some("org.mozilla.firefox")).expect("valid");
        assert_eq!(command.as_str(), expected);

        let expected = format!("{intent}:8080; echo __pulso_rc=$?");
        let command = open_page(8080, None).expect("valid");
        assert_eq!(command.as_str(), expected);
    }

    #[test]
    fn invalid_inputs_build_nothing() {
        assert!(put_stay_on(8).is_none());
        assert!(put_rotation(RotationSetting::Auto, 2).is_none());
        assert!(put_rotation(RotationSetting::User, 4).is_none());
        assert!(put_rotation(RotationSetting::User, u8::MAX).is_none());
        assert!(open_page(0, None).is_none());
        assert!(open_page(8080, Some("a b")).is_none());
        assert!(open_page(8080, Some("x; rm -rf /")).is_none());
    }

    #[test]
    fn rotation_values() {
        for value in 0..=1 {
            let command = put_rotation(RotationSetting::Auto, value);
            assert!(command.is_some(), "{value}");
        }
        for value in 0..=3 {
            let command = put_rotation(RotationSetting::User, value);
            assert!(command.is_some(), "{value}");
        }
        assert_eq!(RotationSetting::Auto.max_value(), 1);
        assert_eq!(RotationSetting::User.max_value(), 3);
        assert_eq!(RotationSetting::Auto.name(), "accelerometer_rotation");
        assert_eq!(RotationSetting::User.name(), "user_rotation");
    }

    #[test]
    fn svc_values() {
        assert_eq!(SvcStayOn::Off.value(), 0);
        assert_eq!(SvcStayOn::Ac.value(), 1);
        assert_eq!(SvcStayOn::Usb.value(), 2);
        assert_eq!(SvcStayOn::Wireless.value(), 4);
    }

    #[test]
    fn free_text_is_not_a_template() {
        assert!(!is_template("reboot"));
        assert!(!is_template(RC_SUFFIX));
        assert!(is_template(wake_up().as_str()));
        for body in [
            "id; reboot",
            "id\nreboot",
            "id\rreboot",
            "echo $(id)",
            "echo `id`",
            "id | sh",
            "id && reboot",
            "echo 'x'",
            "echo \"x\"",
            "id > /sdcard/x",
            "caf\u{e9}",
        ] {
            let command = format!("{body}{RC_SUFFIX}");
            assert!(!is_template(&command), "{body:?}");
        }
    }
}

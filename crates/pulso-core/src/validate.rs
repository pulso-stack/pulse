//! Grammar checks for values that reach a shell template or the UI (plan 3.6 items 11, 14).
//!
//! Every check is a byte scan over ASCII with an explicit length limit; nothing here uses a
//! regular expression engine. The grammars, as the plan writes them:
//! serial `^[\w.:\-]+$`, package `^[A-Za-z0-9_.]+$`, model `^[\w .()+\-]{1,40}$`.

/// Lowest port Pulso serves on (v0 accepted 1024..=65535).
pub const MIN_PORT: u16 = 1024;

/// Longest phone serial accepted.
pub const MAX_SERIAL_LEN: usize = 64;

/// Longest Android package name accepted.
pub const MAX_PACKAGE_LEN: usize = 255;

/// Longest phone model name shown to the user.
pub const MAX_MODEL_LEN: usize = 40;

/// Longest platform-tools version label accepted.
pub const MAX_VERSION_LEN: usize = 32;

/// True when `port` may be used for the dashboard.
pub fn is_valid_port(port: u16) -> bool {
    port >= MIN_PORT
}

/// Parses a decimal port in `1024..=65535`: digits only, no sign, no spaces.
pub fn parse_port(text: &str) -> Option<u16> {
    let digits_only = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits_only || text.len() > 5 {
        return None;
    }
    let port = text.parse::<u16>().ok()?;
    is_valid_port(port).then_some(port)
}

/// True for an adb serial: letters, digits and `_ . : -`, 1 to 64 bytes.
pub fn is_valid_serial(serial: &str) -> bool {
    fits(serial, MAX_SERIAL_LEN, b".:-")
}

/// True for an Android package name: letters, digits and `_ .`, 1 to 255 bytes.
pub fn is_valid_package(package: &str) -> bool {
    fits(package, MAX_PACKAGE_LEN, b".")
}

/// True for a platform-tools version label such as `37.0.3`: letters, digits and `_ . -`.
pub fn is_valid_version(version: &str) -> bool {
    fits(version, MAX_VERSION_LEN, b".-")
}

/// Returns `model` when it is safe to show (letters, digits, `_`, space and `. ( ) + -`,
/// 1 to 40 bytes); any other value is dropped, never repaired.
pub fn clean_model_name(model: &str) -> Option<&str> {
    fits(model, MAX_MODEL_LEN, b" .()+-").then_some(model)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// True when `text` has 1 to `max_len` bytes, each a letter, a digit, `_` or one of `extra`.
fn fits(text: &str, max_len: usize, extra: &[u8]) -> bool {
    let allowed = |byte: u8| is_word(byte) || extra.contains(&byte);
    (1..=max_len).contains(&text.len()) && text.bytes().all(allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_decimal_and_unprivileged() {
        assert_eq!(parse_port("8080"), Some(8080));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(parse_port("1024"), Some(1024));
        assert_eq!(parse_port("1023"), None);
        assert_eq!(parse_port("65536"), None);
        assert_eq!(parse_port("+8080"), None);
        assert_eq!(parse_port(" 8080"), None);
        assert_eq!(parse_port("8080;id"), None);
        assert_eq!(parse_port(""), None);
        assert_eq!(parse_port("008080"), None);
    }

    #[test]
    fn serials_follow_the_grammar() {
        assert!(is_valid_serial("a1b2c3d4"));
        assert!(is_valid_serial("emulator-5554"));
        assert!(is_valid_serial("192.168.0.2:5555"));
        assert!(!is_valid_serial(""));
        assert!(!is_valid_serial("a b"));
        assert!(!is_valid_serial("a;reboot"));
        assert!(!is_valid_serial("$(id)"));
        assert!(!is_valid_serial("s\u{e9}rie"));
        assert!(!is_valid_serial(&"a".repeat(MAX_SERIAL_LEN + 1)));
    }

    #[test]
    fn packages_follow_the_grammar() {
        assert!(is_valid_package("com.android.chrome"));
        assert!(is_valid_package("org.mozilla.firefox_beta"));
        assert!(!is_valid_package(""));
        assert!(!is_valid_package("com.android.chrome/.Main"));
        assert!(!is_valid_package("com.android chrome"));
        assert!(!is_valid_package("a-b"));
    }

    #[test]
    fn versions_follow_the_grammar() {
        assert!(is_valid_version("37.0.3"));
        assert!(is_valid_version("37.0.3-rc1"));
        assert!(!is_valid_version(""));
        assert!(!is_valid_version("37 0"));
        assert!(!is_valid_version(&"1".repeat(MAX_VERSION_LEN + 1)));
    }

    #[test]
    fn model_names_are_kept_or_dropped() {
        assert_eq!(clean_model_name("Mi MIX 2"), Some("Mi MIX 2"));
        assert_eq!(clean_model_name("SM-G960F (EU)"), Some("SM-G960F (EU)"));
        assert_eq!(clean_model_name(""), None);
        assert_eq!(clean_model_name("<b>phone</b>"), None);
        assert_eq!(clean_model_name("line\nbreak"), None);
        assert_eq!(clean_model_name(&"m".repeat(MAX_MODEL_LEN + 1)), None);
    }
}

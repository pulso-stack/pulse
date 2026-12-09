//! The compiled-in pin (URL, SHA-256, size) of the platform-tools download.
//!
//! `tools/platform-tools.json` is embedded at build time: a new adb version ships with a new
//! Pulso release, never through a remote manifest (plan 5.2). The pin is the trust decision
//! for Pulso's own download, so a pin without a SHA-256 is incomplete and nothing is
//! downloaded with it.

use std::fmt;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const PIN_JSON: &str = include_str!("../../../tools/platform-tools.json");

/// The only place Pulso downloads from.
pub const GOOGLE_BASE_URL: &str = "https://dl.google.com/android/repository/";

/// Largest zip a pin may describe.
pub const MAX_ZIP_SIZE: u64 = 64 * 1024 * 1024;

/// Longest file name a pin may have.
const MAX_FILE_NAME: usize = 80;

/// The operating systems Pulso ships for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    /// Windows (x64).
    Windows,
    /// macOS (universal).
    MacOs,
}

impl HostOs {
    /// The OS this build runs on; `None` on Linux, which is a CI convenience only.
    pub fn current() -> Option<Self> {
        if cfg!(windows) {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::MacOs)
        } else {
            None
        }
    }

    /// File name of the adb binary on this OS.
    pub fn adb_file_name(self) -> &'static str {
        match self {
            Self::Windows => "adb.exe",
            Self::MacOs => "adb",
        }
    }
}

/// The pinned download of one OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// platform-tools version, for example `37.0.3`.
    pub version: String,
    /// File name below [`GOOGLE_BASE_URL`].
    pub file_name: String,
    /// Exact size of the zip in bytes.
    pub size: u64,
    /// SHA-256 of the zip in lower-case hex; `None` until CI has recorded it (the key is
    /// then missing from the file).
    pub sha256: Option<String>,
    /// SHA-1 that Google publishes, kept for the cross-check in CI only.
    pub sha1: String,
}

impl Pin {
    /// Returns true when the pin can be used for a download.
    pub fn is_complete(&self) -> bool {
        self.sha256.is_some()
    }
}

/// Everything in `tools/platform-tools.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinFile {
    /// platform-tools version shared by both downloads.
    pub version: String,
    /// The Windows download.
    pub windows: Pin,
    /// The macOS download.
    pub macos: Pin,
}

impl PinFile {
    /// The pin of one OS.
    pub fn for_os(&self, os: HostOs) -> &Pin {
        match os {
            HostOs::Windows => &self.windows,
            HostOs::MacOs => &self.macos,
        }
    }
}

/// Why a pin file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    /// The file is not the expected JSON.
    Json(String),
    /// The named field fails its grammar.
    Field(&'static str),
}

impl fmt::Display for PinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(detail) => write!(f, "platform-tools pin is not valid JSON: {detail}"),
            Self::Field(name) => write!(f, "platform-tools pin has a bad `{name}`"),
        }
    }
}

impl std::error::Error for PinError {}

#[derive(Deserialize)]
struct RawFile {
    version: String,
    windows: RawPin,
    macos: RawPin,
}

#[derive(Deserialize)]
struct RawPin {
    url: String,
    sha1: String,
    sha256: Option<String>,
    size: u64,
}

fn is_lower_hex_digit(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(is_lower_hex_digit)
}

fn is_zip_name(name: &str) -> bool {
    let length_ok = name.len() > 4 && name.len() <= MAX_FILE_NAME;
    let shape_ok = name.ends_with(".zip") && !name.starts_with('.');
    let bytes_ok = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    length_ok && shape_ok && bytes_ok
}

fn parse_part(part: &str) -> Option<u32> {
    let plausible = !part.is_empty() && part.len() <= 4;
    if !plausible || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// Parses a platform-tools version of the form `major.minor.micro`.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split('.');
    let major = parse_part(parts.next()?)?;
    let minor = parse_part(parts.next()?)?;
    let micro = parse_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, micro))
}

fn check_pin(version: &str, raw: RawPin) -> Result<Pin, PinError> {
    let file_name = raw.url.strip_prefix(GOOGLE_BASE_URL).unwrap_or("");
    if !is_zip_name(file_name) {
        return Err(PinError::Field("url"));
    }
    if !is_lower_hex(&raw.sha1, 40) {
        return Err(PinError::Field("sha1"));
    }
    let hash = raw.sha256.as_deref();
    if hash.is_some_and(|text| !is_lower_hex(text, 64)) {
        return Err(PinError::Field("sha256"));
    }
    if raw.size == 0 || raw.size > MAX_ZIP_SIZE {
        return Err(PinError::Field("size"));
    }
    Ok(Pin {
        version: version.to_owned(),
        file_name: file_name.to_owned(),
        size: raw.size,
        sha256: raw.sha256,
        sha1: raw.sha1,
    })
}

/// Parses and validates the text of a pin file.
pub fn parse_pin_file(json: &str) -> Result<PinFile, PinError> {
    let raw: RawFile = serde_json::from_str(json).map_err(|e| PinError::Json(e.to_string()))?;
    if parse_version(&raw.version).is_none() {
        return Err(PinError::Field("version"));
    }
    let windows = check_pin(&raw.version, raw.windows)?;
    let macos = check_pin(&raw.version, raw.macos)?;
    Ok(PinFile {
        version: raw.version,
        windows,
        macos,
    })
}

/// The pin compiled into this build.
pub fn compiled() -> Result<PinFile, PinError> {
    parse_pin_file(PIN_JSON)
}

/// Lower-case hex of `bytes`.
pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

/// SHA-256 of `data` in lower-case hex.
pub fn sha256_hex(data: &[u8]) -> String {
    to_hex(Sha256::digest(data).as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_URL: &str = "https://dl.google.com/android/repository/platform-tools_r37.0.3-win.zip";

    fn pin_json(url: &str, sha1: &str, sha256: &str, size: &str) -> String {
        let one = format!(r#"{{"url":"{url}","sha1":"{sha1}","sha256":{sha256},"size":{size}}}"#);
        format!(r#"{{"_comment":"x","version":"37.0.3","windows":{one},"macos":{one}}}"#)
    }

    fn good_sha1() -> String {
        "7fea85bc18d0480bc81d3603952d666f49496e5a".to_owned()
    }

    #[test]
    fn the_compiled_pin_is_valid() {
        let pins = compiled().expect("tools/platform-tools.json must be a valid pin");
        assert_eq!(pins.version, "37.0.3");
        assert_eq!(pins.windows.file_name, "platform-tools_r37.0.3-win.zip");
        assert_eq!(pins.macos.file_name, "platform-tools_r37.0.3-darwin.zip");
        assert_eq!(pins.windows.size, 8_188_601);
        assert_eq!(pins.macos.size, 16_597_626);
        assert_eq!(pins.for_os(HostOs::Windows), &pins.windows);
        assert_eq!(pins.for_os(HostOs::MacOs), &pins.macos);
        assert_eq!(pins.windows.is_complete(), pins.windows.sha256.is_some());
    }

    #[test]
    fn a_pin_without_sha256_is_incomplete() {
        let json = pin_json(WIN_URL, &good_sha1(), "null", "10");
        let pins = parse_pin_file(&json).expect("valid");
        assert!(!pins.windows.is_complete());

        // The way the file is committed until CI has measured the hash: no key at all.
        let without_key = json.replace(r#""sha256":null,"#, "");
        assert!(!without_key.contains("sha256"));
        let pins = parse_pin_file(&without_key).expect("valid");
        assert!(!pins.windows.is_complete());
        assert!(!pins.macos.is_complete());

        let hash = "ab".repeat(32);
        let json = pin_json(WIN_URL, &good_sha1(), &format!("\"{hash}\""), "10");
        let pins = parse_pin_file(&json).expect("valid");
        assert!(pins.windows.is_complete());
        assert_eq!(pins.windows.sha256.as_deref(), Some(hash.as_str()));
    }

    fn refusal(url: &str, sha1: &str, sha256: &str, size: &str) -> PinError {
        let json = pin_json(url, sha1, sha256, size);
        parse_pin_file(&json).expect_err("must be refused")
    }

    #[test]
    fn bad_fields_are_refused() {
        let sha1 = good_sha1();
        let bad_url = PinError::Field("url");
        let other = "https://example.com/a.zip";
        assert_eq!(refusal(other, &sha1, "null", "10"), bad_url);
        let plain = "http://dl.google.com/android/repository/a.zip";
        assert_eq!(refusal(plain, &sha1, "null", "10"), bad_url);
        let dots = format!("{GOOGLE_BASE_URL}../a.zip");
        assert_eq!(refusal(&dots, &sha1, "null", "10"), bad_url);
        let exe = format!("{GOOGLE_BASE_URL}a.exe");
        assert_eq!(refusal(&exe, &sha1, "null", "10"), bad_url);

        let bad_sha1 = PinError::Field("sha1");
        assert_eq!(refusal(WIN_URL, "abc", "null", "10"), bad_sha1);
        let bad_sha256 = PinError::Field("sha256");
        assert_eq!(refusal(WIN_URL, &sha1, "\"ABCD\"", "10"), bad_sha256);
        let bad_size = PinError::Field("size");
        assert_eq!(refusal(WIN_URL, &sha1, "null", "0"), bad_size);
        let huge = "99999999999";
        assert_eq!(refusal(WIN_URL, &sha1, "null", huge), bad_size);

        assert!(matches!(parse_pin_file("{"), Err(PinError::Json(_))));
        assert!(matches!(parse_pin_file("{}"), Err(PinError::Json(_))));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("37.0.3"), Some((37, 0, 3)));
        assert_eq!(parse_version("35.0.0"), Some((35, 0, 0)));
        assert!(parse_version("37.0.3") > parse_version("35.0.0"));
        assert!(parse_version("9.9.9") < parse_version("35.0.0"));
        assert_eq!(parse_version("37.0"), None);
        assert_eq!(parse_version("37.0.3.1"), None);
        assert_eq!(parse_version("37.0.x"), None);
        assert_eq!(parse_version("37..3"), None);
        assert_eq!(parse_version("+1.0.0"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn hashes() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(b"abc"), expected);
    }
}

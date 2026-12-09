//! Error type of the adb layer.

use std::fmt;

/// Failure of an adb operation.
#[derive(Debug)]
#[non_exhaustive]
pub enum AdbError {
    /// The named function is a stub until its milestone lands.
    NotImplemented(&'static str),
    /// The connection to the adb server failed.
    Io(std::io::Error),
    /// The adb server did not answer in time.
    Timeout,
    /// The adb server sent something outside the protocol, or a field failed validation.
    Protocol(String),
    /// The adb server answered `FAIL` with this (validated) message.
    Refused(String),
}

impl fmt::Display for AdbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotImplemented(what) => write!(f, "{what} is not implemented yet"),
            Self::Io(error) => write!(f, "adb connection error: {error}"),
            Self::Timeout => write!(f, "the adb server did not answer in time"),
            Self::Protocol(detail) => write!(f, "adb protocol error: {detail}"),
            Self::Refused(detail) => write!(f, "adb refused the request: {detail}"),
        }
    }
}

impl std::error::Error for AdbError {}

impl From<std::io::Error> for AdbError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

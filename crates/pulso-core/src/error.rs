//! Error type shared by the core modules.

use std::fmt;

use crate::http::listen::PortError;

/// Failure of a core operation.
#[derive(Debug)]
#[non_exhaustive]
pub enum CoreError {
    /// The named function is a stub until its milestone lands.
    NotImplemented(&'static str),
    /// A file or socket operation failed.
    Io(std::io::Error),
    /// JSON could not be written or read.
    Json(serde_json::Error),
    /// A setting holds a value that is not allowed; the text names the setting.
    InvalidConfig(String),
    /// The named environment variable, needed to find the user's folders, is missing.
    NoUserDirectory(&'static str),
    /// No port could be opened for the dashboard.
    Port(PortError),
    /// The log could not be started.
    Logging(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotImplemented(what) => write!(f, "{what} is not implemented yet"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
            Self::InvalidConfig(what) => write!(f, "invalid setting: {what}"),
            Self::NoUserDirectory(name) => write!(f, "{name} is not set to a usable folder"),
            Self::Port(error) => write!(f, "{error}"),
            Self::Logging(what) => write!(f, "the log could not be started: {what}"),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<std::io::Error> for CoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for CoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<PortError> for CoreError {
    fn from(error: PortError) -> Self {
        Self::Port(error)
    }
}

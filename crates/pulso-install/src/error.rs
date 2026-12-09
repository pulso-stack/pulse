//! Error type of the install layer.

use std::fmt;

/// Failure of an install, uninstall, autostart, quit or migration step.
#[derive(Debug)]
#[non_exhaustive]
pub enum InstallError {
    /// The named function is not available on this OS.
    NotImplemented(&'static str),
    /// A file, registry or process operation failed.
    Io(std::io::Error),
    /// A step failed; the text says which and why.
    Message(String),
    /// The operation was refused for safety (a link in the way, a foreign file, Pulso
    /// still running); nothing was changed.
    Refused(String),
    /// The user cancelled.
    Cancelled,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotImplemented(what) => write!(f, "{what} is not implemented on this system"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Message(text) => f.write_str(text),
            Self::Refused(text) => write!(f, "refused: {text}"),
            Self::Cancelled => f.write_str("cancelled by the user"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<std::io::Error> for InstallError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

//! Log setup: `log` + `flexi_logger`, v0 line format, 1 MB x 3 files.
//!
//! This is the only module that names `flexi_logger`. A line looks like the v0 scripts wrote
//! it, local time, two spaces, text: `2026-12-07 21:40:03  Pulso: server at ...`. Warnings and
//! errors start their text with `WARNING: ` or `ERROR: `. Control characters in a message
//! become spaces, so a string that came from a phone or a file cannot forge a second line.
//!
//! The current file is `pulso_rCURRENT.log`; at 1 MB it is renamed to `pulso_r00000.log`,
//! `pulso_r00001.log`, ... and only the two newest of those are kept.

use std::io::{self, Write};
use std::path::Path;

use flexi_logger::{
    Cleanup, Criterion, DeferredNow, Duplicate, FileSpec, Logger, LoggerHandle, Naming,
};
use log::{Level, Record};

use crate::error::CoreError;

/// What is logged: `info` and above.
const LEVEL: &str = "info";

/// First part of every log file name.
pub const BASENAME: &str = "pulso";

/// Size at which the current log file is rotated.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Rotated files kept beside the current one (three files in total).
pub const ROTATED_FILES: usize = 2;

/// Time stamp of a log line, as v0 wrote it.
const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Keeps the logger alive. Dropping it stops logging to the file, so the owner keeps it until
/// the process ends.
pub struct LogHandle {
    inner: LoggerHandle,
}

impl LogHandle {
    /// Writes everything that is still buffered.
    pub fn flush(&self) {
        self.inner.flush();
    }
}

/// Starts logging into `log_dir` (created when missing). `also_stderr` copies every line to
/// standard error. A process has one logger: a second call of `init` or `init_stderr` returns
/// `CoreError::Logging`.
pub fn init(log_dir: &Path, also_stderr: bool) -> Result<LogHandle, CoreError> {
    std::fs::create_dir_all(log_dir)?;
    let spec = FileSpec::default().directory(log_dir).basename(BASENAME);
    let size = Criterion::Size(MAX_LOG_BYTES);
    let keep = Cleanup::KeepLogFiles(ROTATED_FILES);
    let logger = Logger::try_with_str(LEVEL).map_err(logging_error)?;
    let logger = logger.log_to_file(spec).format(format_line).append();
    let logger = logger.rotate(size, Naming::Numbers, keep);
    let duplicate = match also_stderr {
        true => Duplicate::All,
        false => Duplicate::None,
    };
    let logger = logger.duplicate_to_stderr(duplicate);
    let inner = logger.start().map_err(logging_error)?;
    Ok(LogHandle { inner })
}

/// Starts logging to standard error only (`pulso-headless`).
pub fn init_stderr() -> Result<LogHandle, CoreError> {
    let logger = Logger::try_with_str(LEVEL).map_err(logging_error)?;
    let logger = logger.log_to_stderr().format(format_line);
    let inner = logger.start().map_err(logging_error)?;
    Ok(LogHandle { inner })
}

fn logging_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::Logging(error.to_string())
}

/// Writes one record as `YYYY-MM-DD HH:MM:SS  text` (no line break: the writer adds it).
pub fn format_line(
    out: &mut dyn Write,
    now: &mut DeferredNow,
    record: &Record<'_>,
) -> io::Result<()> {
    let stamp = now.format(TIME_FORMAT);
    let text = line_text(record.level(), &record.args().to_string());
    write!(out, "{stamp}  {text}")
}

fn level_label(level: Level) -> &'static str {
    match level {
        Level::Error => "ERROR: ",
        Level::Warn => "WARNING: ",
        Level::Info | Level::Debug | Level::Trace => "",
    }
}

/// The text of a line: the level label, then the message with every control character
/// (line breaks included) replaced by a space.
fn line_text(level: Level, message: &str) -> String {
    let mut line = String::from(level_label(level));
    for symbol in message.chars() {
        match symbol.is_control() {
            true => line.push(' '),
            false => line.push(symbol),
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_stamp_is_the_one_v0_wrote() {
        let mut now = DeferredNow::new();
        let stamp = now.format(TIME_FORMAT).to_string();
        let pattern = "dddd-dd-dd dd:dd:dd";
        assert_eq!(stamp.len(), pattern.len(), "{stamp}");
        for (kind, symbol) in pattern.chars().zip(stamp.chars()) {
            let fits = match kind {
                'd' => symbol.is_ascii_digit(),
                other => other == symbol,
            };
            assert!(fits, "{stamp}");
        }
    }

    #[test]
    fn plain_lines_have_no_label() {
        assert_eq!(line_text(Level::Info, "hello"), "hello");
        assert_eq!(line_text(Level::Debug, "hello"), "hello");
    }

    #[test]
    fn warnings_and_errors_are_labelled() {
        assert_eq!(line_text(Level::Warn, "careful"), "WARNING: careful");
        assert_eq!(line_text(Level::Error, "broken"), "ERROR: broken");
    }

    #[test]
    fn a_message_cannot_start_a_second_line() {
        let message = "one\r\n2026-01-01 00:00:00  forged\ttab";
        let expected = "one  2026-01-01 00:00:00  forged tab";
        assert_eq!(line_text(Level::Info, message), expected);
    }
}

//! Stderr logger with Python's line format:
//! `%(asctime)s - %(name)s - %(levelname)s - %(message)s`.
//!
//! The timestamp is local time with milliseconds, like Python's `asctime`.
//! The logger "name" is the Rust module path instead of the Python module.

use std::io::Write;

use log::{Level, LevelFilter, Log, Metadata, Record};

/// Python's level names (`Warn` is `WARNING`).
#[must_use]
pub fn level_name(level: Level) -> &'static str {
    match level {
        Level::Error => "ERROR",
        Level::Warn => "WARNING",
        Level::Info => "INFO",
        Level::Debug => "DEBUG",
        Level::Trace => "TRACE",
    }
}

/// Formats one log line, without the trailing newline.
#[must_use]
pub fn format_line(timestamp: &str, target: &str, level: Level, message: &str) -> String {
    format!("{timestamp} - {target} - {} - {message}", level_name(level))
}

/// Current local time as `YYYY-MM-DD HH:MM:SS,mmm`. Empty if formatting
/// fails, which a fixed, valid format never does.
fn timestamp() -> String {
    let now = jiff::ZonedDateTime::now();
    jiff::fmt::strtime::format("%Y-%m-%d %H:%M:%S,%3f", &now).unwrap_or_default()
}

struct StderrLogger {
    level: LevelFilter,
}

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_line(
            &timestamp(),
            record.target(),
            record.level(),
            &record.args().to_string(),
        );
        // A failed write to stderr (e.g. a closed pipe) is ignored, never a panic.
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

/// Installs the stderr logger at `level`. Only the first call has an effect.
pub fn init(level: LevelFilter) {
    if log::set_boxed_logger(Box::new(StderrLogger { level })).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_names() {
        let cases = [
            (Level::Error, "ERROR"),
            (Level::Warn, "WARNING"),
            (Level::Info, "INFO"),
            (Level::Debug, "DEBUG"),
            (Level::Trace, "TRACE"),
        ];
        for (level, name) in cases {
            assert_eq!(level_name(level), name);
        }
    }

    #[test]
    fn line_format() {
        assert_eq!(
            format_line("2026-11-28 10:00:00,123", "isanager", Level::Warn, "hi"),
            "2026-11-28 10:00:00,123 - isanager - WARNING - hi"
        );
    }

    #[test]
    fn timestamp_shape() {
        let ts = timestamp();
        let shape = "dddd-dd-dd dd:dd:dd,ddd";
        assert_eq!(ts.len(), shape.len(), "{ts}");
        for (c, s) in ts.bytes().zip(shape.bytes()) {
            if s == b'd' {
                assert!(c.is_ascii_digit(), "{ts}");
            } else {
                assert_eq!(c, s, "{ts}");
            }
        }
    }

    #[test]
    fn enabled_respects_level() {
        let logger = StderrLogger {
            level: LevelFilter::Info,
        };
        let meta = |level| Metadata::builder().level(level).build();
        assert!(logger.enabled(&meta(Level::Error)));
        assert!(logger.enabled(&meta(Level::Info)));
        assert!(!logger.enabled(&meta(Level::Debug)));
        // Disabled records return before writing anything.
        logger.log(&Record::builder().level(Level::Debug).build());
        logger.flush();
    }
}

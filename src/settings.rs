//! Config directory (`docs/decisions.md` D1) and the `isanager.ini` settings file
//! (D20), which replaces Python's `.env` and `LOG_LEVEL`.
//!
//! Everything here is pure or takes an injected env lookup, so it is tested
//! without touching the process environment.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use log::LevelFilter;
use thiserror::Error;

/// Name of the settings file inside the config dir.
pub const SETTINGS_FILE: &str = "isanager.ini";

/// Errors that stop the run before anything else happens (exit 2, D11).
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("cannot find the config directory: set ISANAGER_CONFIG_DIR, XDG_CONFIG_HOME or HOME")]
    NoConfigDir,
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error(
        "invalid log level '{value}' in {}, expected one of error, warning, info, debug",
        path.display()
    )]
    InvalidLogLevel { path: PathBuf, value: String },
}

/// Resolves the config dir: `$ISANAGER_CONFIG_DIR` if non empty, else
/// `$XDG_CONFIG_HOME/isanager` if non empty and absolute (XDG spec), else
/// `$HOME/.config/isanager` if `HOME` is non empty.
///
/// # Errors
///
/// [`SettingsError::NoConfigDir`] when none of the three applies.
pub fn config_dir<F>(lookup: F) -> Result<PathBuf, SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let non_empty = |name: &str| lookup(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = non_empty("ISANAGER_CONFIG_DIR") {
        return Ok(dir);
    }
    if let Some(xdg) = non_empty("XDG_CONFIG_HOME").filter(|p| p.is_absolute()) {
        return Ok(xdg.join("isanager"));
    }
    non_empty("HOME")
        .map(|home| home.join(".config").join("isanager"))
        .ok_or(SettingsError::NoConfigDir)
}

/// A line of the settings file that was skipped, reported as a warning once
/// the logger is installed (lenient, like python-dotenv, see D20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredLine {
    /// 1 based line number.
    pub line: usize,
}

impl fmt::Display for IgnoredLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{SETTINGS_FILE} line {} ignored", self.line)
    }
}

/// The values isanager reads from `isanager.ini`, still unvalidated.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IniValues {
    /// `level` in `[logging]`, last occurrence wins.
    pub log_level: Option<String>,
    pub ignored: Vec<IgnoredLine>,
}

/// Parses the settings file: `[section]` headers and `key = value` lines.
/// Blank lines and lines starting with `;` or `#` are skipped. Section and key
/// names are case insensitive, unknown ones are ignored. Any other line, or a
/// key before the first section, is recorded in [`IniValues::ignored`].
/// A leading UTF-8 byte order mark is skipped.
#[must_use]
pub fn parse_ini(content: &str) -> IniValues {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut values = IniValues::default();
    let mut section: Option<String> = None;
    for (index, raw) in content.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = Some(name.trim().to_lowercase());
            continue;
        }
        match (section.as_deref(), line.split_once('=')) {
            (Some(section), Some((key, value))) if !key.trim().is_empty() => {
                if section == "logging" && key.trim().eq_ignore_ascii_case("level") {
                    values.log_level = Some(value.trim().to_owned());
                }
            }
            _ => values.ignored.push(IgnoredLine { line: index + 1 }),
        }
    }
    values
}

/// Maps a level name to a filter. Exact lowercase match, as in Python.
#[must_use]
pub fn parse_log_level(value: &str) -> Option<LevelFilter> {
    match value {
        "error" => Some(LevelFilter::Error),
        "warning" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        _ => None,
    }
}

/// Settings resolved at startup.
#[derive(Debug)]
pub struct Settings {
    pub config_dir: PathBuf,
    pub log_level: LevelFilter,
    /// Path of the settings file when it exists.
    pub loaded_from: Option<PathBuf>,
    pub ignored: Vec<IgnoredLine>,
}

/// Loads `isanager.ini` from `config_dir`. A missing file means defaults
/// (level `error`).
///
/// # Errors
///
/// [`SettingsError::Unreadable`] when the file exists but cannot be read as
/// UTF-8 text, [`SettingsError::InvalidLogLevel`] for an unknown level.
pub fn load(config_dir: &Path) -> Result<Settings, SettingsError> {
    let path = config_dir.join(SETTINGS_FILE);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => Some(content),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(SettingsError::Unreadable { path, source }),
    };
    let values = content.as_deref().map_or_default(parse_ini);
    let log_level = match values.log_level {
        None => LevelFilter::Error,
        Some(value) => parse_log_level(&value).ok_or_else(|| SettingsError::InvalidLogLevel {
            path: path.clone(),
            value,
        })?,
    };
    Ok(Settings {
        config_dir: config_dir.to_owned(),
        log_level,
        loaded_from: content.map(|_| path),
        ignored: values.ignored,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    /// Env vars visible to the lookup, and the expected dir (`None`: error).
    type ConfigDirCase<'a> = (&'a [(&'a str, &'a str)], Option<&'a str>);

    #[test]
    fn config_dir_resolution() {
        let cases: &[ConfigDirCase] = &[
            (
                &[
                    ("ISANAGER_CONFIG_DIR", "/cfg"),
                    ("XDG_CONFIG_HOME", "/xdg"),
                    ("HOME", "/h"),
                ],
                Some("/cfg"),
            ),
            (&[("ISANAGER_CONFIG_DIR", "rel")], Some("rel")),
            (
                &[
                    ("ISANAGER_CONFIG_DIR", ""),
                    ("XDG_CONFIG_HOME", "/xdg"),
                    ("HOME", "/h"),
                ],
                Some("/xdg/isanager"),
            ),
            (
                &[("XDG_CONFIG_HOME", "relative"), ("HOME", "/h")],
                Some("/h/.config/isanager"),
            ),
            (
                &[("XDG_CONFIG_HOME", ""), ("HOME", "/h")],
                Some("/h/.config/isanager"),
            ),
            (&[("HOME", "/h")], Some("/h/.config/isanager")),
            (&[("HOME", "")], None),
            (&[("XDG_CONFIG_HOME", "relative")], None),
            (&[], None),
        ];
        for (vars, expected) in cases {
            let got = config_dir(lookup(vars));
            match expected {
                Some(dir) => assert_eq!(got.ok(), Some(PathBuf::from(dir)), "vars: {vars:?}"),
                None => assert!(
                    matches!(got, Err(SettingsError::NoConfigDir)),
                    "vars: {vars:?}"
                ),
            }
        }
    }

    #[test]
    fn ini_parsing() {
        let cases: &[(&str, Option<&str>, &[usize])] = &[
            ("", None, &[]),
            ("\n  \n", None, &[]),
            ("[logging]\nlevel = debug\n", Some("debug"), &[]),
            ("[logging]\nlevel=info", Some("info"), &[]),
            (
                "  [ Logging ]  \n  LEVEL   =   warning  \n",
                Some("warning"),
                &[],
            ),
            (
                "; comment\n# comment\n[logging]\n# level = info\nlevel = error",
                Some("error"),
                &[],
            ),
            (
                "[logging]\nlevel = info\nlevel = debug\n",
                Some("debug"),
                &[],
            ),
            ("[logging]\nlevel = a=b\n", Some("a=b"), &[]),
            ("[logging]\nlevel =\n", Some(""), &[]),
            (
                "[logging]\nlevel = debug ; inline\n",
                Some("debug ; inline"),
                &[],
            ),
            ("[other]\nlevel = debug\n", None, &[]),
            ("[logging]\nother = 1\n", None, &[]),
            (
                "[logging]\nlevel = info\n[other]\nlevel = debug\n",
                Some("info"),
                &[],
            ),
            ("level = debug\n[logging]\n", None, &[1]),
            (
                "[logging]\njunk\n= value\nlevel = info\n[broken\n",
                Some("info"),
                &[2, 3, 5],
            ),
            ("\u{feff}[logging]\nlevel = info\n", Some("info"), &[]),
        ];
        for (content, level, ignored) in cases {
            let values = parse_ini(content);
            assert_eq!(values.log_level.as_deref(), *level, "content: {content:?}");
            let lines: Vec<usize> = values.ignored.iter().map(|i| i.line).collect();
            assert_eq!(lines, *ignored, "content: {content:?}");
        }
    }

    #[test]
    fn log_level_names() {
        let cases = [
            ("error", Some(LevelFilter::Error)),
            ("warning", Some(LevelFilter::Warn)),
            ("info", Some(LevelFilter::Info)),
            ("debug", Some(LevelFilter::Debug)),
            ("DEBUG", None),
            ("warn", None),
            ("", None),
        ];
        for (value, expected) in cases {
            assert_eq!(parse_log_level(value), expected, "value: {value:?}");
        }
    }

    #[test]
    fn ignored_line_message() {
        assert_eq!(
            IgnoredLine { line: 3 }.to_string(),
            "isanager.ini line 3 ignored"
        );
    }

    #[test]
    fn load_missing_file_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let settings = load(dir.path()).unwrap();
        assert_eq!(settings.config_dir, dir.path());
        assert_eq!(settings.log_level, LevelFilter::Error);
        assert_eq!(settings.loaded_from, None);
        assert_eq!(settings.ignored, Vec::new());
    }

    #[test]
    fn load_reads_level_and_ignored_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, "junk\n[logging]\nlevel = info\n").unwrap();
        let settings = load(dir.path()).unwrap();
        assert_eq!(settings.log_level, LevelFilter::Info);
        assert_eq!(settings.loaded_from, Some(path));
        assert_eq!(settings.ignored, vec![IgnoredLine { line: 1 }]);
    }

    #[test]
    fn load_file_without_level_uses_default() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), "[logging]\n").unwrap();
        assert_eq!(load(dir.path()).unwrap().log_level, LevelFilter::Error);
    }

    #[test]
    fn load_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);

        std::fs::write(&path, "[logging]\nlevel = Info\n").unwrap();
        let err = load(dir.path()).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "invalid log level 'Info' in {}, expected one of error, warning, info, debug",
                path.display()
            )
        );

        std::fs::write(&path, b"[logging]\nlevel = \xff\n").unwrap();
        let err = load(dir.path()).unwrap_err();
        assert!(matches!(err, SettingsError::Unreadable { .. }), "{err}");

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let err = load(dir.path()).unwrap_err();
        assert!(
            err.to_string()
                .starts_with(&format!("cannot read {}: ", path.display())),
            "{err}"
        );
    }

    #[test]
    fn no_config_dir_message() {
        assert_eq!(
            SettingsError::NoConfigDir.to_string(),
            "cannot find the config directory: set ISANAGER_CONFIG_DIR, XDG_CONFIG_HOME or HOME"
        );
    }
}

//! Config directory (`docs/decisions.md` D1) and the `isanager.ini` settings file
//! (D20), which replaces Python's `.env` and `LOG_LEVEL`, and holds the base
//! directory of relative service paths (D15) and the location of the service
//! list (D29).
//!
//! Everything here is pure or takes an injected env lookup, so it is tested
//! without touching the process environment.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use log::LevelFilter;
use thiserror::Error;

use crate::config::CONFIG_FILE;
use crate::expand::{ExpandError, expand};

/// Resolves the state dir, where `suspend` saves its list (D34):
/// `$XDG_STATE_HOME/isanager` if non empty and absolute (XDG spec), else
/// `$HOME/.local/state/isanager` if `HOME` is non empty.
///
/// # Errors
///
/// [`SettingsError::NoStateDir`] when neither applies.
pub fn state_dir<F>(lookup: F) -> Result<PathBuf, SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let non_empty = |name: &str| lookup(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(xdg) = non_empty("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
        return Ok(xdg.join("isanager"));
    }
    non_empty("HOME")
        .map(|home| home.join(".local").join("state").join("isanager"))
        .ok_or(SettingsError::NoStateDir)
}

/// Name of the settings file inside the config dir.
pub const SETTINGS_FILE: &str = "isanager.ini";

/// Errors that stop the run before anything else happens (exit 2, D11).
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("cannot find the config directory: set ISANAGER_CONFIG_DIR, XDG_CONFIG_HOME or HOME")]
    NoConfigDir,
    #[error("cannot find the state directory: set XDG_STATE_HOME or HOME")]
    NoStateDir,
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error(
        "invalid log level '{value}' in {}, expected one of error, warning, info, debug",
        path.display()
    )]
    InvalidLogLevel { path: PathBuf, value: String },
    /// A path setting (`base_dir`, `config_file`) that is not absolute once
    /// expanded.
    #[error("invalid {key} '{value}' in {}: must be an absolute path", path.display())]
    InvalidPath {
        key: &'static str,
        path: PathBuf,
        value: String,
    },
    /// A variable in a path setting that is not set.
    #[error("{source} in {}", path.display())]
    PathVar { path: PathBuf, source: ExpandError },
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
    /// `[services] base_dir`, as written.
    pub base_dir: Option<String>,
    /// `[services] config_file`, as written.
    pub config_file: Option<String>,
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
                let key = key.trim();
                let value = Some(value.trim().to_owned());
                if section == "logging" && key.eq_ignore_ascii_case("level") {
                    values.log_level = value;
                } else if section == "services" && key.eq_ignore_ascii_case("base_dir") {
                    values.base_dir = value;
                } else if section == "services" && key.eq_ignore_ascii_case("config_file") {
                    values.config_file = value;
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
    /// The service list: `[services] config_file`, or `config.yaml` in the
    /// config dir (D29).
    pub config_file: PathBuf,
    /// Whether `config_file` came from `isanager.ini`.
    pub config_file_set: bool,
    /// Where relative service paths start: `[services] base_dir`, otherwise
    /// the folder of a `config_file` from `isanager.ini` (D15, D29). `None`:
    /// they start from the current directory.
    pub base_dir: Option<PathBuf>,
    /// Whether `base_dir` is the folder of `config_file`.
    pub base_dir_derived: bool,
    pub ignored: Vec<IgnoredLine>,
}

/// Loads `isanager.ini` from `config_dir`. A missing file means defaults
/// (level `error`, `config.yaml` in `config_dir`, no base dir). `base_dir`
/// and `config_file` are expanded like a service path with `lookup`, and an
/// empty value means not set. Without `base_dir`, relative service paths
/// start from the folder of a `config_file` set here (D29).
///
/// # Errors
///
/// [`SettingsError::Unreadable`] when the file exists but cannot be read as
/// UTF-8 text, [`SettingsError::InvalidLogLevel`] for an unknown level,
/// [`SettingsError::PathVar`] for a variable that is not set and
/// [`SettingsError::InvalidPath`] when an expanded path setting is not
/// absolute.
pub fn load<F>(config_dir: &Path, lookup: F) -> Result<Settings, SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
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
    let base_dir = absolute_setting("base_dir", values.base_dir, &path, &lookup)?;
    let config_file = absolute_setting("config_file", values.config_file, &path, &lookup)?;
    let derived = config_file
        .as_deref()
        .and_then(Path::parent)
        .filter(|_| base_dir.is_none())
        .map(Path::to_owned);
    Ok(Settings {
        config_dir: config_dir.to_owned(),
        log_level,
        loaded_from: content.map(|_| path),
        config_file_set: config_file.is_some(),
        config_file: config_file.unwrap_or_else(|| config_dir.join(CONFIG_FILE)),
        base_dir_derived: derived.is_some(),
        base_dir: base_dir.or(derived),
        ignored: values.ignored,
    })
}

/// Expands the path setting `key` (`value` as written in the settings file
/// at `path`) with `lookup`. An empty or missing value is `None`.
fn absolute_setting<F>(
    key: &'static str,
    value: Option<String>,
    path: &Path,
    lookup: &F,
) -> Result<Option<PathBuf>, SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let expanded = expand(&value, lookup).map_err(|source| SettingsError::PathVar {
        path: path.to_owned(),
        source,
    })?;
    if !expanded.is_absolute() {
        return Err(SettingsError::InvalidPath {
            key,
            path: path.to_owned(),
            value,
        });
    }
    Ok(Some(expanded))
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
    fn state_dir_resolution() {
        let cases: &[ConfigDirCase] = &[
            (
                &[("XDG_STATE_HOME", "/st"), ("HOME", "/h")],
                Some("/st/isanager"),
            ),
            (
                &[("XDG_STATE_HOME", "rel"), ("HOME", "/h")],
                Some("/h/.local/state/isanager"),
            ),
            (
                &[("XDG_STATE_HOME", ""), ("HOME", "/h")],
                Some("/h/.local/state/isanager"),
            ),
            (&[("HOME", "/h")], Some("/h/.local/state/isanager")),
            (&[("HOME", "")], None),
            (&[], None),
        ];
        for (vars, expected) in cases {
            let got = state_dir(lookup(vars)).ok();
            assert_eq!(got, expected.map(PathBuf::from), "vars: {vars:?}");
        }
        assert_eq!(
            SettingsError::NoStateDir.to_string(),
            "cannot find the state directory: set XDG_STATE_HOME or HOME"
        );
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
    fn ini_base_dir() {
        let cases: &[(&str, Option<&str>)] = &[
            ("[services]\nbase_dir = /srv\n", Some("/srv")),
            ("  [ Services ]\n  BASE_DIR=/a b  \n", Some("/a b")),
            ("[services]\nbase_dir =\n", Some("")),
            ("[services]\nbase_dir = /a\nbase_dir = /b\n", Some("/b")),
            ("[logging]\nbase_dir = /srv\n", None),
            ("[services]\nlevel = debug\n", None),
        ];
        for (content, expected) in cases {
            let values = parse_ini(content);
            assert_eq!(
                values.base_dir.as_deref(),
                *expected,
                "content: {content:?}"
            );
            assert_eq!(values.log_level, None, "content: {content:?}");
        }
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    /// `base_dir` value, env, and the expected dir or error message (where
    /// `{ini}` stands for the settings file path).
    type BaseDirCase<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        Result<Option<&'a str>, &'a str>,
    );

    #[test]
    fn load_base_dir() {
        let cases: &[BaseDirCase] = &[
            ("/srv/services", &[], Ok(Some("/srv/services"))),
            ("${BASE}/svc", &[("BASE", "/data")], Ok(Some("/data/svc"))),
            ("$BASE", &[("BASE", "/data")], Ok(Some("/data"))),
            ("", &[], Ok(None)),
            (
                "services",
                &[],
                Err("invalid base_dir 'services' in {ini}: must be an absolute path"),
            ),
            (
                "$BASE/svc",
                &[("BASE", "rel")],
                Err("invalid base_dir '$BASE/svc' in {ini}: must be an absolute path"),
            ),
            (
                "$MISSING/svc",
                &[],
                Err("environment variable 'MISSING' is required, used in '$MISSING/svc' in {ini}"),
            ),
        ];
        for (index, (value, env, expected)) in cases.iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(SETTINGS_FILE);
            std::fs::write(&path, format!("[services]\nbase_dir = {value}\n")).unwrap();
            let got = load(dir.path(), lookup(env))
                .map(|settings| settings.base_dir)
                .map_err(|err| err.to_string());
            let expected = expected
                .map(|dir| dir.map(PathBuf::from))
                .map_err(|message| message.replace("{ini}", &path.display().to_string()));
            assert_eq!(got, expected, "row {}: {value:?}", index + 1);
        }
    }

    #[test]
    fn ini_config_file() {
        let cases: &[(&str, Option<&str>)] = &[
            (
                "[services]\nconfig_file = /repo/isanager.yaml\n",
                Some("/repo/isanager.yaml"),
            ),
            ("[SERVICES]\nConfig_File=/a.yaml\n", Some("/a.yaml")),
            ("[services]\nconfig_file =\n", Some("")),
            ("[logging]\nconfig_file = /a.yaml\n", None),
        ];
        for (content, expected) in cases {
            let values = parse_ini(content);
            assert_eq!(
                values.config_file.as_deref(),
                *expected,
                "content: {content:?}"
            );
        }
    }

    /// `config_file` value, env, and the expected file or error message
    /// (where `{ini}` stands for the settings file path), D29.
    #[test]
    fn load_config_file() {
        let cases: &[BaseDirCase] = &[
            ("/repo/isanager.yaml", &[], Ok(Some("/repo/isanager.yaml"))),
            ("${REPO}/i.yaml", &[("REPO", "/r")], Ok(Some("/r/i.yaml"))),
            ("$REPO/i.yaml", &[("REPO", "/r")], Ok(Some("/r/i.yaml"))),
            ("", &[], Ok(None)),
            (
                "isanager.yaml",
                &[],
                Err("invalid config_file 'isanager.yaml' in {ini}: must be an absolute path"),
            ),
            (
                "$NOPE/i.yaml",
                &[],
                Err("environment variable 'NOPE' is required, used in '$NOPE/i.yaml' in {ini}"),
            ),
        ];
        for (index, (value, env, expected)) in cases.iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(SETTINGS_FILE);
            std::fs::write(&path, format!("[services]\nconfig_file = {value}\n")).unwrap();
            let got = load(dir.path(), lookup(env))
                .map(|settings| settings.config_file_set.then_some(settings.config_file))
                .map_err(|err| err.to_string());
            let expected = expected
                .map(|file| file.map(PathBuf::from))
                .map_err(|message| message.replace("{ini}", &path.display().to_string()));
            assert_eq!(got, expected, "row {}: {value:?}", index + 1);
        }
    }

    /// The four combinations of `base_dir` and `config_file` (D29): where
    /// the service list is read from, where relative paths start, and
    /// whether that start was taken from `config_file`.
    #[test]
    fn config_file_and_base_dir() {
        let rows: &[(&str, Option<&str>, Option<&str>, bool)] = &[
            ("", None, None, false),
            ("base_dir = /base\n", None, Some("/base"), false),
            (
                "config_file = /repo/i.yaml\n",
                Some("/repo/i.yaml"),
                Some("/repo"),
                true,
            ),
            (
                "base_dir = /base\nconfig_file = /repo/i.yaml\n",
                Some("/repo/i.yaml"),
                Some("/base"),
                false,
            ),
        ];
        for (index, (keys, file, base, derived)) in rows.iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join(SETTINGS_FILE),
                format!("[services]\n{keys}"),
            )
            .unwrap();
            let settings = load(dir.path(), no_env).unwrap();
            let file = file.map_or_else(|| dir.path().join(CONFIG_FILE), PathBuf::from);
            assert_eq!(settings.config_file, file, "row {}", index + 1);
            assert_eq!(
                settings.base_dir,
                base.map(PathBuf::from),
                "row {}",
                index + 1
            );
            assert_eq!(settings.base_dir_derived, *derived, "row {}", index + 1);
        }
    }

    #[test]
    fn load_without_base_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path(), no_env).unwrap().base_dir, None);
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
        let settings = load(dir.path(), no_env).unwrap();
        assert_eq!(settings.config_dir, dir.path());
        assert_eq!(settings.log_level, LevelFilter::Error);
        assert_eq!(settings.loaded_from, None);
        assert_eq!(settings.config_file, dir.path().join(CONFIG_FILE));
        assert!(!settings.config_file_set);
        assert_eq!(settings.ignored, Vec::new());
    }

    #[test]
    fn load_reads_level_and_ignored_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, "junk\n[logging]\nlevel = info\n").unwrap();
        let settings = load(dir.path(), no_env).unwrap();
        assert_eq!(settings.log_level, LevelFilter::Info);
        assert_eq!(settings.loaded_from, Some(path));
        assert_eq!(settings.ignored, vec![IgnoredLine { line: 1 }]);
    }

    #[test]
    fn load_file_without_level_uses_default() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), "[logging]\n").unwrap();
        assert_eq!(
            load(dir.path(), no_env).unwrap().log_level,
            LevelFilter::Error
        );
    }

    #[test]
    fn load_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);

        std::fs::write(&path, "[logging]\nlevel = Info\n").unwrap();
        let err = load(dir.path(), no_env).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "invalid log level 'Info' in {}, expected one of error, warning, info, debug",
                path.display()
            )
        );

        std::fs::write(&path, b"[logging]\nlevel = \xff\n").unwrap();
        let err = load(dir.path(), no_env).unwrap_err();
        assert!(matches!(err, SettingsError::Unreadable { .. }), "{err}");

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let err = load(dir.path(), no_env).unwrap_err();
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

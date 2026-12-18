//! `config.yaml` loading and the typed service model (Part 3).
//!
//! The file lives in the config dir (`docs/decisions.md` D1). Loading fails
//! cleanly instead of crashing (D4), scalars become strings and structural
//! problems are load errors (D5), and `name` defaults to `code` here rather
//! than during validation (D6). YAML is parsed as YAML 1.2 (D21).

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;
use yaml_rust2::yaml::Hash;
use yaml_rust2::{ScanError, Yaml, YamlLoader};

/// Name of the services file inside the config dir.
pub const CONFIG_FILE: &str = "config.yaml";

/// One entry of `services`. `code` and `path` stay optional because
/// validation (Part 4) reports them as missing with Python's messages.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Service {
    pub code: Option<String>,
    pub path: Option<String>,
    /// Defaults to `code` when absent (D6).
    pub name: Option<String>,
    pub group: Option<String>,
    /// Start order of multi-service runs: lower first, `None` last, and the
    /// reverse for `down` (`docs/decisions.md` D30).
    pub priority: Option<i64>,
    /// `update` also runs `docker compose build --pull --no-cache` between
    /// the pull and the recreate, for locally built images (D35).
    pub build: bool,
}

impl Service {
    /// True when `target` names this service: its `group` with `by_group`,
    /// otherwise its `code`. `target` must already be lowercase, as the CLI
    /// makes it; the config value is lowercased here, so matching is case
    /// insensitive while the original text stays for display (D5). A missing
    /// value never matches.
    #[must_use]
    pub fn matches(&self, target: &str, by_group: bool) -> bool {
        let value = if by_group { &self.group } else { &self.code };
        value
            .as_deref()
            .is_some_and(|value| value.to_lowercase() == target)
    }

    /// The name shown in log lines and summaries: `name`, which defaults to
    /// `code` at load time (D6), else `code`, else empty.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .or(self.code.as_deref())
            .unwrap_or_default()
    }
}

/// The loaded `config.yaml`. Only `services` is used, other keys are ignored.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Config {
    pub services: Vec<Service>,
    /// Entries with `disabled: true`, in file order: every command ignores
    /// them except `check-disabled` (`docs/decisions.md` D32, D33). Read
    /// leniently, so their fields are never an error.
    pub disabled: Vec<Service>,
}

/// Why `config.yaml` could not be loaded. Every case exits 2 (D4, D11).
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{} not found", path.display())]
    NotFound { path: PathBuf },
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    /// Empty file, several documents, or a top level that is not a mapping.
    #[error("{} is empty or malformed", path.display())]
    Malformed { path: PathBuf },
    #[error("{} is empty or malformed: {source}", path.display())]
    Syntax { path: PathBuf, source: ScanError },
    #[error("{}: `services` must be a list", path.display())]
    ServicesNotList { path: PathBuf },
    /// `position` is 1 based.
    #[error("{}: service {position} is not a mapping", path.display())]
    ServiceNotMapping { path: PathBuf, position: usize },
    #[error(
        "{}: service {position} `{field}` must be a string, number or boolean",
        path.display()
    )]
    FieldNotScalar {
        path: PathBuf,
        position: usize,
        field: &'static str,
    },
    #[error("{}: service {position} `priority` must be an integer", path.display())]
    PriorityNotInteger { path: PathBuf, position: usize },
    #[error("{}: service {position} `{field}` must be true or false", path.display())]
    FieldNotBoolean {
        path: PathBuf,
        position: usize,
        field: &'static str,
    },
}

/// Parses the content of `config.yaml`. `path` is only used in error
/// messages, so this stays free of I/O.
///
/// # Errors
///
/// Any [`ConfigError`] except `NotFound` and `Unreadable`.
pub fn parse(content: &str, path: &Path) -> Result<Config, ConfigError> {
    let path = || path.to_owned();
    // yaml-rust2 keeps a leading byte order mark as part of the first key.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let documents = YamlLoader::load_from_str(content).map_err(|source| ConfigError::Syntax {
        path: path(),
        source,
    })?;
    let Some(Yaml::Hash(top)) = documents.first().filter(|_| documents.len() == 1) else {
        return Err(ConfigError::Malformed { path: path() });
    };
    let items = match get(top, "services") {
        Some(Yaml::Array(items)) => items.as_slice(),
        None | Some(Yaml::Null) => &[],
        Some(_) => return Err(ConfigError::ServicesNotList { path: path() }),
    };
    let mut services = Vec::with_capacity(items.len());
    let mut disabled = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let position = index + 1;
        let Yaml::Hash(item) = item else {
            return Err(ConfigError::ServiceNotMapping {
                path: path(),
                position,
            });
        };
        let flag = |field: &'static str| {
            boolean(get(item, field)).map_err(|NotBoolean| ConfigError::FieldNotBoolean {
                path: path(),
                position,
                field,
            })
        };
        if flag("disabled")? {
            disabled.push(lenient_service(item, position));
            continue;
        }
        let field = |field: &'static str| {
            scalar(get(item, field)).map_err(|NotScalar| ConfigError::FieldNotScalar {
                path: path(),
                position,
                field,
            })
        };
        // Read first: `path` below shadows the `path()` closure.
        let priority = priority(get(item, "priority")).map_err(|NotInteger| {
            ConfigError::PriorityNotInteger {
                path: path(),
                position,
            }
        })?;
        let build = flag("build")?;
        let code = field("code")?;
        let path = field("path")?;
        let name = field("name")?.or_else(|| code.clone());
        let group = field("group")?;
        services.push(Service {
            code,
            path,
            name,
            group,
            priority,
            build,
        });
    }
    Ok(Config { services, disabled })
}

/// Looks up a string key in a mapping. `None` only when the key is absent.
fn get<'a>(hash: &'a Hash, key: &str) -> Option<&'a Yaml> {
    hash.get(&Yaml::String(key.to_owned()))
}

/// A field value that is a list, a mapping or invalid for its tag. The
/// caller adds the service position and field name ([`ConfigError::FieldNotScalar`]).
struct NotScalar;

/// A `disabled` or `build` that is not a boolean. The caller adds the
/// service position and field name ([`ConfigError::FieldNotBoolean`]).
struct NotBoolean;

/// Reads a flag: `disabled` (D32) or `build` (D35). Absent and `null` are
/// `false`.
fn boolean(value: Option<&Yaml>) -> Result<bool, NotBoolean> {
    match value {
        None | Some(Yaml::Null) => Ok(false),
        Some(Yaml::Boolean(flag)) => Ok(*flag),
        Some(_) => Err(NotBoolean),
    }
}

/// A disabled entry, read without failing (D32): a field that would be an
/// error is missing. Without `name` and `code` it is named `service <n>`.
fn lenient_service(item: &Hash, position: usize) -> Service {
    let field = |field| scalar(get(item, field)).ok().flatten();
    let code = field("code");
    let name = field("name")
        .or_else(|| code.clone())
        .or_else(|| Some(format!("service {position}")));
    Service {
        path: field("path"),
        group: field("group"),
        priority: priority(get(item, "priority")).ok().flatten(),
        build: boolean(get(item, "build")).unwrap_or(false),
        code,
        name,
    }
}

/// A `priority` that is not an integer. The caller adds the service position
/// ([`ConfigError::PriorityNotInteger`]).
struct NotInteger;

/// Reads `priority` (D30). Absent and `null` are `None`.
fn priority(value: Option<&Yaml>) -> Result<Option<i64>, NotInteger> {
    match value {
        None | Some(Yaml::Null) => Ok(None),
        Some(Yaml::Integer(number)) => Ok(Some(*number)),
        Some(_) => Err(NotInteger),
    }
}

/// Converts a field value to text (D5). Absent and `null` are `None`.
/// Floats, and integers too large for `i64`, keep their source text (D21).
/// Lists, mappings and values invalid for their tag (`!!int x`) are an error.
fn scalar(value: Option<&Yaml>) -> Result<Option<String>, NotScalar> {
    match value {
        Some(Yaml::String(text) | Yaml::Real(text)) => Ok(Some(text.clone())),
        Some(Yaml::Integer(number)) => Ok(Some(number.to_string())),
        Some(Yaml::Boolean(flag)) => Ok(Some(flag.to_string())),
        None | Some(Yaml::Null) => Ok(None),
        Some(_) => Err(NotScalar),
    }
}

/// Reads and parses the service list at `path`: `config.yaml` in the config
/// dir, or `[services] config_file` from `isanager.ini` (D29).
///
/// # Errors
///
/// [`ConfigError::NotFound`] when the file does not exist,
/// [`ConfigError::Unreadable`] when it cannot be read as UTF-8 text, and the
/// errors of [`parse`].
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let path = path.to_owned();
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(ConfigError::NotFound { path });
        }
        Err(source) => return Err(ConfigError::Unreadable { path, source }),
    };
    parse(&content, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> PathBuf {
        PathBuf::from("/cfg/config.yaml")
    }

    /// A service with every field set from `(code, path, name, group)`.
    fn srv(code: &str, path: &str, name: &str, group: Option<&str>) -> Service {
        Service {
            code: Some(code.to_owned()),
            path: Some(path.to_owned()),
            name: Some(name.to_owned()),
            group: group.map(str::to_owned),
            priority: None,
            build: false,
        }
    }

    /// Only `code` set, `name` defaulted to it (D6). Python's tests often
    /// leave out `path`.
    fn code_only(code: &str, group: Option<&str>) -> Service {
        Service {
            code: Some(code.to_owned()),
            path: None,
            name: Some(code.to_owned()),
            group: group.map(str::to_owned),
            priority: None,
            build: false,
        }
    }

    /// `name`, else `code`, else empty.
    #[test]
    fn display_name() {
        let rows = [
            (Some("a"), Some("Alpha"), "Alpha"),
            (Some("a"), None, "a"),
            (None, Some("Alpha"), "Alpha"),
            (None, None, ""),
        ];
        for (index, (code, name, expected)) in rows.iter().enumerate() {
            let service = Service {
                code: code.map(str::to_owned),
                path: None,
                name: name.map(str::to_owned),
                group: None,
                priority: None,
                build: false,
            };
            assert_eq!(service.display_name(), *expected, "row {}", index + 1);
        }
    }

    fn parse_ok(content: &str) -> Vec<Service> {
        let result = parse(content, &path());
        assert!(result.is_ok(), "content: {content:?}, result: {result:?}");
        result.unwrap().services
    }

    fn parse_err(content: &str) -> String {
        let result = parse(content, &path());
        assert!(result.is_err(), "content: {content:?}, result: {result:?}");
        result.unwrap_err().to_string()
    }

    /// Config half of Python's `test_config_to_dict` (the argument half is in
    /// `cli.rs`), one row per Python case, the dict written as YAML.
    #[test]
    fn python_test_config_to_dict() {
        let one = "services:\n  - code: abc\n";
        let grouped = "services:\n  - code: abc\n    group: abc\n";
        let three = "services:\n  - {code: abc, group: g1}\n  - {code: def, group: g1}\n  - {code: ghi, group: g2}\n";
        let three_expected = vec![
            code_only("abc", Some("g1")),
            code_only("def", Some("g1")),
            code_only("ghi", Some("g2")),
        ];
        let cases: Vec<(&str, Vec<Service>)> = vec![
            (one, vec![code_only("abc", None)]),            // 1 up abc
            (grouped, vec![code_only("abc", Some("abc"))]), // 2 down abc -g
            (grouped, vec![code_only("abc", Some("abc"))]), // 3 down abc --group
            (one, vec![code_only("abc", None)]),            // 4 update
            (one, vec![code_only("abc", None)]),            // 5 update -a
            (one, vec![code_only("abc", None)]),            // 6 update --all
            (one, vec![code_only("abc", None)]),            // 7 update -g -a
            (one, vec![code_only("abc", None)]),            // 8 update abc -g -a
            (one, vec![code_only("abc", None)]),            // 9 recreate abc
            (one, vec![code_only("abc", None)]),            // 10 -g -a
            (one, vec![code_only("abc", None)]),            // 11 -g
            (one, vec![code_only("abc", None)]),            // 12 -a
            (one, vec![code_only("abc", None)]),            // 13 (no args)
            ("{}", vec![]),                                 // 14 up abc, {}
            ("services: []", vec![]),                       // 15 up abc, services: []
            (three, three_expected.clone()),                // 16 update abc DEF
            (three, three_expected),                        // 17 up g1 g2 -g
            (one, vec![code_only("abc", None)]),            // 18 logs abc
            (one, vec![code_only("abc", None)]),            // 19 logs abc -f
            (one, vec![code_only("abc", None)]),            // 20 status
        ];
        for (content, expected) in cases {
            assert_eq!(parse_ok(content), expected, "content: {content:?}");
        }
    }

    #[test]
    fn parses_services() {
        let none = Service::default();
        let cases: Vec<(&str, Vec<Service>)> = vec![
            ("services:", vec![]),
            ("services: null", vec![]),
            ("other: 1", vec![]),
            (
                "services:\n  - code: a\n    path: /srv/a\n    name: Alpha\n    group: g\n",
                vec![srv("a", "/srv/a", "Alpha", Some("g"))],
            ),
            (
                "services:\n  - code: a\n    path: '/srv/${HOME}/a'\n",
                vec![Service {
                    path: Some("/srv/${HOME}/a".to_owned()),
                    ..code_only("a", None)
                }],
            ),
            // D5: scalars become strings, floats keep their source text (D21).
            (
                "services:\n  - {code: 2024, path: 1.50, name: 7, group: 1}\n",
                vec![srv("2024", "1.50", "7", Some("1"))],
            ),
            (
                "services:\n  - {code: true, path: false, group: -3}\n",
                vec![srv("true", "false", "true", Some("-3"))],
            ),
            // D21: YAML 1.2, so `yes`/`on` are strings, not booleans.
            (
                "services:\n  - {code: yes, group: on}\n",
                vec![code_only("yes", Some("on"))],
            ),
            ("services:\n  - {code: 0o17}\n", vec![code_only("15", None)]),
            // D21: YAML 1.2 core schema spellings.
            (
                "services:\n  - {code: True, group: FALSE}\n",
                vec![code_only("true", Some("false"))],
            ),
            (
                "services:\n  - {code: NULL, group: Null}\n",
                vec![code_only("NULL", Some("Null"))],
            ),
            // A leading byte order mark is skipped, as in `isanager.ini`.
            (
                "\u{feff}services:\n  - {code: a}\n",
                vec![code_only("a", None)],
            ),
            (
                "services:\n  - {code: 99999999999999999999, path: 1e3}\n",
                vec![Service {
                    path: Some("1e3".to_owned()),
                    ..code_only("99999999999999999999", None)
                }],
            ),
            (
                "services:\n  - {code: !!str 5}\n",
                vec![code_only("5", None)],
            ),
            (
                "services:\n  - {code: '0o17'}\n",
                vec![code_only("0o17", None)],
            ),
            // D5: null counts as missing; name only defaults from a code.
            (
                "services:\n  - {code: ~, path: null, name: null, group: ~}\n",
                vec![none.clone()],
            ),
            ("services:\n  - {}\n", vec![none.clone()]),
            (
                "services:\n  - {path: /p, name: N}\n",
                vec![Service {
                    path: Some("/p".to_owned()),
                    name: Some("N".to_owned()),
                    ..Service::default()
                }],
            ),
            ("services:\n  - {code: ''}\n", vec![code_only("", None)]),
            // Unknown keys, including non string ones, are ignored.
            (
                "x: [1]\nservices:\n  - {code: a, extra: [1, 2], 3: x}\n",
                vec![code_only("a", None)],
            ),
            // Aliases resolve to the anchored value.
            (
                "base: &p /srv/x\nservices:\n  - {code: a, path: *p}\n",
                vec![Service {
                    path: Some("/srv/x".to_owned()),
                    ..code_only("a", None)
                }],
            ),
            // Config order is kept.
            (
                "services:\n  - {code: b}\n  - {code: a}\n",
                vec![code_only("b", None), code_only("a", None)],
            ),
        ];
        for (content, expected) in cases {
            assert_eq!(parse_ok(content), expected, "content: {content:?}");
        }
    }

    #[test]
    fn rejects_malformed_files() {
        let malformed = "/cfg/config.yaml is empty or malformed";
        let cases = [
            ("", malformed),
            ("   \n# only a comment\n", malformed),
            ("~", malformed),
            ("- a\n- b\n", malformed),
            ("just text", malformed),
            ("42", malformed),
            ("a: 1\n---\nb: 2\n", malformed),
            ("services: 1", "/cfg/config.yaml: `services` must be a list"),
            (
                "services: {code: a}",
                "/cfg/config.yaml: `services` must be a list",
            ),
            (
                "services:\n  - {code: a}\n  - b\n",
                "/cfg/config.yaml: service 2 is not a mapping",
            ),
            (
                "services:\n  - [a]\n",
                "/cfg/config.yaml: service 1 is not a mapping",
            ),
            (
                "services:\n  - null\n",
                "/cfg/config.yaml: service 1 is not a mapping",
            ),
            (
                "services:\n  - {code: [a]}\n",
                "/cfg/config.yaml: service 1 `code` must be a string, number or boolean",
            ),
            (
                "services:\n  - {code: a, path: {x: 1}}\n",
                "/cfg/config.yaml: service 1 `path` must be a string, number or boolean",
            ),
            (
                "services:\n  - {code: a}\n  - {code: b, name: []}\n",
                "/cfg/config.yaml: service 2 `name` must be a string, number or boolean",
            ),
            (
                "services:\n  - {code: !!int x}\n",
                "/cfg/config.yaml: service 1 `code` must be a string, number or boolean",
            ),
            (
                "services: !!int x",
                "/cfg/config.yaml: `services` must be a list",
            ),
            (
                "services:\n  - {code: a, group: [g]}\n",
                "/cfg/config.yaml: service 1 `group` must be a string, number or boolean",
            ),
            // D30: `priority` is an integer.
            (
                "services:\n  - {code: a, priority: '1'}\n",
                "/cfg/config.yaml: service 1 `priority` must be an integer",
            ),
            (
                "services:\n  - {code: a}\n  - {code: b, priority: 1.5}\n",
                "/cfg/config.yaml: service 2 `priority` must be an integer",
            ),
            (
                "services:\n  - {code: a, priority: true}\n",
                "/cfg/config.yaml: service 1 `priority` must be an integer",
            ),
            (
                "services:\n  - {code: a, priority: [1]}\n",
                "/cfg/config.yaml: service 1 `priority` must be an integer",
            ),
            (
                "services:\n  - {code: a, priority: high}\n",
                "/cfg/config.yaml: service 1 `priority` must be an integer",
            ),
        ];
        for (content, expected) in cases {
            assert_eq!(parse_err(content), expected, "content: {content:?}");
        }
    }

    /// D32: `disabled: true` moves a service to `Config::disabled`, in file
    /// order; `false`, `null` and absent keep it.
    #[test]
    fn disabled_services() {
        let yaml = "services:
  - {code: a, path: /a}
  - {code: b, path: /b, disabled: true}
  - {code: c, path: /c, disabled: false}
  - {code: d, path: /d, disabled: null}
  - {code: e, name: Echo, path: /e, disabled: True, priority: 3}
";
        let config = parse(yaml, &path()).unwrap();
        let codes = |services: &[Service]| -> Vec<String> {
            services.iter().filter_map(|s| s.code.clone()).collect()
        };
        assert_eq!(codes(&config.services), ["a", "c", "d"]);
        assert_eq!(codes(&config.disabled), ["b", "e"]);
        let echo = &config.disabled[1];
        assert_eq!(echo.name.as_deref(), Some("Echo"));
        assert_eq!(echo.path.as_deref(), Some("/e"));
        assert_eq!(echo.priority, Some(3));
    }

    /// D32: a disabled entry is read leniently, its fields are never an
    /// error, and without `name` or `code` it is called `service <n>`.
    #[test]
    fn disabled_entries_are_lenient() {
        let yaml = "services:
  - {code: a, path: /a}
  - {code: [x], path: {y: 1}, priority: high, disabled: true}
  - {disabled: true}
";
        let config = parse(yaml, &path()).unwrap();
        assert_eq!(config.services.len(), 1);
        let names: Vec<_> = config.disabled.iter().map(Service::display_name).collect();
        assert_eq!(names, ["service 2", "service 3"]);
        assert_eq!(config.disabled[0].code, None);
        assert_eq!(config.disabled[0].path, None);
        assert_eq!(config.disabled[0].priority, None);
    }

    /// D32: `disabled` must be a boolean, and positions keep counting the
    /// disabled entries.
    #[test]
    fn disabled_must_be_boolean() {
        let cases = [
            (
                "services:\n  - {code: a, disabled: yes}\n",
                1,
                "disabled` must be true or false",
            ),
            (
                "services:\n  - {code: a}\n  - {code: b, disabled: 1}\n",
                2,
                "disabled` must be true or false",
            ),
            (
                "services:\n  - {code: a, disabled: 'true'}\n",
                1,
                "disabled` must be true or false",
            ),
            (
                "services:\n  - {code: a, disabled: [true]}\n",
                1,
                "disabled` must be true or false",
            ),
            (
                "services:\n  - {code: a, disabled: true}\n  - {code: [b]}\n",
                2,
                "code` must be a string, number or boolean",
            ),
        ];
        for (yaml, position, message) in cases {
            let expected = format!("/cfg/config.yaml: service {position} `{message}");
            assert_eq!(parse_err(yaml), expected, "{yaml:?}");
        }
    }

    /// D35: `build` is a boolean, `false` when absent or `null`, read as
    /// YAML 1.2 (D21).
    #[test]
    fn build_flag() {
        let cases = [
            ("build: true", true),
            ("build: True", true),
            ("build: false", false),
            ("build: null", false),
            ("build: ~", false),
            ("name: x", false),
        ];
        for (field, expected) in cases {
            let yaml = format!("services:\n  - code: a\n    {field}\n");
            let config = parse(&yaml, &path()).unwrap();
            assert_eq!(config.services[0].build, expected, "{field}");
        }
    }

    /// D35: any other `build` is a load error with the service position.
    #[test]
    fn build_must_be_boolean() {
        let cases = [
            ("services:\n  - {code: a, build: yes}\n", 1),
            ("services:\n  - {code: a}\n  - {code: b, build: 1}\n", 2),
            ("services:\n  - {code: a, build: 'true'}\n", 1),
            ("services:\n  - {code: a, build: ./mail}\n", 1),
            ("services:\n  - {code: a, build: [true]}\n", 1),
        ];
        for (yaml, position) in cases {
            let expected =
                format!("/cfg/config.yaml: service {position} `build` must be true or false");
            assert_eq!(parse_err(yaml), expected, "{yaml:?}");
        }
    }

    /// D32, D35: a disabled entry's `build` is read leniently.
    #[test]
    fn disabled_build_is_lenient() {
        let yaml = "services:
  - {code: a, path: /a}
  - {code: b, build: yes, disabled: true}
  - {code: c, build: true, disabled: true}
";
        let config = parse(yaml, &path()).unwrap();
        let builds: Vec<bool> = config.disabled.iter().map(|s| s.build).collect();
        assert_eq!(builds, [false, true]);
    }

    /// D30: integer priorities, negative too; missing and `null` are none.
    #[test]
    fn priorities() {
        let cases = [
            ("priority: 1", Some(1)),
            ("priority: -3", Some(-3)),
            ("priority: 0", Some(0)),
            ("priority: 0x10", Some(16)),
            ("priority: null", None),
            ("priority: ~", None),
            ("name: x", None),
        ];
        for (field, expected) in cases {
            let yaml = format!("services:\n  - code: a\n    {field}\n");
            let config = parse(&yaml, &path()).unwrap();
            assert_eq!(config.services[0].priority, expected, "{field}");
        }
    }

    /// D4: a syntax error and a duplicate key (D21) report the parser's
    /// message with its position.
    #[test]
    fn syntax_errors_carry_the_position() {
        let cases = [
            ("services: [a\n", "line"),
            (
                "services:\n  - code: a\n    code: b\n",
                "duplicated key in mapping",
            ),
        ];
        for (content, fragment) in cases {
            let err = parse_err(content);
            assert!(
                err.starts_with("/cfg/config.yaml is empty or malformed: "),
                "{err}"
            );
            assert!(err.contains(fragment), "{err}");
            assert!(err.contains(" line "), "{err}");
        }
    }

    #[test]
    fn load_reads_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            "services:\n  - {code: a, path: /srv/a}\n",
        )
        .unwrap();
        let config = load(&dir.path().join(CONFIG_FILE)).unwrap();
        assert_eq!(config.services, vec![srv("a", "/srv/a", "a", None)]);
    }

    #[test]
    fn load_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);

        let err = load(&dir.path().join(CONFIG_FILE)).unwrap_err();
        assert_eq!(err.to_string(), format!("{} not found", path.display()));

        std::fs::write(&path, b"services: \xff\n").unwrap();
        let err = load(&dir.path().join(CONFIG_FILE)).unwrap_err();
        assert!(matches!(err, ConfigError::Unreadable { .. }), "{err}");

        std::fs::write(&path, "").unwrap();
        let err = load(&dir.path().join(CONFIG_FILE)).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("{} is empty or malformed", path.display())
        );

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let err = load(&dir.path().join(CONFIG_FILE)).unwrap_err();
        assert!(
            err.to_string()
                .starts_with(&format!("cannot read {}: ", path.display())),
            "{err}"
        );
    }

    /// `Service::matches` compares the lowercase target with `code`, or
    /// `group` with `by_group`, case insensitively (D5).
    #[test]
    fn service_matches() {
        let full = srv("AbC", "/a", "Web", Some("G1"));
        let bare = Service {
            code: Some("abc".to_owned()),
            ..Service::default()
        };
        let cases = [
            (&full, "abc", false, true),
            (&full, "g1", true, true),
            (&full, "g1", false, false),
            (&full, "abc", true, false),
            (&full, "web", false, false),
            (&full, "ab", false, false),
            (&bare, "abc", false, true),
            (&bare, "abc", true, false),
            (&Service::default(), "", false, false),
            (&Service::default(), "", true, false),
        ];
        for (service, target, by_group, expected) in cases {
            assert_eq!(
                service.matches(target, by_group),
                expected,
                "{service:?} {target:?} by_group={by_group}"
            );
        }
    }
}

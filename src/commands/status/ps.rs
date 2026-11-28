//! Parsing `docker compose ps --format json` (`RUST_MIGRATION.md` Part 10b).
//!
//! Mirrors `parse_ps_output` in the Python `status.py`. Compose 2.21 and
//! later print one JSON object per line, older versions a single JSON
//! array: both are accepted. Anything else is unreadable output
//! (`DECISIONS.md` D26).

use serde_json::{Map, Value};
use thiserror::Error;

use crate::runner::is_python_space;

/// The fields of one container that `status` uses. A field that is
/// missing, `null` or not a string is empty (`DECISIONS.md` D26).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Container {
    /// `State`, e.g. `running`, `exited` or `restarting`.
    pub state: String,
    /// `Health`, e.g. `healthy`, `unhealthy`, `starting` or empty.
    pub health: String,
    /// `Status`, e.g. `Up 3 days (healthy)`.
    pub status: String,
}

/// Why the ps output is unreadable. Only logged at debug: the row always
/// says `unreadable docker output` (`DECISIONS.md` D26).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PsError {
    /// Not valid JSON. Holds the parser's message.
    #[error("{0}")]
    Json(String),
    /// Valid JSON, but a container entry is not an object.
    #[error("container entry is not a JSON object")]
    NotAnObject,
}

/// Python's `parse_ps_output`: the containers in `stdout`.
///
/// # Errors
///
/// [`PsError`] when `stdout` is not a JSON array of objects or JSON lines
/// of objects.
pub fn parse(stdout: &str) -> Result<Vec<Container>, PsError> {
    let stdout = stdout.trim_matches(is_python_space);
    if stdout.starts_with('[') {
        // Valid JSON that starts with `[` is always an array.
        let entries = json(stdout)?;
        let entries = entries.as_array().ok_or(PsError::NotAnObject)?;
        entries.iter().map(container).collect()
    } else {
        stdout
            .split(super::is_line_boundary)
            .filter(|line| !line.trim_matches(is_python_space).is_empty())
            .map(|line| container(&json(line)?))
            .collect()
    }
}

fn json(text: &str) -> Result<Value, PsError> {
    serde_json::from_str(text).map_err(|err| PsError::Json(err.to_string()))
}

fn container(entry: &Value) -> Result<Container, PsError> {
    let object = entry.as_object().ok_or(PsError::NotAnObject)?;
    Ok(Container {
        state: field(object, "State"),
        health: field(object, "Health"),
        status: field(object, "Status"),
    })
}

fn field(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(state: &str, health: &str, status: &str) -> Container {
        Container {
            state: state.to_owned(),
            health: health.to_owned(),
            status: status.to_owned(),
        }
    }

    /// Python `test_parse_ps_output`: one row per case.
    #[test]
    fn python_counts() {
        let rows = [
            ("", 0),
            ("   \n", 0),
            ("[]", 0),
            (r#"[{"State": "running"}, {"State": "exited"}]"#, 2),
            ("{\"State\": \"running\"}\n{\"State\": \"exited\"}\n", 2),
            ("{\"State\": \"running\"}\n\n{\"State\": \"exited\"}", 2),
        ];
        for (index, (stdout, expected)) in rows.iter().enumerate() {
            let parsed = parse(stdout).map(|containers| containers.len());
            assert_eq!(parsed, Ok(*expected), "row {}", index + 1);
        }
    }

    /// Python `test_parse_ps_output_invalid`.
    #[test]
    fn python_invalid() {
        assert!(matches!(parse("not json"), Err(PsError::Json(_))));
    }

    /// The three fields, whatever else the object holds. Anything but a
    /// string is empty. A duplicate key keeps its last value, like Python.
    #[test]
    fn fields() {
        let rows = [
            (
                r#"{"State":"running","Health":"healthy","Status":"Up 3 days (healthy)","Name":"x","Labels":{"a":[1,2.5,null]}}"#,
                container("running", "healthy", "Up 3 days (healthy)"),
            ),
            ("{}", Container::default()),
            (
                r#"{"State":null,"Health":1,"Status":true}"#,
                Container::default(),
            ),
            (
                r#"{"State":["running"],"Health":{"x":"y"},"Status":2.5}"#,
                Container::default(),
            ),
            (
                r#"{"State":"exited","State":"running"}"#,
                container("running", "", ""),
            ),
            // Keys are case sensitive.
            (r#"{"state":"running"}"#, Container::default()),
            // Escapes are decoded.
            (r#"{"Status":"Up é\n"}"#, container("", "", "Up \u{e9}\n")),
        ];
        for (index, (line, expected)) in rows.iter().enumerate() {
            let as_line = parse(line);
            let as_array = parse(&format!("[{line}]"));
            assert_eq!(as_line, Ok(vec![expected.clone()]), "row {}", index + 1);
            assert_eq!(as_array, as_line, "row {}", index + 1);
        }
    }

    /// Order is kept, in both formats.
    #[test]
    fn keeps_order() {
        let expected = vec![container("a", "", ""), container("b", "", "")];
        for stdout in [
            r#"[{"State":"a"},{"State":"b"}]"#,
            "{\"State\":\"a\"}\n{\"State\":\"b\"}",
        ] {
            assert_eq!(parse(stdout), Ok(expected.clone()), "{stdout:?}");
        }
    }

    /// Stripping and line splitting follow Python's `strip`, `splitlines`
    /// and `json.loads`.
    #[test]
    fn whitespace_and_lines() {
        let one = |state: &str| vec![container(state, "", "")];
        let two = vec![container("a", "", ""), container("b", "", "")];
        let rows = [
            // Python whitespace around the whole output, including the
            // separators \x1c to \x1f, is stripped before looking for `[`.
            ("\x1c\u{a0} []\x1f\n", Vec::new()),
            (" \t[{\"State\":\"a\"}] \n", one("a")),
            ("\u{3000}{\"State\":\"a\"}\u{2003}", one("a")),
            // Every Python line boundary splits.
            ("{\"State\":\"a\"}\r\n{\"State\":\"b\"}\r\n", two.clone()),
            ("{\"State\":\"a\"}\r{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{b}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{c}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{1c}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{1d}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{1e}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{85}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{2028}{\"State\":\"b\"}", two.clone()),
            ("{\"State\":\"a\"}\u{2029}{\"State\":\"b\"}", two.clone()),
            // Lines that are only Python whitespace are skipped. JSON
            // whitespace around an object is allowed.
            (
                "{\"State\":\"a\"}\n \x1f\u{a0}\n\t{\"State\":\"b\"} ",
                two.clone(),
            ),
            // In an array, newlines are ordinary JSON whitespace.
            ("[\n{\"State\":\"a\"},\n{\"State\":\"b\"}\n]", two.clone()),
        ];
        for (index, (stdout, expected)) in rows.iter().enumerate() {
            assert_eq!(parse(stdout), Ok(expected.clone()), "row {}", index + 1);
        }
    }

    /// Output that Python rejects, or that crashes it later, is unreadable
    /// (`DECISIONS.md` D26).
    #[test]
    fn unreadable() {
        let json = |stdout: &str| (stdout.to_owned(), true);
        let not_object = |stdout: &str| (stdout.to_owned(), false);
        let rows = [
            // Not JSON.
            json("{"),
            json("[{\"State\":\"a\"}"),
            json("{\"State\":\"a\"}\n{"),
            json("{\"State\":\"a\"} {\"State\":\"b\"}"),
            // An array is one JSON value: anything after it is an error.
            json("[]\n[]"),
            json("[] x"),
            // A JSON line may not span lines.
            json("{\n\"State\":\"a\"}"),
            // Python's json does not skip a byte order mark either.
            json("\u{feff}{}"),
            // Python accepts these, Go never prints them.
            json("{\"X\":NaN}"),
            json("{\"X\":Infinity}"),
            json("{\"X\":1e400}"),
            json(r#"{"X":"\ud800"}"#),
            json(&format!("{{\"X\":{}{}}}", "[".repeat(200), "]".repeat(200))),
            // Valid JSON that is not an object.
            not_object("1"),
            not_object("null"),
            not_object("\"running\""),
            not_object("true"),
            not_object("{}\n1"),
            not_object("{}\n[]"),
            not_object("[1]"),
            not_object("[{}, null]"),
            not_object("[[]]"),
            not_object("[[{}]]"),
        ];
        for (index, (stdout, is_json)) in rows.iter().enumerate() {
            let result = parse(stdout);
            if *is_json {
                assert!(
                    matches!(result, Err(PsError::Json(_))),
                    "row {}: {result:?}",
                    index + 1
                );
            } else {
                assert_eq!(result, Err(PsError::NotAnObject), "row {}", index + 1);
            }
        }
    }

    /// The parser's message is kept for the debug log.
    #[test]
    fn error_text() {
        assert_eq!(
            parse("not json").map_err(|err| err.to_string()),
            Err("expected ident at line 1 column 2".to_owned())
        );
        assert_eq!(
            PsError::NotAnObject.to_string(),
            "container entry is not a JSON object"
        );
    }
}

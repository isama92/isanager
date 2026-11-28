//! Parsing `docker compose ps --format json` (Part 10b).
//!
//! Mirrors `parse_ps_output` in the Python `status.py`. Compose 2.21 and
//! later print one JSON object per line, older versions a single JSON
//! array: both are accepted. Anything else is unreadable output
//! (`docs/decisions.md` D26).

use serde_json::{Map, Value};
use thiserror::Error;

use crate::runner::is_python_space;

/// The fields of one container that `status` uses. A field that is
/// missing, `null` or not a string is empty (`docs/decisions.md` D26).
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
/// says `unreadable docker output` (`docs/decisions.md` D26).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PsError {
    /// Not valid JSON. Holds the parser's message, located in the whole
    /// array, or in the container's line for JSON lines.
    #[error("{0}")]
    Json(String),
    /// Valid JSON, but the container with this 1 based number (array
    /// element or non blank line) is not an object.
    #[error("container {0} is not a JSON object")]
    NotAnObject(usize),
    /// Starts with `[` but is not an array. Valid JSON cannot do that.
    #[error("the output is not a JSON array")]
    NotAnArray,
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
        let entries =
            serde_json::from_str::<Value>(stdout).map_err(|err| PsError::Json(err.to_string()))?;
        let entries = entries.as_array().ok_or(PsError::NotAnArray)?;
        (1..)
            .zip(entries)
            .map(|(number, entry)| container(number, entry))
            .collect()
    } else {
        // Only \n and \r end a line: Go escapes both inside strings, but
        // writes U+0085, U+2028 and U+2029 raw, where Python's `splitlines`
        // would cut (`docs/decisions.md` D26).
        let lines = stdout
            .split(['\n', '\r'])
            .filter(|line| !line.trim_matches(is_python_space).is_empty());
        (1..)
            .zip(lines)
            .map(|(number, line)| {
                let entry =
                    serde_json::from_str::<Value>(line).map_err(|err| line_error(number, &err))?;
                container(number, &entry)
            })
            .collect()
    }
}

/// `serde_json` locates the error in the one line it parsed, so its `line 1`
/// says nothing. Name the container instead: `container 7: expected value
/// at column 1`.
fn line_error(number: usize, err: &serde_json::Error) -> PsError {
    let message = err.to_string();
    let suffix = format!(" at line {} column {}", err.line(), err.column());
    let reason = message.strip_suffix(&suffix).unwrap_or(&message);
    PsError::Json(format!(
        "container {number}: {reason} at column {}",
        err.column()
    ))
}

fn container(number: usize, entry: &Value) -> Result<Container, PsError> {
    let object = entry.as_object().ok_or(PsError::NotAnObject(number))?;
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

    /// Stripping and blank lines follow Python's `strip` and `json.loads`.
    /// Lines end only at `\n` and `\r` (`docs/decisions.md` D26).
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
            // Only \n, \r\n and \r end a JSON line (`docs/decisions.md` D26).
            ("{\"State\":\"a\"}\n{\"State\":\"b\"}\n", two.clone()),
            ("{\"State\":\"a\"}\r\n{\"State\":\"b\"}\r\n", two.clone()),
            ("{\"State\":\"a\"}\r{\"State\":\"b\"}", two.clone()),
            // Go writes these raw inside strings. Python's `splitlines`
            // would cut the line there.
            (
                "{\"Status\":\"a\u{85}b\"}\n{\"State\":\"b\"}",
                vec![container("", "", "a\u{85}b"), container("b", "", "")],
            ),
            (
                "{\"Status\":\"a\u{2028}b\u{2029}c\"}",
                vec![container("", "", "a\u{2028}b\u{2029}c")],
            ),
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
    /// (`docs/decisions.md` D26).
    #[test]
    fn unreadable() {
        let json = |stdout: &str| (stdout.to_owned(), None);
        let not_object = |stdout: &str, number| (stdout.to_owned(), Some(number));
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
            json("{\r\"State\":\"a\"}"),
            // Other Python line boundaries do not split.
            json("{\"State\":\"a\"}\u{b}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{c}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{1c}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{1d}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{1e}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{85}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{2028}{\"State\":\"b\"}"),
            json("{\"State\":\"a\"}\u{2029}{\"State\":\"b\"}"),
            // Python's json does not skip a byte order mark either.
            json("\u{feff}{}"),
            // Python accepts these, Go never prints them.
            json("{\"X\":NaN}"),
            json("{\"X\":Infinity}"),
            json("{\"X\":1e400}"),
            json(r#"{"X":"\ud800"}"#),
            json(&format!("{{\"X\":{}{}}}", "[".repeat(200), "]".repeat(200))),
            // Valid JSON that is not an object.
            not_object("1", 1),
            not_object("null", 1),
            not_object("\"running\"", 1),
            not_object("true", 1),
            not_object("{}\n\n1", 2),
            not_object("{}\n{}\n[]", 3),
            not_object("[1]", 1),
            not_object("[{}, null]", 2),
            not_object("[[]]", 1),
            not_object("[{}, {}, [{}]]", 3),
        ];
        for (index, (stdout, number)) in rows.iter().enumerate() {
            let result = parse(stdout);
            match number {
                None => assert!(
                    matches!(result, Err(PsError::Json(_))),
                    "row {}: {result:?}",
                    index + 1
                ),
                Some(number) => assert_eq!(
                    result,
                    Err(PsError::NotAnObject(*number)),
                    "row {}",
                    index + 1
                ),
            }
        }
    }

    /// The messages for the debug log name the container that is wrong.
    /// In an array the parser locates the error in the whole output. In
    /// JSON lines it only sees one line, so the container number replaces
    /// its `line 1`.
    #[test]
    fn error_text() {
        let rows = [
            ("not json", "container 1: expected ident at column 2"),
            (
                "{}\n\n{}\n{\"State\":}\n{}",
                "container 3: expected value at column 10",
            ),
            ("{}\n{} x", "container 2: trailing characters at column 4"),
            (
                "{}\n{",
                "container 2: EOF while parsing an object at column 1",
            ),
            ("[{},\n {} x]", "expected `,` or `]` at line 2 column 5"),
            ("[{}]x", "trailing characters at line 1 column 5"),
            ("{}\n7", "container 2 is not a JSON object"),
            ("[{}, 7]", "container 2 is not a JSON object"),
        ];
        for (index, (stdout, message)) in rows.iter().enumerate() {
            assert_eq!(
                parse(stdout).map_err(|err| err.to_string()),
                Err((*message).to_owned()),
                "row {}",
                index + 1
            );
        }
        assert_eq!(
            PsError::NotAnArray.to_string(),
            "the output is not a JSON array"
        );
    }
}

//! `${VAR}` expansion in service paths (`RUST_MIGRATION.md` Part 6).
//!
//! Mirrors `replace_env_vars` in the Python reference. Only the real process
//! environment is used, never a `.env` file (`DECISIONS.md` D20). The lookup
//! is injected so tests never touch the process environment.

use std::ffi::OsString;
use std::path::PathBuf;

use thiserror::Error;

/// Why a service path could not be expanded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExpandError {
    /// `name` is kept separately because `status` prints
    /// `missing env var <name>` (Part 10a). `path` is the path as written.
    #[error("environment variable '{name}' is required, used in '{path}'")]
    MissingVar { name: String, path: String },
}

/// Replaces every `${NAME}` in `path`, where `NAME` is one or more ASCII
/// letters, digits or underscores, with the value `lookup` returns for it.
///
/// # Errors
///
/// [`ExpandError::MissingVar`] for the first variable, from the left, that
/// `lookup` does not know.
pub fn expand<F>(path: &str, lookup: F) -> Result<PathBuf, ExpandError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let mut expanded = OsString::with_capacity(path.len());
    let mut rest = path;
    while let Some((before, after)) = rest.split_once("${") {
        expanded.push(before);
        let Some((name, tail)) = variable(after) else {
            // Not a variable: keep `${` literally and scan on after it.
            // No match can start inside `${`, as one starts with `$`.
            expanded.push("${");
            rest = after;
            continue;
        };
        let value = lookup(name).ok_or_else(|| ExpandError::MissingVar {
            name: name.to_owned(),
            path: path.to_owned(),
        })?;
        expanded.push(value);
        rest = tail;
    }
    expanded.push(rest);
    Ok(PathBuf::from(expanded))
}

/// Splits `NAME}tail` (the text after a `${`) into `NAME` and `tail`, or
/// returns `None` when it does not start with a valid name followed by `}`.
fn variable(after: &str) -> Option<(&str, &str)> {
    let len = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(after.len());
    let (name, tail) = after.split_at_checked(len)?;
    let tail = tail.strip_prefix('}')?;
    (!name.is_empty()).then_some((name, tail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    type Env<'a> = &'a [(&'a str, &'a str)];

    fn lookup(env: Env<'_>) -> impl Fn(&str) -> Option<OsString> + '_ {
        move |name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    /// Expands each `input` with `env` and compares the result with `expected`.
    fn check_ok(rows: &[(Env, &str, &str)]) {
        for (index, (env, input, expected)) in rows.iter().enumerate() {
            let got = expand(input, lookup(env));
            assert_eq!(
                got,
                Ok(PathBuf::from(expected)),
                "row {}: {input:?} with {env:?}",
                index + 1
            );
        }
    }

    /// Expands each `input` with `env` and expects the missing `name`.
    fn check_missing(rows: &[(Env, &str, &str)]) {
        for (index, (env, input, name)) in rows.iter().enumerate() {
            let got = expand(input, lookup(env));
            let expected = ExpandError::MissingVar {
                name: (*name).to_owned(),
                path: (*input).to_owned(),
            };
            assert_eq!(
                got,
                Err(expected),
                "row {}: {input:?} with {env:?}",
                index + 1
            );
        }
    }

    /// Expected outcome of a Python row: the expanded path, or the missing
    /// variable's name and the full message.
    type Outcome<'a> = Result<&'a str, (&'a str, &'a str)>;

    /// One row per test in `tests/test_helpers.py`, in the same order.
    #[test]
    fn python_test_helpers() {
        let rows: &[(Env, &str, Outcome)] = &[
            // 1. test_replace_env_vars
            (
                &[("ISANAGER_TEST_BASE", "/srv")],
                "${ISANAGER_TEST_BASE}/app",
                Ok("/srv/app"),
            ),
            // 2. test_replace_env_vars_missing
            (
                &[],
                "${ISANAGER_TEST_MISSING}/app",
                Err((
                    "ISANAGER_TEST_MISSING",
                    "environment variable 'ISANAGER_TEST_MISSING' is required, used in '${ISANAGER_TEST_MISSING}/app'",
                )),
            ),
        ];
        for (index, (env, input, expected)) in rows.iter().enumerate() {
            let got = expand(input, lookup(env));
            let got = got.as_ref().map(|path| path.to_str()).map_err(|err| {
                let ExpandError::MissingVar { name, .. } = err;
                (name.as_str(), err.to_string())
            });
            let expected = expected
                .map(Some)
                .map_err(|(name, message)| (name, message.to_owned()));
            assert_eq!(got, expected, "row {}: {input:?}", index + 1);
        }
    }

    #[test]
    fn expands() {
        let ab: Env = &[("A", "/a"), ("B", "b"), ("E", ""), ("a_1", "x")];
        check_ok(&[
            // Several variables, the README TODO.
            (ab, "${A}/srv/${B}", "/a/srv/b"),
            (ab, "${A}${B}", "/ab"),
            (ab, "${B}/${B}", "b/b"),
            (ab, "/${a_1}/", "/x/"),
            // No match, the README TODO.
            (ab, "/srv/app", "/srv/app"),
            (ab, "", ""),
            // An empty value is valid.
            (ab, "/srv${E}/app", "/srv/app"),
            // Anything that does not match `${[a-zA-Z0-9_]+}` stays literal.
            (ab, "$A/app", "$A/app"),
            (ab, "${A:-x}/app", "${A:-x}/app"),
            (ab, "${}/app", "${}/app"),
            (ab, "${A", "${A"),
            (ab, "${A/b}", "${A/b}"),
            (ab, "${É}", "${É}"),
            (ab, "$", "$"),
            (ab, "${", "${"),
            (ab, "$${A}", "$/a"),
            (ab, "${${A}}", "${/a}"),
            (ab, "/é/${B}", "/é/b"),
        ]);
    }

    /// A value is used as it is, never expanded again.
    #[test]
    fn no_recursion() {
        check_ok(&[
            (&[("A", "${B}"), ("B", "b")], "/${A}", "/${B}"),
            (&[("A", "$")], "${A}{B}", "${B}"),
            (&[("A", "${MISSING}")], "${A}", "${MISSING}"),
        ]);
    }

    #[test]
    fn missing() {
        check_missing(&[
            (&[], "${A}", "A"),
            (&[], "${A}/${B}", "A"),
            (&[("A", "/a")], "${A}/${B}", "B"),
            (&[("a", "/a")], "${A}", "A"),
            (&[], "$X/${B}/${C}", "B"),
        ]);
    }

    /// Bytes that are not UTF-8 come through unchanged, like Python's
    /// surrogateescape round trip from `getenv` to the child's `cwd`.
    #[test]
    fn keeps_non_utf8_values() {
        let raw = OsStr::from_bytes(b"/srv/\xff\xfe");
        let got = expand("${RAW}/app", |name| (name == "RAW").then(|| raw.to_owned()));
        let mut expected = raw.to_owned();
        expected.push("/app");
        assert_eq!(got, Ok(PathBuf::from(expected)));
    }
}

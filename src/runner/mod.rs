//! Running `docker` (Part 7).
//!
//! [`Runner`] is the seam between isanager and the processes it spawns: the
//! real implementation is [`system::SystemRunner`], unit tests use a scripted
//! fake. Everything around the spawn (path expansion, trimming, what is
//! logged at which level) lives here, above the trait, so it is tested
//! without starting a process.

pub mod system;

#[cfg(test)]
pub mod fake;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use log::Level;
use thiserror::Error;

use crate::expand::{ExpandError, expand};

/// What a child run with [`Runner::captured`] left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    /// Exit status 0.
    pub success: bool,
    /// Decoded lossily: bytes that are not UTF-8 become U+FFFD
    /// (`docs/decisions.md` D22, D25). `\r\n` and a lone `\r` become `\n`.
    pub stdout: String,
    /// Decoded like `stdout`.
    pub stderr: String,
}

/// Spawns processes. One method per way of running `docker`. `Sync`, so
/// `status` can share one runner between its worker threads (Part 10a).
pub trait Runner: Sync {
    /// Runs `argv` in `cwd` with stdout and stderr merged into one stream
    /// (Part 7a), calling `on_line` with each raw line as it arrives.
    /// The child gets no stdin (`docs/decisions.md` D23).
    ///
    /// # Errors
    ///
    /// The process could not be started (program not found, permission
    /// denied, ...) or its output could not be read.
    fn merged(&self, cwd: &Path, argv: &[&str], on_line: &mut dyn FnMut(&str)) -> io::Result<bool>;

    /// Runs `argv` in `cwd` attached to the terminal (Part 7b): the child
    /// inherits stdin, stdout and stderr. Returns once the child has exited,
    /// `true` for exit status 0 or when Ctrl+C arrived while it ran
    /// (`docs/decisions.md` D24).
    ///
    /// # Errors
    ///
    /// The process could not be started or waited for.
    fn attached(&self, cwd: &Path, argv: &[&str]) -> io::Result<bool>;

    /// Runs `argv` in `cwd` with stdout and stderr captured separately
    /// (Part 10a) and returns both once the child has exited. The child gets
    /// no stdin (`docs/decisions.md` D25).
    ///
    /// # Errors
    ///
    /// The process could not be started or its output could not be read.
    fn captured(&self, cwd: &Path, argv: &[&str]) -> io::Result<Captured>;
}

/// What a service path was resolved against (`docs/decisions.md` D15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anchor {
    /// The expanded path was already absolute.
    Absolute,
    /// A relative path, joined to `[services] base_dir`.
    BaseDir(PathBuf),
    /// A relative path without a base dir: it starts from the current
    /// directory.
    CurrentDir,
}

/// Why a service path cannot be used as the working directory.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CwdError {
    #[error(transparent)]
    MissingVar(#[from] ExpandError),
    /// The resolved path does not exist or is not a directory. `written` is
    /// the path as in `config.yaml`.
    #[error("path not found: {}", .resolved.display())]
    NotADirectory {
        written: String,
        resolved: PathBuf,
        anchor: Anchor,
    },
}

impl CwdError {
    /// For a path that is not a directory, the debug line that shows the path
    /// as written, the absolute path it resolved to and what it was resolved
    /// against, or that it expanded to nothing (D28).
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        let Self::NotADirectory {
            written,
            resolved,
            anchor,
        } = self
        else {
            return None;
        };
        if resolved.as_os_str().is_empty() {
            return Some(format!(
                "path not found: '{written}' expands to an empty path"
            ));
        }
        let absolute = std::path::absolute(resolved).unwrap_or_else(|_| resolved.clone());
        let from = match anchor {
            Anchor::Absolute => String::new(),
            Anchor::BaseDir(dir) => format!(" (relative to base_dir {})", dir.display()),
            Anchor::CurrentDir => std::env::current_dir().map_or_else(
                |_| " (relative to the current directory)".to_owned(),
                |dir| format!(" (relative to the current directory {})", dir.display()),
            ),
        };
        Some(format!(
            "path not found: '{written}' resolved to {}{from}",
            absolute.display()
        ))
    }
}

/// Expands `${VAR}` and `$VAR` in `path` (Part 6, D28), joins a relative
/// result to `base_dir` when there is one (D15), and checks that the result is
/// a directory. An absolute result is used as it is, and a relative one
/// without `base_dir` starts from the current directory.
///
/// # Errors
///
/// See [`CwdError`].
pub fn resolve_cwd<F>(path: &str, base_dir: Option<&Path>, lookup: F) -> Result<PathBuf, CwdError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let expanded = expand(path, lookup)?;
    let (cwd, anchor) = match base_dir {
        _ if expanded.is_absolute() => (expanded, Anchor::Absolute),
        // An empty path is never found: joined to the base dir it would be
        // the base dir itself.
        Some(base) if expanded.as_os_str().is_empty() => {
            (expanded, Anchor::BaseDir(base.to_owned()))
        }
        Some(base) => (base.join(&expanded), Anchor::BaseDir(base.to_owned())),
        None => (expanded, Anchor::CurrentDir),
    };
    if !cwd.as_os_str().is_empty() && cwd.is_dir() {
        Ok(cwd)
    } else {
        Err(CwdError::NotADirectory {
            written: path.to_owned(),
            resolved: cwd,
            anchor,
        })
    }
}

/// Logs a path problem at error, then its [`CwdError::detail`] at debug.
fn log_cwd_error(err: &CwdError, log: &mut dyn FnMut(Level, &str)) {
    log(Level::Error, &err.to_string());
    if let Some(detail) = err.detail() {
        log(Level::Debug, &detail);
    }
}

/// Python's `execute(path, cmd)` (Part 7a): runs `argv` in the service
/// `path` and reports whether it exited 0. Every output line is logged at
/// debug as it arrives. On failure the whole output is logged once at error,
/// unless debug already showed it. A path or spawn problem is logged at
/// error and fails only this call (`docs/decisions.md` D7, D22). A Compose
/// question answered no for lack of stdin is warned about whatever the
/// level (D23).
pub fn execute(runner: &dyn Runner, path: &str, base_dir: Option<&Path>, argv: &[&str]) -> bool {
    capture(
        runner,
        path,
        base_dir,
        argv,
        |name| std::env::var_os(name),
        log::log_enabled!(Level::Debug),
        &mut |level, message| match level {
            Level::Warn => crate::logging::warn_always(module_path!(), message),
            level => log::log!(level, "{message}"),
        },
    )
}

/// The logic of [`execute`], with the env lookup, the debug switch and the
/// log sink injected. Entries at [`Level::Warn`] must be shown whatever the
/// configured level.
fn capture<F>(
    runner: &dyn Runner,
    path: &str,
    base_dir: Option<&Path>,
    argv: &[&str],
    lookup: F,
    debug_enabled: bool,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    let cwd = match resolve_cwd(path, base_dir, lookup) {
        Ok(cwd) => cwd,
        Err(err) => {
            log_cwd_error(&err, log);
            return false;
        }
    };
    let mut output = Vec::new();
    let mut declined = Vec::new();
    let result = runner.merged(&cwd, argv, &mut |raw| {
        let line = raw.trim_end_matches(is_python_space);
        if !line.is_empty() {
            log(Level::Debug, line);
            output.push(line.to_owned());
            if let Some((question, _)) = line.split_once(DATA_LOSS_PROMPT) {
                declined.push(format!("{question}{DATA_LOSS_PROMPT}"));
            }
        }
    });
    let ok = result.as_ref().is_ok_and(|ok| *ok);
    if !ok {
        // Failed, or the output could not be read to the end: show what was
        // collected, unless debug already showed it line by line.
        if !debug_enabled && !output.is_empty() {
            log(Level::Error, &output.join("\n"));
        }
        if let Err(err) = result {
            log(Level::Error, &cannot_run(argv, &err));
        }
    }
    for question in declined {
        log(
            Level::Warn,
            &format!(
                "docker asked \"{question}\" and the answer was no: run \"{}\" yourself in {} to answer it",
                argv.join(" "),
                cwd.display()
            ),
        );
    }
    ok
}

/// Python's `attach(path, cmd)` (Part 7b): runs `argv` in the service
/// `path` attached to the terminal, so docker writes straight to it, and
/// reports whether it exited 0. Ctrl+C while attached is a success. A path or
/// spawn problem is logged at error and fails only this call (`docs/decisions.md`
/// D7, D22). A non zero exit logs nothing: docker's own stderr already
/// reached the terminal.
pub fn attach(runner: &dyn Runner, path: &str, base_dir: Option<&Path>, argv: &[&str]) -> bool {
    attach_with(
        runner,
        path,
        base_dir,
        argv,
        |name| std::env::var_os(name),
        &mut |level, message| log::log!(level, "{message}"),
    )
}

/// The logic of [`attach`], with the env lookup and the log sink injected.
fn attach_with<F>(
    runner: &dyn Runner,
    path: &str,
    base_dir: Option<&Path>,
    argv: &[&str],
    lookup: F,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    let cwd = match resolve_cwd(path, base_dir, lookup) {
        Ok(cwd) => cwd,
        Err(err) => {
            log_cwd_error(&err, log);
            return false;
        }
    };
    match runner.attached(&cwd, argv) {
        Ok(ok) => ok,
        Err(err) => {
            log(Level::Error, &cannot_run(argv, &err));
            false
        }
    }
}

/// The message for a process that could not be started or read
/// (`docs/decisions.md` D22).
pub(crate) fn cannot_run(argv: &[&str], err: &io::Error) -> String {
    let program = argv.first().copied().unwrap_or_default();
    format!("cannot run {program}: {err}")
}

/// The end of the only question Compose asks (volume config changed). With
/// no stdin it prints the question without a newline and answers no itself
/// (`docs/decisions.md` D23).
const DATA_LOSS_PROMPT: &str = "(data will be lost)?";

/// Whitespace as Python's `str.rstrip()` sees it: Unicode `White_Space`
/// plus the ASCII separators U+001C to U+001F.
pub(crate) fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeRunner, Response};
    use super::*;

    const ARGV: &[&str] = &["docker", "compose", "up", "-d"];

    type Logged = Vec<(Level, String)>;

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    /// Runs `capture` in `dir` with `runner` and returns the result and
    /// everything logged.
    fn run(runner: &FakeRunner, path: &str, debug_enabled: bool) -> (bool, Logged) {
        let mut logged = Vec::new();
        let ok = capture(
            runner,
            path,
            None,
            ARGV,
            no_env,
            debug_enabled,
            &mut |l, m| {
                logged.push((l, m.to_owned()));
            },
        );
        (ok, logged)
    }

    fn debug(lines: &[&str]) -> Logged {
        lines
            .iter()
            .map(|line| (Level::Debug, (*line).to_owned()))
            .collect()
    }

    fn error(message: &str) -> Logged {
        vec![(Level::Error, message.to_owned())]
    }

    /// Raw lines are right trimmed and empty ones dropped.
    #[test]
    fn trims_and_drops_empty_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let rows: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&["a"], &["a"]),
            (&["a  ", "b\t", "c \t "], &["a", "b", "c"]),
            (&["", " ", "\t", "a"], &["a"]),
            (&["  indented"], &["  indented"]),
            (&["a b  c "], &["a b  c"]),
            // Python's rstrip() also strips U+001C to U+001F and U+0085.
            (
                &["a\u{1f}", "\u{1c}\u{1d}\u{1e}", "b\u{85}\u{a0}"],
                &["a", "b"],
            ),
            // Not whitespace for Python either.
            (&["a\u{200b}"], &["a\u{200b}"]),
        ];
        for (index, (raw, kept)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([Response::ok(raw)]);
            let (ok, logged) = run(&runner, path, true);
            assert!(ok, "row {}", index + 1);
            assert_eq!(logged, debug(kept), "row {}", index + 1);
        }
    }

    /// Debug lines are logged whatever the level: the logger filters them.
    /// The error dump depends on the outcome and on whether debug is on.
    #[test]
    fn logging_by_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let ab = &["a ", "", "b"];
        let rows: &[(Response, bool, bool, Logged)] = &[
            // Success: debug lines only.
            (Response::ok(ab), false, true, debug(&["a", "b"])),
            (Response::ok(ab), true, true, debug(&["a", "b"])),
            // Failure, debug off: the whole output once more at error.
            (
                Response::failed(ab),
                false,
                false,
                [debug(&["a", "b"]), error("a\nb")].concat(),
            ),
            // Failure, debug on: already shown line by line, no dump.
            (Response::failed(ab), true, false, debug(&["a", "b"])),
            // Failure without output: nothing to dump.
            (Response::failed(&[]), false, false, vec![]),
            (Response::failed(&["  ", ""]), false, false, vec![]),
            // Reading failed part way: what arrived is dumped, then the cause.
            (
                Response::read_error(ab, io::ErrorKind::BrokenPipe),
                false,
                false,
                [
                    debug(&["a", "b"]),
                    error("a\nb"),
                    error(&format!(
                        "cannot run docker: {}",
                        io::Error::from(io::ErrorKind::BrokenPipe)
                    )),
                ]
                .concat(),
            ),
            (
                Response::read_error(ab, io::ErrorKind::BrokenPipe),
                true,
                false,
                [
                    debug(&["a", "b"]),
                    error(&format!(
                        "cannot run docker: {}",
                        io::Error::from(io::ErrorKind::BrokenPipe)
                    )),
                ]
                .concat(),
            ),
        ];
        for (index, (response, debug_enabled, want_ok, want_logged)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([response.clone()]);
            let (ok, logged) = run(&runner, path, *debug_enabled);
            assert_eq!(ok, *want_ok, "row {}", index + 1);
            assert_eq!(&logged, want_logged, "row {}", index + 1);
        }
    }

    /// With no stdin, Compose answers its volume prompt with no by itself and
    /// glues the question to the next line (seen on Compose 5.8.1). That is
    /// warned about whatever the outcome and the level (D23).
    #[test]
    fn warns_on_declined_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let question = "Volume \"app_data\" exists but doesn't match configuration in compose file. Recreate (data will be lost)?";
        let glued = format!("{question} Container app-1 Running");
        let warning = format!(
            "docker asked \"{question}\" and the answer was no: run \"docker compose up -d\" yourself in {path} to answer it"
        );
        let warn = vec![(Level::Warn, warning)];
        let rows: Vec<(Response, bool, bool, Logged)> = vec![
            (
                Response::ok(&[&glued]),
                false,
                true,
                [debug(&[&glued]), warn.clone()].concat(),
            ),
            // The prompt as the last output, without a newline.
            (
                Response::ok(&["Network up", question]),
                false,
                true,
                [debug(&["Network up", question]), warn.clone()].concat(),
            ),
            (
                Response::failed(&[&glued]),
                false,
                false,
                [debug(&[&glued]), error(&glued), warn.clone()].concat(),
            ),
            (
                Response::failed(&[&glued]),
                true,
                false,
                [debug(&[&glued]), warn.clone()].concat(),
            ),
            // Two volumes, two warnings.
            (
                Response::ok(&[&glued, &glued]),
                false,
                true,
                [debug(&[&glued, &glued]), warn.clone(), warn.clone()].concat(),
            ),
        ];
        for (index, (response, debug_enabled, want_ok, want_logged)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([response.clone()]);
            let (ok, logged) = run(&runner, path, *debug_enabled);
            assert_eq!(ok, *want_ok, "row {}", index + 1);
            assert_eq!(&logged, want_logged, "row {}", index + 1);
        }
    }

    #[test]
    fn passes_expanded_cwd_and_argv() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap().to_owned();
        let runner = FakeRunner::new([]);
        let mut logged = Vec::new();
        let ok = capture(
            &runner,
            "${BASE}",
            None,
            ARGV,
            |name| (name == "BASE").then(|| OsString::from(&base)),
            false,
            &mut |l, m| logged.push((l, m.to_owned())),
        );
        assert!(ok);
        assert_eq!(logged, Logged::new());
        let argv = ARGV.iter().map(|arg| (*arg).to_owned()).collect();
        assert_eq!(runner.calls(), vec![(dir.path().to_owned(), argv)]);
    }

    /// Path problems fail the call without spawning anything (D7).
    #[test]
    fn path_errors_skip_the_runner() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let missing = dir.path().join("missing");
        let not_found = |path: &Path| {
            let mut logged = error(&format!("path not found: {}", path.display()));
            logged.extend(debug(&[&format!(
                "path not found: '{}' resolved to {}",
                path.display(),
                path.display()
            )]));
            logged
        };
        let rows = [
            (
                "${NOPE}/app".to_owned(),
                error("environment variable 'NOPE' is required, used in '${NOPE}/app'"),
            ),
            (file.to_str().unwrap().to_owned(), not_found(&file)),
            (missing.to_str().unwrap().to_owned(), not_found(&missing)),
        ];
        for (index, (path, expected)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([]);
            let (ok, logged) = run(&runner, path, true);
            assert!(!ok, "row {}", index + 1);
            assert_eq!(&logged, expected, "row {}", index + 1);
            assert!(runner.calls().is_empty(), "row {}", index + 1);
        }
    }

    /// A spawn failure is logged with the program name and fails the call.
    #[test]
    fn spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let runner = FakeRunner::new([Response::spawn_error(io::ErrorKind::NotFound)]);
        let (ok, logged) = run(&runner, path, false);
        assert!(!ok);
        let reason = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(logged, error(&format!("cannot run docker: {reason}")));
    }

    fn not_a_dir(written: &str, resolved: &Path, anchor: Anchor) -> Result<PathBuf, CwdError> {
        Err(CwdError::NotADirectory {
            written: written.to_owned(),
            resolved: resolved.to_owned(),
            anchor,
        })
    }

    /// Rows: path as written, base dir, expected result (D15, D28).
    #[test]
    fn resolves_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        let base = dir.path().join("base");
        std::fs::create_dir_all(base.join("svc")).unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let lookup = |name: &str| match name {
            "ROOT" => Some(OsString::from(&root)),
            "SUB" => Some(OsString::from("svc")),
            "EMPTY" => Some(OsString::new()),
            _ => None,
        };
        let some_base = Some(base.as_path());
        let rows: Vec<(String, Option<&Path>, Result<PathBuf, CwdError>)> = vec![
            (root.clone(), None, Ok(dir.path().to_owned())),
            ("${ROOT}".to_owned(), None, Ok(dir.path().to_owned())),
            ("$ROOT".to_owned(), None, Ok(dir.path().to_owned())),
            (
                "${X}/a".to_owned(),
                None,
                Err(CwdError::MissingVar(ExpandError::MissingVar {
                    name: "X".to_owned(),
                    path: "${X}/a".to_owned(),
                })),
            ),
            (
                "${ROOT}/file".to_owned(),
                None,
                not_a_dir("${ROOT}/file", &file, Anchor::Absolute),
            ),
            (
                "${ROOT}/missing".to_owned(),
                None,
                not_a_dir(
                    "${ROOT}/missing",
                    &dir.path().join("missing"),
                    Anchor::Absolute,
                ),
            ),
            // An absolute path ignores the base dir.
            ("$ROOT".to_owned(), some_base, Ok(dir.path().to_owned())),
            // A relative path starts from the base dir, after expansion.
            ("svc".to_owned(), some_base, Ok(base.join("svc"))),
            ("$SUB".to_owned(), some_base, Ok(base.join("svc"))),
            (
                "nope".to_owned(),
                some_base,
                not_a_dir("nope", &base.join("nope"), Anchor::BaseDir(base.clone())),
            ),
            // An empty path is never the base dir itself.
            (
                String::new(),
                some_base,
                not_a_dir("", Path::new(""), Anchor::BaseDir(base.clone())),
            ),
            (
                "$EMPTY".to_owned(),
                some_base,
                not_a_dir("$EMPTY", Path::new(""), Anchor::BaseDir(base.clone())),
            ),
            (
                String::new(),
                None,
                not_a_dir("", Path::new(""), Anchor::CurrentDir),
            ),
            // Without a base dir it stays relative to the current directory.
            (
                "isanager-no-such-dir".to_owned(),
                None,
                not_a_dir(
                    "isanager-no-such-dir",
                    Path::new("isanager-no-such-dir"),
                    Anchor::CurrentDir,
                ),
            ),
        ];
        for (index, (path, base_dir, expected)) in rows.iter().enumerate() {
            assert_eq!(
                &resolve_cwd(path, *base_dir, lookup),
                expected,
                "row {}",
                index + 1
            );
        }
    }

    #[test]
    fn not_found_detail() {
        let cwd = std::env::current_dir().unwrap();
        let rows = [
            (
                not_a_dir("/srv/x", Path::new("/srv/x"), Anchor::Absolute),
                Some("path not found: '/srv/x' resolved to /srv/x".to_owned()),
            ),
            (
                not_a_dir(
                    "$S/x",
                    Path::new("/base/svc/x"),
                    Anchor::BaseDir(PathBuf::from("/base")),
                ),
                Some(
                    "path not found: '$S/x' resolved to /base/svc/x (relative to base_dir /base)"
                        .to_owned(),
                ),
            ),
            (
                not_a_dir("rel", Path::new("rel"), Anchor::CurrentDir),
                Some(format!(
                    "path not found: 'rel' resolved to {} (relative to the current directory {})",
                    cwd.join("rel").display(),
                    cwd.display()
                )),
            ),
            (
                not_a_dir("$E", Path::new(""), Anchor::BaseDir(PathBuf::from("/base"))),
                Some("path not found: '$E' expands to an empty path".to_owned()),
            ),
            (
                Err(CwdError::MissingVar(ExpandError::MissingVar {
                    name: "X".to_owned(),
                    path: "$X".to_owned(),
                })),
                None,
            ),
        ];
        for (index, (err, expected)) in rows.into_iter().enumerate() {
            assert_eq!(err.unwrap_err().detail(), expected, "row {}", index + 1);
        }
    }

    /// Runs `attach_with` in `path` and returns the result and everything
    /// logged.
    fn run_attach(runner: &FakeRunner, path: &str) -> (bool, Logged) {
        let mut logged = Vec::new();
        let ok = attach_with(runner, path, None, LOGS, no_env, &mut |l, m| {
            logged.push((l, m.to_owned()));
        });
        (ok, logged)
    }

    const LOGS: &[&str] = &["docker", "compose", "logs", "-f"];

    /// The runner's verdict is the result, and nothing is logged: docker
    /// wrote to the terminal itself. Ctrl+C is reported as `Ok(true)` by the
    /// real runner, so it is the first row here.
    #[test]
    fn attach_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let rows = [(Response::ok(&[]), true), (Response::failed(&[]), false)];
        for (index, (response, want_ok)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([response.clone()]);
            let (ok, logged) = run_attach(&runner, path);
            assert_eq!(ok, *want_ok, "row {}", index + 1);
            assert_eq!(logged, Logged::new(), "row {}", index + 1);
            let argv = LOGS.iter().map(|arg| (*arg).to_owned()).collect();
            assert_eq!(
                runner.calls(),
                vec![(dir.path().to_owned(), argv)],
                "row {}",
                index + 1
            );
        }
    }

    #[test]
    fn attach_passes_expanded_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap().to_owned();
        let runner = FakeRunner::new([]);
        let ok = attach_with(
            &runner,
            "${BASE}",
            None,
            LOGS,
            |name| (name == "BASE").then(|| OsString::from(&base)),
            &mut |_, _| {},
        );
        assert!(ok);
        assert_eq!(runner.calls().first().unwrap().0, dir.path());
    }

    /// Path problems fail the call without spawning anything (D7, D22).
    #[test]
    fn attach_path_errors_skip_the_runner() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let missing = dir.path().join("missing");
        let not_found = |path: &Path| {
            let mut logged = error(&format!("path not found: {}", path.display()));
            logged.extend(debug(&[&format!(
                "path not found: '{}' resolved to {}",
                path.display(),
                path.display()
            )]));
            logged
        };
        let rows = [
            (
                "${NOPE}/app".to_owned(),
                error("environment variable 'NOPE' is required, used in '${NOPE}/app'"),
            ),
            (file.to_str().unwrap().to_owned(), not_found(&file)),
            (missing.to_str().unwrap().to_owned(), not_found(&missing)),
        ];
        for (index, (path, expected)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([]);
            let (ok, logged) = run_attach(&runner, path);
            assert!(!ok, "row {}", index + 1);
            assert_eq!(&logged, expected, "row {}", index + 1);
            assert!(runner.calls().is_empty(), "row {}", index + 1);
        }
    }

    #[test]
    fn attach_spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let runner = FakeRunner::new([Response::spawn_error(io::ErrorKind::NotFound)]);
        let (ok, logged) = run_attach(&runner, path);
        assert!(!ok);
        let reason = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(logged, error(&format!("cannot run docker: {reason}")));
    }

    /// The public wrapper reads the real environment and logger: only the
    /// result is checked.
    #[test]
    fn attach_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let runner = FakeRunner::new([Response::ok(&[]), Response::failed(&[])]);
        assert!(attach(&runner, path, None, LOGS));
        assert!(!attach(&runner, path, None, LOGS));
        assert!(!attach(&runner, "${ISANAGER_TEST_UNSET_VAR}", None, LOGS));
        assert_eq!(runner.calls().len(), 2);
    }

    /// The public wrapper reads the real environment and logger. Nothing is
    /// installed as logger in unit tests, so only the result is checked.
    #[test]
    fn execute_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let runner = FakeRunner::new([
            Response::ok(&["a"]),
            Response::failed(&["b"]),
            // Goes through the always shown warning (written to stderr).
            Response::ok(&["Recreate (data will be lost)?"]),
        ]);
        assert!(execute(&runner, path, None, ARGV));
        assert!(!execute(&runner, path, None, ARGV));
        assert!(execute(&runner, path, None, ARGV));
        assert_eq!(runner.calls().len(), 3);
    }
}

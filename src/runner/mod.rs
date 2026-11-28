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

/// Why a service path cannot be used as the working directory.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CwdError {
    #[error(transparent)]
    MissingVar(#[from] ExpandError),
    /// The expanded path does not exist or is not a directory.
    #[error("path not found: {}", .0.display())]
    NotADirectory(PathBuf),
}

/// Expands `${VAR}` in `path` (Part 6) and checks that the result is a
/// directory.
///
/// # Errors
///
/// See [`CwdError`].
pub fn resolve_cwd<F>(path: &str, lookup: F) -> Result<PathBuf, CwdError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let cwd = expand(path, lookup)?;
    if cwd.is_dir() {
        Ok(cwd)
    } else {
        Err(CwdError::NotADirectory(cwd))
    }
}

/// Python's `execute(path, cmd)` (Part 7a): runs `argv` in the service
/// `path` and reports whether it exited 0. Every output line is logged at
/// debug as it arrives. On failure the whole output is logged once at error,
/// unless debug already showed it. A path or spawn problem is logged at
/// error and fails only this call (`docs/decisions.md` D7, D22). A Compose
/// question answered no for lack of stdin is warned about whatever the
/// level (D23).
pub fn execute(runner: &dyn Runner, path: &str, argv: &[&str]) -> bool {
    capture(
        runner,
        path,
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
    argv: &[&str],
    lookup: F,
    debug_enabled: bool,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    let cwd = match resolve_cwd(path, lookup) {
        Ok(cwd) => cwd,
        Err(err) => {
            log(Level::Error, &err.to_string());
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
pub fn attach(runner: &dyn Runner, path: &str, argv: &[&str]) -> bool {
    attach_with(
        runner,
        path,
        argv,
        |name| std::env::var_os(name),
        &mut |level, message| log::log!(level, "{message}"),
    )
}

/// The logic of [`attach`], with the env lookup and the log sink injected.
fn attach_with<F>(
    runner: &dyn Runner,
    path: &str,
    argv: &[&str],
    lookup: F,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    F: Fn(&str) -> Option<OsString>,
{
    let cwd = match resolve_cwd(path, lookup) {
        Ok(cwd) => cwd,
        Err(err) => {
            log(Level::Error, &err.to_string());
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
        let ok = capture(runner, path, ARGV, no_env, debug_enabled, &mut |l, m| {
            logged.push((l, m.to_owned()));
        });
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
        let rows = [
            (
                "${NOPE}/app".to_owned(),
                "environment variable 'NOPE' is required, used in '${NOPE}/app'".to_owned(),
            ),
            (
                file.to_str().unwrap().to_owned(),
                format!("path not found: {}", file.display()),
            ),
            (
                missing.to_str().unwrap().to_owned(),
                format!("path not found: {}", missing.display()),
            ),
        ];
        for (index, (path, message)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([]);
            let (ok, logged) = run(&runner, path, true);
            assert!(!ok, "row {}", index + 1);
            assert_eq!(logged, error(message), "row {}", index + 1);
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

    #[test]
    fn resolves_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let lookup = |name: &str| (name == "ROOT").then(|| OsString::from(&root));
        let rows: Vec<(String, Result<PathBuf, CwdError>)> = vec![
            (root.clone(), Ok(dir.path().to_owned())),
            ("${ROOT}".to_owned(), Ok(dir.path().to_owned())),
            (
                "${X}/a".to_owned(),
                Err(CwdError::MissingVar(ExpandError::MissingVar {
                    name: "X".to_owned(),
                    path: "${X}/a".to_owned(),
                })),
            ),
            (
                "${ROOT}/file".to_owned(),
                Err(CwdError::NotADirectory(file.clone())),
            ),
            (
                "${ROOT}/missing".to_owned(),
                Err(CwdError::NotADirectory(dir.path().join("missing"))),
            ),
        ];
        for (index, (path, expected)) in rows.iter().enumerate() {
            assert_eq!(&resolve_cwd(path, lookup), expected, "row {}", index + 1);
        }
    }

    /// Runs `attach_with` in `path` and returns the result and everything
    /// logged.
    fn run_attach(runner: &FakeRunner, path: &str) -> (bool, Logged) {
        let mut logged = Vec::new();
        let ok = attach_with(runner, path, LOGS, no_env, &mut |l, m| {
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
        let rows = [
            (
                "${NOPE}/app".to_owned(),
                "environment variable 'NOPE' is required, used in '${NOPE}/app'".to_owned(),
            ),
            (
                file.to_str().unwrap().to_owned(),
                format!("path not found: {}", file.display()),
            ),
            (
                missing.to_str().unwrap().to_owned(),
                format!("path not found: {}", missing.display()),
            ),
        ];
        for (index, (path, message)) in rows.iter().enumerate() {
            let runner = FakeRunner::new([]);
            let (ok, logged) = run_attach(&runner, path);
            assert!(!ok, "row {}", index + 1);
            assert_eq!(logged, error(message), "row {}", index + 1);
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
        assert!(attach(&runner, path, LOGS));
        assert!(!attach(&runner, path, LOGS));
        assert!(!attach(&runner, "${ISANAGER_TEST_UNSET_VAR}", LOGS));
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
        assert!(execute(&runner, path, ARGV));
        assert!(!execute(&runner, path, ARGV));
        assert!(execute(&runner, path, ARGV));
        assert_eq!(runner.calls().len(), 3);
    }
}

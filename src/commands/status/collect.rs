//! Collecting the state of every service (Part 10a).
//!
//! Mirrors `service_status` in the Python `manager.py` and the thread pool
//! around it in `status`: `docker compose ps -a --format json` runs in each
//! service path, at most [`MAX_PARALLEL`] at a time, and the results come
//! back in target order whatever order they finish in. The output is parsed
//! into containers (Part 10b). Nothing aborts the collection: every problem
//! becomes an error row for that service.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use log::Level;
use thiserror::Error;

use super::ps::{self, Container};
use crate::config::Service;
use crate::expand::ExpandError;
use crate::runner::{self, Captured, CwdError, Runner};

/// Python's `ThreadPoolExecutor(max_workers=8)`.
pub const MAX_PARALLEL: usize = 8;

/// The docker invocation run in every service path.
pub const PS: &[&str] = &["docker", "compose", "ps", "-a", "--format", "json"];

/// Why a service has no state. Displays the text of its `error` row.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StatusError {
    /// A `${VAR}` in the path is not set. Holds the variable name.
    #[error("missing env var {0}")]
    MissingVar(String),
    /// The expanded path does not exist or is not a directory.
    #[error("path not found: {}", .0.display())]
    PathNotFound(PathBuf),
    /// docker could not be started or read: `cannot run docker: <OS error>`
    /// (`docs/decisions.md` D25).
    #[error("{0}")]
    CannotRun(String),
    /// docker exited non zero: the first line of its stderr, or
    /// `docker compose ps failed` when it printed nothing.
    #[error("{0}")]
    DockerFailed(String),
    /// docker succeeded but its stdout is not ps JSON (Part 10b). The
    /// parser's message is logged at debug (`docs/decisions.md` D26).
    #[error("unreadable docker output")]
    Unreadable,
}

/// The outcome for one service: its containers, or why there are none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus<'a> {
    pub service: &'a Service,
    pub result: Result<Vec<Container>, StatusError>,
}

/// Runs [`PS`] for every service, at most [`MAX_PARALLEL`] at a time, and
/// returns one entry per service in the order given.
pub fn collect<'a>(
    runner: &dyn Runner,
    services: &[&'a Service],
    base_dir: Option<&Path>,
) -> Vec<ServiceStatus<'a>> {
    let log = |level: Level, message: &str| log::log!(level, "{message}");
    collect_with(
        services,
        MAX_PARALLEL,
        &|service| {
            probe(
                service,
                base_dir,
                |name| std::env::var_os(name),
                &|cwd, argv| runner.captured(cwd, argv),
                &log,
            )
        },
        &log,
    )
}

/// The parallel part of [`collect`]: calls `probe_one` for every service on
/// at most `max_parallel` threads and keeps the results in service order.
///
/// Workers take the next service index from a shared counter, like a thread
/// pool's queue, and store each result in that service's slot. The calling
/// thread is one of the workers, so the collection finishes even if no
/// extra thread can be started: that is logged at debug and the run goes on
/// with fewer threads, where Python aborts (`docs/decisions.md` D25).
fn collect_with<'a>(
    services: &[&'a Service],
    max_parallel: usize,
    probe_one: &(dyn Fn(&Service) -> Result<Vec<Container>, StatusError> + Sync),
    log: &(dyn Fn(Level, &str) + Sync),
) -> Vec<ServiceStatus<'a>> {
    let slots: Vec<OnceLock<Result<Vec<Container>, StatusError>>> =
        services.iter().map(|_| OnceLock::new()).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let (Some(service), Some(slot)) = (services.get(index), slots.get(index)) else {
                break;
            };
            // Each index is taken once, so the slot is always empty.
            let _ = slot.set(probe_one(service));
        }
    };
    thread::scope(|scope| {
        for _ in 1..max_parallel.min(services.len()) {
            if let Err(err) = thread::Builder::new().spawn_scoped(scope, work) {
                log(
                    Level::Debug,
                    &format!("cannot start a status thread: {err}"),
                );
            }
        }
        work();
    });
    services
        .iter()
        .zip(slots)
        .map(|(service, slot)| ServiceStatus {
            service,
            // Every slot is filled once the scope ends. Should one ever stay
            // empty, probe again here rather than drop the service's row.
            result: slot.into_inner().unwrap_or_else(|| probe_one(service)),
        })
        .collect()
}

/// Python's `service_status` for one service, with the env lookup, the
/// docker call and the log sink injected. A path that is not found also logs
/// its resolution at debug (`docs/decisions.md` D28).
fn probe<F>(
    service: &Service,
    base_dir: Option<&Path>,
    lookup: F,
    captured: &dyn Fn(&Path, &[&str]) -> io::Result<Captured>,
    log: &dyn Fn(Level, &str),
) -> Result<Vec<Container>, StatusError>
where
    F: Fn(&str) -> Option<OsString>,
{
    // Validation guarantees a path. Without one nothing is found.
    let path = service.path.as_deref().unwrap_or_default();
    let cwd = runner::resolve_cwd(path, base_dir, lookup).map_err(|err| {
        if let Some(detail) = err.detail() {
            log(
                Level::Debug,
                &format!("[{}] {detail}", service.display_name()),
            );
        }
        match err {
            CwdError::MissingVar(ExpandError::MissingVar { name, .. }) => {
                StatusError::MissingVar(name)
            }
            CwdError::NotADirectory { resolved, .. } => StatusError::PathNotFound(resolved),
        }
    })?;
    let output =
        captured(&cwd, PS).map_err(|err| StatusError::CannotRun(runner::cannot_run(PS, &err)))?;
    if output.success {
        return ps::parse(&output.stdout).map_err(|err| {
            log(Level::Debug, &format!("[{}] {err}", service.display_name()));
            StatusError::Unreadable
        });
    }
    let stderr = output.stderr.trim_matches(runner::is_python_space);
    log(
        Level::Debug,
        &format!("[{}] {stderr}", service.display_name()),
    );
    let first = stderr
        .split(is_line_boundary)
        .next()
        .filter(|line| !line.is_empty())
        .unwrap_or("docker compose ps failed");
    Err(StatusError::DockerFailed(first.to_owned()))
}

/// The characters Python's `str.splitlines` ends a line at (`\r\n` counts
/// as `\r` here, which is enough to find the first line).
fn is_line_boundary(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\u{b}'
            | '\u{c}'
            | '\u{1c}'
            | '\u{1d}'
            | '\u{1e}'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::runner::fake::{FakeRunner, Response};

    type Logged = Vec<(Level, String)>;

    fn service(code: &str, path: &str) -> Service {
        Service {
            code: Some(code.to_owned()),
            path: Some(path.to_owned()),
            name: None,
            group: None,
            priority: None,
            build: false,
        }
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn output(success: bool, stdout: &str, stderr: &str) -> Captured {
        Captured {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    /// A scripted docker call for `run_probe`.
    type Script = Box<dyn Fn() -> io::Result<Captured>>;

    /// Runs `probe` for `service` where docker returns `response`. Returns
    /// the result as row text, the number of docker calls and the log.
    fn run_probe(
        service: &Service,
        response: &dyn Fn() -> io::Result<Captured>,
    ) -> (Result<Vec<Container>, String>, usize, Logged) {
        let calls = RefCell::new(0);
        let logged = RefCell::new(Vec::new());
        let result = probe(
            service,
            None,
            no_env,
            &|_, _| {
                *calls.borrow_mut() += 1;
                response()
            },
            &|level, message| logged.borrow_mut().push((level, message.to_owned())),
        );
        (
            result.map_err(|err| err.to_string()),
            calls.into_inner(),
            logged.into_inner(),
        )
    }

    /// Path problems become error rows without running docker.
    #[test]
    fn path_error_rows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let missing = dir.path().join("missing");
        let no_path = Service {
            path: None,
            ..service("a", "")
        };
        // A path that is not found also logs its resolution (D28).
        let detail = |path: &Path| {
            vec![(
                Level::Debug,
                format!(
                    "[a] path not found: '{}' resolved to {}",
                    path.display(),
                    path.display()
                ),
            )]
        };
        let rows = [
            (
                service("a", "${NOPE}/app"),
                "missing env var NOPE".to_owned(),
                Some(Logged::new()),
            ),
            (
                service("a", file.to_str().unwrap()),
                format!("path not found: {}", file.display()),
                Some(detail(&file)),
            ),
            (
                service("a", missing.to_str().unwrap()),
                format!("path not found: {}", missing.display()),
                Some(detail(&missing)),
            ),
            // Validation guarantees a path; without one nothing is found.
            // Its debug line depends on the current directory, so only the
            // row is checked.
            (no_path, "path not found: ".to_owned(), None),
        ];
        for (index, (service, message, expected_log)) in rows.iter().enumerate() {
            let (result, calls, logged) = run_probe(service, &|| Ok(output(true, "", "")));
            assert_eq!(result, Err(message.clone()), "row {}", index + 1);
            assert_eq!(calls, 0, "row {}", index + 1);
            if let Some(expected_log) = expected_log {
                assert_eq!(&logged, expected_log, "row {}", index + 1);
            }
        }
    }

    /// docker problems become error rows: the spawn error (D25), or the
    /// first line of the stripped stderr, split like Python's `splitlines`.
    #[test]
    fn docker_error_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let not_found = io::Error::from(io::ErrorKind::NotFound);
        let failed = |stderr: &'static str| move || Ok(output(false, "ignored", stderr));
        let rows: Vec<(Script, String)> = vec![
            (
                Box::new(|| Err(io::ErrorKind::NotFound.into())),
                format!("cannot run docker: {not_found}"),
            ),
            (Box::new(failed("  first\nsecond\n")), "first".to_owned()),
            (Box::new(failed("one two  \nthree")), "one two  ".to_owned()),
            (Box::new(failed("a\r\nb")), "a".to_owned()),
            (Box::new(failed("a\rb")), "a".to_owned()),
            (Box::new(failed("\u{b}a\u{c}b")), "a".to_owned()),
            (Box::new(failed("a\u{1c}b\u{1d}c")), "a".to_owned()),
            (Box::new(failed("a\u{1e}b")), "a".to_owned()),
            (Box::new(failed("a\u{85}b")), "a".to_owned()),
            (Box::new(failed("a\u{2028}b\u{2029}c")), "a".to_owned()),
            // Not a line boundary for Python.
            (Box::new(failed("a\u{1f}b\tc")), "a\u{1f}b\tc".to_owned()),
            (
                Box::new(failed(" \n\t ")),
                "docker compose ps failed".to_owned(),
            ),
            (Box::new(failed("")), "docker compose ps failed".to_owned()),
        ];
        for (index, (response, message)) in rows.iter().enumerate() {
            let (result, calls, _) = run_probe(&service("a", path), response.as_ref());
            assert_eq!(result, Err(message.clone()), "row {}", index + 1);
            assert_eq!(calls, 1, "row {}", index + 1);
        }
    }

    /// A failing docker logs its whole stripped stderr at debug, even when
    /// empty, like Python. Success logs nothing.
    #[test]
    fn debug_log_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let named = Service {
            name: Some("Alpha".to_owned()),
            ..service("a", path)
        };
        let debug = |message: &str| vec![(Level::Debug, message.to_owned())];
        let rows = [
            (
                named.clone(),
                false,
                " first\nsecond \n",
                debug("[Alpha] first\nsecond"),
            ),
            (service("b", path), false, "", debug("[b] ")),
            (named, true, "warning\n", Logged::new()),
        ];
        for (index, (service, success, stderr, expected)) in rows.iter().enumerate() {
            let (_, _, logged) = run_probe(service, &|| Ok(output(*success, "", stderr)));
            assert_eq!(&logged, expected, "row {}", index + 1);
        }
    }

    /// Unreadable ps output is an error row, with the parser's message
    /// logged at debug under the service name (`docs/decisions.md` D26).
    #[test]
    fn unreadable_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let named = Service {
            name: Some("Alpha".to_owned()),
            ..service("a", path)
        };
        let rows = [
            (
                named,
                "not json",
                "[Alpha] container 1: expected ident at column 2",
            ),
            (
                service("b", path),
                "{}\n1",
                "[b] container 2 is not a JSON object",
            ),
            (
                service("c", path),
                "[{}]x",
                "[c] trailing characters at line 1 column 5",
            ),
        ];
        for (index, (service, stdout, message)) in rows.iter().enumerate() {
            let (result, calls, logged) =
                run_probe(service, &|| Ok(output(true, stdout, "warning")));
            assert_eq!(
                result,
                Err("unreadable docker output".to_owned()),
                "row {}",
                index + 1
            );
            assert_eq!(calls, 1, "row {}", index + 1);
            assert_eq!(
                logged,
                vec![(Level::Debug, (*message).to_owned())],
                "row {}",
                index + 1
            );
        }
    }

    /// Success returns the parsed stdout, whatever stderr says. docker runs
    /// with the ps argv in the expanded path.
    #[test]
    fn success_returns_containers() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap().to_owned();
        let calls = RefCell::new(Vec::new());
        let result = probe(
            &service("a", "${BASE}"),
            None,
            |name| (name == "BASE").then(|| OsString::from(&base)),
            &|cwd, argv| {
                calls.borrow_mut().push((cwd.to_owned(), argv.join(" ")));
                Ok(output(true, " {\"State\":\"running\"}\n\n{}\n", "noise"))
            },
            &|_, _| panic!("nothing is logged on success"),
        );
        let running = Container {
            state: "running".to_owned(),
            ..Container::default()
        };
        assert_eq!(result, Ok(vec![running, Container::default()]));
        assert_eq!(
            calls.into_inner(),
            vec![(
                dir.path().to_owned(),
                "docker compose ps -a --format json".to_owned()
            )]
        );
    }

    fn services(count: usize) -> Vec<Service> {
        (0..count)
            .map(|index| service(&format!("s{index}"), "/srv"))
            .collect()
    }

    /// Results keep the service order, although the first services finish
    /// last.
    #[test]
    fn keeps_service_order() {
        let services = services(12);
        let refs: Vec<&Service> = services.iter().collect();
        let rows = collect_with(
            &refs,
            MAX_PARALLEL,
            &|service| {
                let code = service.code.clone().unwrap();
                let index: u64 = code.trim_start_matches('s').parse().unwrap();
                thread::sleep(Duration::from_millis((12 - index) * 3));
                Ok(vec![Container {
                    state: code,
                    ..Container::default()
                }])
            },
            &|_, _| {},
        );
        let codes: Vec<_> = rows
            .iter()
            .map(|row| row.result.clone().unwrap()[0].state.clone())
            .collect();
        let expected: Vec<_> = (0..12).map(|index| format!("s{index}")).collect();
        assert_eq!(codes, expected);
        for (row, service) in rows.iter().zip(&refs) {
            assert!(std::ptr::eq(row.service, *service));
        }
    }

    /// The most probes in flight at once. Each probe waits (at most 5 s)
    /// until `expected` are in flight, then a little longer so an extra one
    /// would show up, so the count does not depend on timing.
    fn peak(count: usize, max_parallel: usize, expected: usize) -> usize {
        let services = services(count);
        let refs: Vec<&Service> = services.iter().collect();
        // (in flight, peak, a wait timed out). After one timeout the others
        // stop waiting, so a broken limit fails fast instead of after
        // `count` timeouts in a row.
        let state = Mutex::new((0, 0, false));
        let changed = Condvar::new();
        let rows = collect_with(
            &refs,
            max_parallel,
            &|_| {
                let mut guard = state.lock().unwrap();
                guard.0 += 1;
                guard.1 = guard.1.max(guard.0);
                changed.notify_all();
                let (mut guard, wait) = changed
                    .wait_timeout_while(guard, Duration::from_secs(5), |s| s.1 < expected && !s.2)
                    .unwrap();
                guard.2 |= wait.timed_out();
                drop(guard);
                thread::sleep(Duration::from_millis(20));
                state.lock().unwrap().0 -= 1;
                Ok(Vec::new())
            },
            &|_, _| {},
        );
        assert_eq!(rows.len(), count);
        state.into_inner().unwrap().1
    }

    #[test]
    fn at_most_max_parallel() {
        // (services, max_parallel, expected peak)
        let rows = [
            (20, 8, 8),
            (8, 8, 8),
            (3, 8, 3),
            (5, 2, 2),
            (5, 1, 1),
            (5, 0, 1),
        ];
        for (index, (count, max_parallel, expected)) in rows.into_iter().enumerate() {
            assert_eq!(
                peak(count, max_parallel, expected),
                expected,
                "row {}",
                index + 1
            );
        }
    }

    #[test]
    fn no_services() {
        let rows = collect_with(&[], MAX_PARALLEL, &|_| panic!("no probe"), &|_, _| {});
        assert_eq!(rows, Vec::new());
    }

    /// The public wrapper: real env and logger, the fake runner. Every
    /// service gets a row, whatever happened to the others. Services that
    /// reach docker get the same response, as they may run in any order.
    #[test]
    fn collect_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let missing = dir.path().join("missing");
        let services = [
            service("a", path),
            service("b", "${ISANAGER_TEST_UNSET_VAR}"),
            service("c", path),
            service("d", missing.to_str().unwrap()),
        ];
        let refs: Vec<&Service> = services.iter().collect();
        let runner = FakeRunner::new([
            Response::captured(false, "", "boom\n"),
            Response::captured(false, "", "boom\n"),
        ]);
        let rows = collect(&runner, &refs, None);
        let results: Vec<_> = rows
            .iter()
            .map(|row| row.result.clone().map_err(|err| err.to_string()))
            .collect();
        assert_eq!(
            results,
            vec![
                Err("boom".to_owned()),
                Err("missing env var ISANAGER_TEST_UNSET_VAR".to_owned()),
                Err("boom".to_owned()),
                Err(format!("path not found: {}", missing.display())),
            ]
        );
        let argv: Vec<String> = PS.iter().map(|arg| (*arg).to_owned()).collect();
        let call = (dir.path().to_owned(), argv);
        assert_eq!(runner.calls(), vec![call.clone(), call]);

        let runner = FakeRunner::new([Response::captured(true, "[]", "")]);
        let rows = collect(&runner, &refs[..1], None);
        assert_eq!(
            rows,
            vec![ServiceStatus {
                service: refs[0],
                result: Ok(Vec::new())
            }]
        );
    }
}

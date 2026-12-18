//! `logs`, with `-f` to follow (Part 9).
//!
//! Mirrors `logs` in the Python `manager.py`: `docker compose logs` runs in
//! the single resolved service through [`crate::runner::attach`] (Part 7b),
//! so docker writes straight to the terminal. Ctrl+C while attached is a
//! success (`docs/decisions.md` D24). Unlike `up` and friends there is no summary
//! line (D10 covers only those): docker's own output is the result.

use std::path::Path;

use log::Level;

use crate::config::Service;
use crate::runner::{self, Runner};
use crate::validate::ValidationError;

const LOGS: &[&str] = &["docker", "compose", "logs"];
const LOGS_FOLLOW: &[&str] = &["docker", "compose", "logs", "-f"];

/// Runs `docker compose logs` (with `-f` when `follow`) attached to the
/// terminal in the first of `services`, logs as Python does and reports
/// whether it succeeded. Validation guarantees exactly one service (Part 4
/// rule 2); with none, rule 2's message is logged at error, nothing runs and
/// the result is a failure.
pub fn run(
    runner: &dyn Runner,
    services: &[&Service],
    base_dir: Option<&Path>,
    follow: bool,
) -> bool {
    run_with(
        services,
        follow,
        &mut |path, argv| runner::attach(runner, path, base_dir, argv),
        &mut |level, message| log::log!(level, "{message}"),
    )
}

/// The logic of [`run`], with the docker call and the log sink injected.
/// `attach` runs an argv in a service path and reports whether it succeeded.
fn run_with(
    services: &[&Service],
    follow: bool,
    attach: &mut dyn FnMut(&str, &[&str]) -> bool,
    log: &mut dyn FnMut(Level, &str),
) -> bool {
    log(Level::Info, "logs started");
    if services.is_empty() {
        // Unreachable after validation, but never fail silently.
        log(
            Level::Error,
            &ValidationError::LogsSingleService.to_string(),
        );
    }
    let ok = services.first().is_some_and(|service| {
        let name = service.display_name();
        // Validation guarantees a path. Without one `attach` fails with
        // `path not found`.
        let path = service.path.as_deref().unwrap_or_default();
        log(Level::Debug, &format!("[{name}] running command"));
        let ok = attach(path, if follow { LOGS_FOLLOW } else { LOGS });
        if ok {
            log(Level::Debug, &format!("[{name}] command run successfully"));
        } else {
            log(Level::Debug, &format!("[{name}] command failed"));
        }
        ok
    });
    log(Level::Info, "logs completed");
    ok
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::runner::fake::{FakeRunner, Response};

    type Logged = Vec<(Level, String)>;
    type Calls = Vec<(String, Vec<String>)>;

    /// A service with path `/srv/<code>`.
    fn service(code: &str, name: Option<&str>) -> Service {
        Service {
            code: Some(code.to_owned()),
            path: Some(format!("/srv/{code}")),
            name: name.map(str::to_owned),
            group: None,
            priority: None,
            build: false,
        }
    }

    fn call(path: &str, argv: &[&str]) -> (String, Vec<String>) {
        let argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
        (path.to_owned(), argv)
    }

    /// Runs `run_with` where `attach` returns `result`. Returns the result,
    /// every `(path, argv)` and everything logged.
    fn drive(services: &[Service], follow: bool, result: bool) -> (bool, Calls, Logged) {
        let refs: Vec<&Service> = services.iter().collect();
        let mut calls = Vec::new();
        let mut logged = Vec::new();
        let ok = run_with(
            &refs,
            follow,
            &mut |path, argv| {
                calls.push(call(path, argv));
                result
            },
            &mut |level, message| logged.push((level, message.to_owned())),
        );
        (ok, calls, logged)
    }

    /// The exact docker invocation, with and without `-f`, in the service
    /// path.
    #[test]
    fn argv() {
        let rows: &[(bool, &[&str])] = &[(false, LOGS), (true, LOGS_FOLLOW)];
        for (index, (follow, argv)) in rows.iter().enumerate() {
            let (ok, calls, _) = drive(&[service("a", None)], *follow, true);
            assert_eq!(calls, vec![call("/srv/a", argv)], "row {}", index + 1);
            assert!(ok, "row {}", index + 1);
        }
    }

    /// The result is attach's, and Python's info and debug lines come in
    /// order. The name falls back to `code`.
    #[test]
    fn result_and_logging() {
        let info = |m: &str| (Level::Info, m.to_owned());
        let debug = |m: &str| (Level::Debug, m.to_owned());
        let rows: Vec<(Service, bool, Logged)> = vec![
            (
                service("a", Some("Alpha")),
                true,
                vec![
                    info("logs started"),
                    debug("[Alpha] running command"),
                    debug("[Alpha] command run successfully"),
                    info("logs completed"),
                ],
            ),
            (
                service("b", None),
                false,
                vec![
                    info("logs started"),
                    debug("[b] running command"),
                    debug("[b] command failed"),
                    info("logs completed"),
                ],
            ),
        ];
        for (index, (service, result, expected)) in rows.into_iter().enumerate() {
            let (ok, _, logged) = drive(&[service], false, result);
            assert_eq!(ok, result, "row {}", index + 1);
            assert_eq!(logged, expected, "row {}", index + 1);
        }
    }

    /// Like Python's `get_targets()[0]`, only the first service runs.
    #[test]
    fn only_first_service() {
        let services = [service("a", None), service("b", None)];
        let (ok, calls, _) = drive(&services, true, true);
        assert!(ok);
        assert_eq!(calls, vec![call("/srv/a", LOGS_FOLLOW)]);
    }

    /// Validation makes this impossible, but it must not panic or fail
    /// silently: nothing runs, rule 2's message is logged at error and the
    /// result is a failure.
    #[test]
    fn no_service() {
        let (ok, calls, logged) = drive(&[], false, true);
        assert!(!ok);
        assert_eq!(calls, Calls::new());
        assert_eq!(
            logged,
            vec![
                (Level::Info, "logs started".to_owned()),
                (
                    Level::Error,
                    "Logs only works with a single service".to_owned()
                ),
                (Level::Info, "logs completed".to_owned()),
            ]
        );
    }

    /// The public wrapper goes through `runner::attach` and the real logger
    /// (none installed in unit tests).
    #[test]
    fn run_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = service("a", None);
        a.path = Some(dir.path().to_str().unwrap().to_owned());
        let rows = [
            (Response::ok(&[]), false, LOGS, true),
            (Response::failed(&[]), true, LOGS_FOLLOW, false),
            (
                Response::spawn_error(io::ErrorKind::NotFound),
                false,
                LOGS,
                false,
            ),
        ];
        for (index, (response, follow, argv, expected)) in rows.into_iter().enumerate() {
            let runner = FakeRunner::new([response]);
            assert_eq!(
                run(&runner, &[&a], None, follow),
                expected,
                "row {}",
                index + 1
            );
            let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
            assert_eq!(
                runner.calls(),
                vec![(dir.path().to_owned(), argv)],
                "row {}",
                index + 1
            );
        }
    }
}

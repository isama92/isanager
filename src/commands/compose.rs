//! `up`, `down`, `recreate` and `update` (Part 8).
//!
//! Mirrors the functions of the same name in the Python `manager.py`: each
//! resolved service runs in turn through [`crate::runner::execute`], and a
//! failing service never stops the loop (`docs/decisions.md` D7). Unlike Python,
//! `update` recreates only after a successful pull (D8), prunes images once
//! per run instead of once per service (D9), and every run ends with a
//! summary line on stdout (D10). A service with `build: true` is also
//! rebuilt from fresh base images by `update` (D35).

use std::io::Write;
use std::path::Path;

use log::Level;

use crate::cli::Command;
use crate::config::Service;
use crate::runner::{self, Runner};

/// The commands that run docker compose on each service in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeCommand {
    Up,
    Down,
    Update,
    Recreate,
}

impl ComposeCommand {
    /// The compose command for `command`, or `None` for `logs`, `status` and
    /// `self-update`.
    #[must_use]
    pub fn from_command(command: Command) -> Option<Self> {
        match command {
            Command::Up => Some(Self::Up),
            Command::Down => Some(Self::Down),
            Command::Update => Some(Self::Update),
            Command::Recreate => Some(Self::Recreate),
            Command::Logs
            | Command::Status
            | Command::SelfUpdate
            | Command::CheckDisabled
            | Command::Suspend
            | Command::Resume => None,
        }
    }

    /// The name as typed on the command line, used in the log lines.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Update => "update",
            Self::Recreate => "recreate",
        }
    }
}

const UP: &[&str] = &["docker", "compose", "up", "-d"];
const DOWN: &[&str] = &["docker", "compose", "down"];
const RECREATE: &[&str] = &["docker", "compose", "up", "-d", "--force-recreate"];
const PULL: &[&str] = &["docker", "compose", "pull"];
const BUILD: &[&str] = &["docker", "compose", "build", "--pull", "--no-cache"];
const PRUNE: &[&str] = &["docker", "image", "prune", "-f"];

/// What happened in one run: the services by display name, in run order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub ok: Vec<String>,
    pub failed: Vec<String>,
    /// Positions of the failed services in the list that was run, in run
    /// order, so callers can map them back to their codes (`resume`, D34).
    pub failed_indices: Vec<usize>,
    /// The final `docker image prune -f` of `update` ran and failed (D9).
    pub prune_failed: bool,
}

impl Outcome {
    /// True when every service and the final prune (if any) succeeded. A
    /// false result exits 1 (D11).
    #[must_use]
    pub fn success(&self) -> bool {
        self.failed.is_empty() && !self.prune_failed
    }

    /// The end of run line (D10): `1 ok`, or `3 ok, 2 failed: foo, bar`.
    /// A failed prune is logged on its own and is not part of it.
    #[must_use]
    pub fn summary(&self) -> String {
        let ok = format!("{} ok", self.ok.len());
        if self.failed.is_empty() {
            ok
        } else {
            format!(
                "{ok}, {} failed: {}",
                self.failed.len(),
                self.failed.join(", ")
            )
        }
    }
}

/// Runs `command` on `services` in order with `runner`, logs as Python does,
/// writes the summary line to `out` and reports whether everything
/// succeeded. A failed write (e.g. a closed pipe) is ignored.
pub fn run(
    runner: &dyn Runner,
    command: ComposeCommand,
    services: &[&Service],
    base_dir: Option<&Path>,
    out: &mut dyn Write,
) -> bool {
    run_outcome(runner, command, services, base_dir, out).success()
}

/// Like [`run`], but returns the whole [`Outcome`] (which services failed).
pub fn run_outcome(
    runner: &dyn Runner,
    command: ComposeCommand,
    services: &[&Service],
    base_dir: Option<&Path>,
    out: &mut dyn Write,
) -> Outcome {
    let outcome = run_with(
        command,
        services,
        &mut |path, argv| runner::execute(runner, path, base_dir, argv),
        &mut |level, message| log::log!(level, "{message}"),
    );
    let _ = writeln!(out, "{}", outcome.summary());
    outcome
}

/// The logic of [`run`], with the docker call and the log sink injected.
/// `exec` runs an argv in a service path and reports whether it succeeded.
fn run_with(
    command: ComposeCommand,
    services: &[&Service],
    exec: &mut dyn FnMut(&str, &[&str]) -> bool,
    log: &mut dyn FnMut(Level, &str),
) -> Outcome {
    log(Level::Info, &format!("{} started", command.name()));
    let mut outcome = Outcome::default();
    // The path of the last service recreated by `update`: prune runs there
    // once at the end, and only if there is one (D9).
    let mut last_recreated: Option<&str> = None;
    for (index, service) in services.iter().enumerate() {
        let name = service.display_name();
        // Validation guarantees a path. Without one `execute` fails the
        // service with `path not found`.
        let path = service.path.as_deref().unwrap_or_default();
        log(Level::Debug, &format!("[{name}] running command"));
        let ok = match command {
            ComposeCommand::Up => exec(path, UP),
            ComposeCommand::Down => exec(path, DOWN),
            ComposeCommand::Recreate => exec(path, RECREATE),
            // Never recreate with a stale image (D8). A locally built image
            // is rebuilt first, so the stack is recreated once (D35).
            ComposeCommand::Update => {
                let recreated = exec(path, PULL)
                    && (!service.build || exec(path, BUILD))
                    && exec(path, RECREATE);
                if recreated {
                    last_recreated = Some(path);
                }
                recreated
            }
        };
        if ok {
            log(Level::Debug, &format!("[{name}] command run successfully"));
            outcome.ok.push(name.to_owned());
        } else {
            log(Level::Debug, &format!("[{name}] command failed"));
            outcome.failed.push(name.to_owned());
            outcome.failed_indices.push(index);
        }
    }
    if let Some(path) = last_recreated
        && !exec(path, PRUNE)
    {
        log(Level::Error, &format!("{} failed", PRUNE.join(" ")));
        outcome.prune_failed = true;
    }
    log(Level::Info, &format!("{} completed", command.name()));
    outcome
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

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

    fn services(codes: &[&str]) -> Vec<Service> {
        codes.iter().map(|code| service(code, Some(code))).collect()
    }

    fn call(path: &str, argv: &[&str]) -> (String, Vec<String>) {
        let argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
        (path.to_owned(), argv)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// Runs `run_with` where the n-th `exec` call returns `results[n]`
    /// (true once they run out). Returns the outcome, every `(path, argv)`
    /// and everything logged.
    fn drive(
        command: ComposeCommand,
        services: &[Service],
        results: &[bool],
    ) -> (Outcome, Calls, Logged) {
        let refs: Vec<&Service> = services.iter().collect();
        let mut results: VecDeque<bool> = results.iter().copied().collect();
        let mut calls = Vec::new();
        let mut logged = Vec::new();
        let outcome = run_with(
            command,
            &refs,
            &mut |path, argv| {
                calls.push(call(path, argv));
                results.pop_front().unwrap_or(true)
            },
            &mut |level, message| logged.push((level, message.to_owned())),
        );
        (outcome, calls, logged)
    }

    /// One service, every command succeeds: the exact docker invocations.
    #[test]
    fn argv_per_command() {
        let rows: &[(ComposeCommand, &[&[&str]])] = &[
            (ComposeCommand::Up, &[UP]),
            (ComposeCommand::Down, &[DOWN]),
            (ComposeCommand::Recreate, &[RECREATE]),
            // Prune runs once, after the services (D9).
            (ComposeCommand::Update, &[PULL, RECREATE, PRUNE]),
        ];
        for (index, (command, argvs)) in rows.iter().enumerate() {
            let (outcome, calls, _) = drive(*command, &services(&["a"]), &[]);
            let expected: Calls = argvs.iter().map(|argv| call("/srv/a", argv)).collect();
            assert_eq!(calls, expected, "row {}", index + 1);
            assert_eq!(outcome.ok, names(&["a"]), "row {}", index + 1);
            assert!(outcome.success(), "row {}", index + 1);
        }
    }

    /// A failing service does not stop the loop (D7). Services are listed
    /// by display name: `name`, or `code` when `name` is missing.
    #[test]
    fn continues_after_failure() {
        let services = vec![
            service("a", Some("Alpha")),
            service("b", None),
            service("c", Some("Gamma")),
        ];
        let rows: &[(ComposeCommand, &[&str])] = &[
            (ComposeCommand::Up, UP),
            (ComposeCommand::Down, DOWN),
            (ComposeCommand::Recreate, RECREATE),
        ];
        for (index, (command, argv)) in rows.iter().enumerate() {
            let (outcome, calls, _) = drive(*command, &services, &[true, false, true]);
            let expected = vec![
                call("/srv/a", argv),
                call("/srv/b", argv),
                call("/srv/c", argv),
            ];
            assert_eq!(calls, expected, "row {}", index + 1);
            assert_eq!(outcome.ok, names(&["Alpha", "Gamma"]), "row {}", index + 1);
            assert_eq!(outcome.failed, names(&["b"]), "row {}", index + 1);
            assert_eq!(outcome.failed_indices, [1], "row {}", index + 1);
            assert!(!outcome.prune_failed, "row {}", index + 1);
            assert!(!outcome.success(), "row {}", index + 1);
        }
    }

    /// `update`: recreate only after a successful pull (D8), prune once at
    /// the end and only if something was recreated, in the last recreated
    /// service's path (D9).
    #[test]
    fn update_sequencing() {
        struct Row {
            codes: &'static [&'static str],
            results: &'static [bool],
            calls: Vec<(String, Vec<String>)>,
            ok: &'static [&'static str],
            failed: &'static [&'static str],
            prune_failed: bool,
        }
        let rows = [
            // Pull fails: no recreate, nothing recreated, no prune.
            Row {
                codes: &["a"],
                results: &[false],
                calls: vec![call("/srv/a", PULL)],
                ok: &[],
                failed: &["a"],
                prune_failed: false,
            },
            // Recreate fails: nothing recreated, no prune.
            Row {
                codes: &["a"],
                results: &[true, false],
                calls: vec![call("/srv/a", PULL), call("/srv/a", RECREATE)],
                ok: &[],
                failed: &["a"],
                prune_failed: false,
            },
            // a recreated, b pull fails, c recreated, d recreate fails:
            // one prune, in c's path.
            Row {
                codes: &["a", "b", "c", "d"],
                results: &[true, true, false, true, true, true, false, true],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/a", RECREATE),
                    call("/srv/b", PULL),
                    call("/srv/c", PULL),
                    call("/srv/c", RECREATE),
                    call("/srv/d", PULL),
                    call("/srv/d", RECREATE),
                    call("/srv/c", PRUNE),
                ],
                ok: &["a", "c"],
                failed: &["b", "d"],
                prune_failed: false,
            },
            // Prune fails: the services still count as ok.
            Row {
                codes: &["a", "b"],
                results: &[true, true, true, true, false],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/a", RECREATE),
                    call("/srv/b", PULL),
                    call("/srv/b", RECREATE),
                    call("/srv/b", PRUNE),
                ],
                ok: &["a", "b"],
                failed: &[],
                prune_failed: true,
            },
        ];
        for (index, row) in rows.iter().enumerate() {
            let (outcome, calls, logged) =
                drive(ComposeCommand::Update, &services(row.codes), row.results);
            assert_eq!(calls, row.calls, "row {}", index + 1);
            assert_eq!(outcome.ok, names(row.ok), "row {}", index + 1);
            assert_eq!(outcome.failed, names(row.failed), "row {}", index + 1);
            assert_eq!(outcome.prune_failed, row.prune_failed, "row {}", index + 1);
            let prune_error = (Level::Error, "docker image prune -f failed".to_owned());
            assert_eq!(
                logged.contains(&prune_error),
                row.prune_failed,
                "row {}",
                index + 1
            );
            assert_eq!(
                outcome.success(),
                row.failed.is_empty() && !row.prune_failed,
                "row {}",
                index + 1
            );
        }
    }

    /// D35: `update` on a `build: true` service builds from fresh base
    /// images between the pull and the recreate. A failed build fails the
    /// service and skips its recreate. Other commands never build.
    #[test]
    fn update_builds_flagged_services() {
        struct Row {
            command: ComposeCommand,
            results: &'static [bool],
            calls: Vec<(String, Vec<String>)>,
            ok: &'static [&'static str],
            failed: &'static [&'static str],
        }
        let mut built = service("b", Some("b"));
        built.build = true;
        let services = vec![service("a", Some("a")), built];
        let rows = [
            // Every step succeeds: one recreate per service, prune in b's path.
            Row {
                command: ComposeCommand::Update,
                results: &[],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/a", RECREATE),
                    call("/srv/b", PULL),
                    call("/srv/b", BUILD),
                    call("/srv/b", RECREATE),
                    call("/srv/b", PRUNE),
                ],
                ok: &["a", "b"],
                failed: &[],
            },
            // b's build fails: no recreate, prune in a's path.
            Row {
                command: ComposeCommand::Update,
                results: &[true, true, true, false],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/a", RECREATE),
                    call("/srv/b", PULL),
                    call("/srv/b", BUILD),
                    call("/srv/a", PRUNE),
                ],
                ok: &["a"],
                failed: &["b"],
            },
            // b's pull fails: no build, no recreate.
            Row {
                command: ComposeCommand::Update,
                results: &[true, true, false],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/a", RECREATE),
                    call("/srv/b", PULL),
                    call("/srv/a", PRUNE),
                ],
                ok: &["a"],
                failed: &["b"],
            },
            // b's recreate fails after a successful build.
            Row {
                command: ComposeCommand::Update,
                results: &[false, true, true, false],
                calls: vec![
                    call("/srv/a", PULL),
                    call("/srv/b", PULL),
                    call("/srv/b", BUILD),
                    call("/srv/b", RECREATE),
                ],
                ok: &[],
                failed: &["a", "b"],
            },
            // `recreate` does not build.
            Row {
                command: ComposeCommand::Recreate,
                results: &[],
                calls: vec![call("/srv/a", RECREATE), call("/srv/b", RECREATE)],
                ok: &["a", "b"],
                failed: &[],
            },
            Row {
                command: ComposeCommand::Up,
                results: &[],
                calls: vec![call("/srv/a", UP), call("/srv/b", UP)],
                ok: &["a", "b"],
                failed: &[],
            },
        ];
        for (index, row) in rows.iter().enumerate() {
            let (outcome, calls, _) = drive(row.command, &services, row.results);
            assert_eq!(calls, row.calls, "row {}", index + 1);
            assert_eq!(outcome.ok, names(row.ok), "row {}", index + 1);
            assert_eq!(outcome.failed, names(row.failed), "row {}", index + 1);
        }
    }

    /// Python's info and debug lines, in order.
    #[test]
    fn logging_sequence() {
        let info = |m: &str| (Level::Info, m.to_owned());
        let debug = |m: &str| (Level::Debug, m.to_owned());
        let rows: Vec<(ComposeCommand, &[bool], Logged)> = vec![
            (
                ComposeCommand::Up,
                &[true, false],
                vec![
                    info("up started"),
                    debug("[a] running command"),
                    debug("[a] command run successfully"),
                    debug("[b] running command"),
                    debug("[b] command failed"),
                    info("up completed"),
                ],
            ),
            (
                ComposeCommand::Down,
                &[],
                vec![
                    info("down started"),
                    debug("[a] running command"),
                    debug("[a] command run successfully"),
                    debug("[b] running command"),
                    debug("[b] command run successfully"),
                    info("down completed"),
                ],
            ),
            (
                ComposeCommand::Recreate,
                &[false, false],
                vec![
                    info("recreate started"),
                    debug("[a] running command"),
                    debug("[a] command failed"),
                    debug("[b] running command"),
                    debug("[b] command failed"),
                    info("recreate completed"),
                ],
            ),
            (
                ComposeCommand::Update,
                &[false, true, true, false],
                vec![
                    info("update started"),
                    debug("[a] running command"),
                    debug("[a] command failed"),
                    debug("[b] running command"),
                    debug("[b] command run successfully"),
                    (Level::Error, "docker image prune -f failed".to_owned()),
                    info("update completed"),
                ],
            ),
        ];
        for (index, (command, results, expected)) in rows.iter().enumerate() {
            let (_, _, logged) = drive(*command, &services(&["a", "b"]), results);
            assert_eq!(&logged, expected, "row {}", index + 1);
        }
    }

    #[test]
    fn summary() {
        let rows: &[(&[&str], &[&str], &str)] = &[
            (&["a"], &[], "1 ok"),
            (&["a", "b"], &[], "2 ok"),
            (
                &["a", "b", "c"],
                &["foo", "bar"],
                "3 ok, 2 failed: foo, bar",
            ),
            (&[], &["a"], "0 ok, 1 failed: a"),
        ];
        for (index, (ok, failed, expected)) in rows.iter().enumerate() {
            let outcome = Outcome {
                ok: names(ok),
                failed: names(failed),
                prune_failed: false,
                ..Outcome::default()
            };
            assert_eq!(outcome.summary(), *expected, "row {}", index + 1);
        }
        // A failed prune is logged, not summarised.
        let outcome = Outcome {
            ok: names(&["a"]),
            failed: vec![],
            prune_failed: true,
            ..Outcome::default()
        };
        assert_eq!(outcome.summary(), "1 ok");
    }

    #[test]
    fn from_command() {
        let rows = [
            (Command::Up, Some(ComposeCommand::Up), "up"),
            (Command::Down, Some(ComposeCommand::Down), "down"),
            (Command::Update, Some(ComposeCommand::Update), "update"),
            (
                Command::Recreate,
                Some(ComposeCommand::Recreate),
                "recreate",
            ),
            (Command::Logs, None, ""),
            (Command::Status, None, ""),
        ];
        for (index, (command, expected, name)) in rows.iter().enumerate() {
            let compose = ComposeCommand::from_command(*command);
            assert_eq!(compose, *expected, "row {}", index + 1);
            assert_eq!(compose.map_or("", ComposeCommand::name), *name);
        }
    }

    /// The public wrapper goes through `runner::execute` and the real logger
    /// (none installed in unit tests): checks the runner calls, the result
    /// and the summary line.
    #[test]
    fn run_wrapper() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let mut a = service("a", None);
        a.path = Some(one.path().to_str().unwrap().to_owned());
        let mut b = service("b", Some("Bravo"));
        b.path = Some(two.path().to_str().unwrap().to_owned());
        let runner = FakeRunner::new([Response::ok(&[]), Response::failed(&["boom"])]);
        let mut out = Vec::new();
        let ok = run(&runner, ComposeCommand::Up, &[&a, &b], None, &mut out);
        assert!(!ok);
        assert_eq!(String::from_utf8(out).unwrap(), "1 ok, 1 failed: Bravo\n");
        let argv: Vec<String> = UP.iter().map(|arg| (*arg).to_owned()).collect();
        assert_eq!(
            runner.calls(),
            vec![
                (one.path().to_owned(), argv.clone()),
                (two.path().to_owned(), argv)
            ]
        );

        let runner = FakeRunner::new([]);
        let mut out = Vec::new();
        assert!(run(&runner, ComposeCommand::Down, &[&a], None, &mut out));
        assert_eq!(String::from_utf8(out).unwrap(), "1 ok\n");
    }
}

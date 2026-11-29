//! `check-disabled`: whether services with `disabled: true` still run
//! (`docs/decisions.md` D33).
//!
//! Every other command ignores disabled services (D32), so a service that
//! was disabled while running keeps running unnoticed. This runs the same
//! collection and table as `status` on the disabled services only, then one
//! line that says which of them still run.

use std::io::Write;
use std::path::Path;

use log::Level;

use super::status::collect::{self, ServiceStatus};
use super::status::summary::{self, State};
use super::status::{self, table};
use crate::config::Service;
use crate::runner::Runner;

/// Shows the state of the `disabled` services on `out` and reports whether
/// none of them runs and every state could be read. A table that cannot be
/// written is handled like `status` (D27).
pub fn run(
    runner: &dyn Runner,
    disabled: &[&Service],
    base_dir: Option<&Path>,
    out: &mut dyn Write,
    color: bool,
) -> bool {
    run_with(
        disabled,
        |services| collect::collect(runner, services, base_dir),
        out,
        color,
        &mut |level, message| log::log!(level, "{message}"),
    )
}

/// The logic of [`run`], with the collection and the log sink injected.
fn run_with<'a, C>(
    disabled: &[&'a Service],
    collect: C,
    out: &mut dyn Write,
    color: bool,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    C: FnOnce(&[&'a Service]) -> Vec<ServiceStatus<'a>>,
{
    if disabled.is_empty() {
        return status::write_table(out, "no disabled services", log);
    }
    let rows = collect(disabled);
    let (line, clean) = summary_line(&rows);
    let text = format!("{}\n{line}", table::render(&rows, color));
    status::write_table(out, &text, log) && clean
}

/// The line under the table, and whether it is all clear: no disabled
/// service runs (`up` or `restarting`, the `status` rules) and every state
/// could be read.
#[must_use]
pub fn summary_line(rows: &[ServiceStatus]) -> (String, bool) {
    let names = |pick: &dyn Fn(&ServiceStatus) -> bool| -> Vec<&str> {
        rows.iter()
            .filter(|row| pick(row))
            .map(|row| row.service.display_name())
            .collect()
    };
    let running = names(&|row| {
        row.result
            .as_ref()
            .is_ok_and(|containers| summary::summarize(containers).state != State::Down)
    });
    let unchecked = names(&|row| row.result.is_err());
    let line = match running.len() {
        0 => "no disabled service is running".to_owned(),
        1 => format!("1 disabled service is running: {}", running.join(", ")),
        count => format!(
            "{count} disabled services are running: {}",
            running.join(", ")
        ),
    };
    let line = if unchecked.is_empty() {
        line
    } else {
        format!(
            "{line}, {} could not be checked: {}",
            unchecked.len(),
            unchecked.join(", ")
        )
    };
    (line, running.is_empty() && unchecked.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::status::collect::StatusError;
    use crate::commands::status::ps::Container;
    use std::path::PathBuf;

    fn service(name: &str) -> Service {
        Service {
            code: Some(name.to_lowercase()),
            name: Some(name.to_owned()),
            path: Some("/nonexistent/isanager-test".to_owned()),
            ..Service::default()
        }
    }

    fn container(state: &str) -> Container {
        Container {
            state: state.to_owned(),
            ..Container::default()
        }
    }

    fn row(service: &Service, result: Result<Vec<Container>, StatusError>) -> ServiceStatus<'_> {
        ServiceStatus { service, result }
    }

    #[test]
    fn summary_lines() {
        let (a, b, c) = (service("Alpha"), service("Bravo"), service("Charlie"));
        let not_found = || Err(StatusError::PathNotFound(PathBuf::from("/x")));
        let cases: Vec<(Vec<ServiceStatus>, &str, bool)> = vec![
            (
                vec![row(&a, Ok(vec![])), row(&b, Ok(vec![container("exited")]))],
                "no disabled service is running",
                true,
            ),
            (
                vec![row(&a, Ok(vec![container("running")])), row(&b, Ok(vec![]))],
                "1 disabled service is running: Alpha",
                false,
            ),
            (
                vec![
                    row(&a, Ok(vec![container("running")])),
                    row(&b, Ok(vec![container("restarting")])),
                    row(&c, Ok(vec![container("exited")])),
                ],
                "2 disabled services are running: Alpha, Bravo",
                false,
            ),
            (
                vec![row(&a, Ok(vec![])), row(&b, not_found())],
                "no disabled service is running, 1 could not be checked: Bravo",
                false,
            ),
            (
                vec![
                    row(&a, Ok(vec![container("running")])),
                    row(&b, not_found()),
                    row(&c, not_found()),
                ],
                "1 disabled service is running: Alpha, 2 could not be checked: Bravo, Charlie",
                false,
            ),
        ];
        for (index, (rows, line, clean)) in cases.iter().enumerate() {
            assert_eq!(
                summary_line(rows),
                ((*line).to_owned(), *clean),
                "row {}",
                index + 1
            );
        }
    }

    /// Runs `run_with` on `services`, each answering `result`, and returns
    /// the result, the output and what was logged.
    fn run_rows(
        services: &[&Service],
        result: fn() -> Result<Vec<Container>, StatusError>,
    ) -> (bool, String, Vec<(Level, String)>) {
        let mut out = Vec::new();
        let mut logged = Vec::new();
        let ok = run_with(
            services,
            |services| services.iter().map(|s| row(s, result())).collect(),
            &mut out,
            false,
            &mut |level, message| logged.push((level, message.to_owned())),
        );
        (ok, String::from_utf8(out).unwrap(), logged)
    }

    #[test]
    fn no_disabled_services() {
        let (ok, out, logged) = run_rows(&[], || Ok(vec![]));
        assert!(ok);
        assert_eq!(out, "no disabled services\n");
        assert_eq!(logged.len(), 0, "{logged:?}");
    }

    #[test]
    fn running_service_fails_the_check() {
        let a = service("Alpha");
        let (ok, out, _) = run_rows(&[&a], || Ok(vec![container("running")]));
        assert!(!ok);
        assert!(out.starts_with("NAME"), "{out}");
        assert!(out.contains("Alpha"), "{out}");
        assert!(
            out.ends_with("\n1 disabled service is running: Alpha\n"),
            "{out}"
        );
    }

    #[test]
    fn stopped_services_pass_the_check() {
        let (a, b) = (service("Alpha"), service("Bravo"));
        let (ok, out, _) = run_rows(&[&a, &b], || Ok(vec![]));
        assert!(ok);
        assert!(out.ends_with("\nno disabled service is running\n"), "{out}");
    }

    /// The public wrapper goes through the real collection with a fake
    /// runner: a disabled service whose folder is missing is an error row.
    #[test]
    fn run_wrapper() {
        let a = service("Alpha");
        let runner = crate::runner::fake::FakeRunner::new([]);
        let mut out = Vec::new();
        assert!(!run(&runner, &[&a], None, &mut out, false));
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("path not found: /nonexistent/isanager-test"),
            "{out}"
        );
        assert!(out.ends_with("1 could not be checked: Alpha\n"), "{out}");
    }
}

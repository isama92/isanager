//! `status` (Part 10).
//!
//! Mirrors `status`, `service_status` and the `status.py` module of the
//! Python reference, built up in steps:
//!
//! - 10a [`collect`]: one `docker compose ps` per service, in parallel, kept
//!   in target order, every failure turned into an error row.
//! - 10b [`ps`]: parsing the ps JSON into containers.
//! - 10c [`summary`]: summarising the containers of a service.
//! - 10d [`table`] and [`run`]: rendering the table and writing it to
//!   stdout, coloured only on a terminal without `NO_COLOR`.

pub mod collect;
pub mod ps;
pub mod summary;
pub mod table;

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;

use log::Level;

use crate::config::Service;
use crate::runner::Runner;
use collect::ServiceStatus;

/// Whether the table is coloured: stdout is a terminal and `NO_COLOR` is
/// unset or empty.
///
/// Python checks `not os.getenv("NO_COLOR")`, so an empty value still
/// allows colour, while a value that is not UTF-8 is non empty there too.
#[must_use]
pub fn use_color(is_terminal: bool, no_color: Option<&OsStr>) -> bool {
    is_terminal && no_color.is_none_or(OsStr::is_empty)
}

/// Runs `status` on `services` with `runner`, logs as Python does and
/// writes the table to `out`. Reports whether every service has a state and
/// the table was written or its reader went away (`docs/decisions.md` D11, D27).
pub fn run(
    runner: &dyn Runner,
    services: &[&Service],
    base_dir: Option<&Path>,
    out: &mut dyn Write,
    color: bool,
) -> bool {
    run_with(
        services,
        |services| collect::collect(runner, services, base_dir),
        out,
        color,
        &mut |level, message| log::log!(level, "{message}"),
    )
}

/// The logic of [`run`], with the collection and the log sink injected.
fn run_with<'a, C>(
    services: &[&'a Service],
    collect: C,
    out: &mut dyn Write,
    color: bool,
    log: &mut dyn FnMut(Level, &str),
) -> bool
where
    C: FnOnce(&[&'a Service]) -> Vec<ServiceStatus<'a>>,
{
    log(Level::Info, "status started");
    let rows = collect(services);
    let every_state = rows.iter().all(|row| row.result.is_ok());
    let written = write_table(out, &table::render(&rows, color), log);
    log(Level::Info, "status completed");
    every_state && written
}

/// Python's `print` and `flush` of the table. A closed pipe (e.g.
/// `isanager status | head -1`) is silent, as in Python. Any other write
/// error is logged and fails the run, where Python crashes
/// (`docs/decisions.md` D27).
pub(crate) fn write_table(
    out: &mut dyn Write,
    table: &str,
    log: &mut dyn FnMut(Level, &str),
) -> bool {
    match writeln!(out, "{table}").and_then(|()| out.flush()) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => true,
        Err(err) => {
            log(
                Level::Error,
                &format!("cannot write the status table: {err}"),
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use super::*;
    use crate::runner::fake::{FakeRunner, Response};
    use collect::StatusError;

    #[test]
    fn colour_switch() {
        let not_utf8 = OsString::from_vec(vec![0xff]);
        let rows = [
            (true, None, true),
            // Python checks truthiness: an empty value still allows colour.
            (true, Some(OsStr::new("")), true),
            (true, Some(OsStr::new("1")), false),
            (true, Some(OsStr::new("0")), false),
            (true, Some(not_utf8.as_os_str()), false),
            (false, None, false),
            (false, Some(OsStr::new("")), false),
            (false, Some(OsStr::new("1")), false),
        ];
        for (index, (tty, no_color, want)) in rows.into_iter().enumerate() {
            assert_eq!(use_color(tty, no_color), want, "row {}", index + 1);
        }
    }

    /// A writer that fails every write or only the flush with `kind`.
    struct Broken {
        kind: io::ErrorKind,
        on_flush: bool,
        written: Vec<u8>,
    }

    impl Write for Broken {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.on_flush {
                self.written.extend_from_slice(buf);
                Ok(buf.len())
            } else {
                Err(self.kind.into())
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            (!self.on_flush)
                .then_some(())
                .ok_or_else(|| self.kind.into())
        }
    }

    fn service(code: &str) -> Service {
        Service {
            code: Some(code.to_owned()),
            path: Some("/srv".to_owned()),
            name: None,
            group: None,
            priority: None,
            build: false,
        }
    }

    type Logged = Vec<(Level, String)>;

    fn info(message: &str) -> (Level, String) {
        (Level::Info, message.to_owned())
    }

    /// Runs [`run_with`] where service `b` has no state when `broken_b`.
    fn run_rows(out: &mut dyn Write, broken_b: bool) -> (bool, Logged) {
        let services = [service("a"), service("b")];
        let refs: Vec<&Service> = services.iter().collect();
        let mut logged = Vec::new();
        let ok = run_with(
            &refs,
            |services| {
                services
                    .iter()
                    .map(|service| ServiceStatus {
                        service,
                        result: if broken_b && service.display_name() == "b" {
                            Err(StatusError::DockerFailed("boom".to_owned()))
                        } else {
                            Ok(Vec::new())
                        },
                    })
                    .collect()
            },
            out,
            false,
            &mut |level, message| logged.push((level, message.to_owned())),
        );
        (ok, logged)
    }

    #[test]
    fn writes_the_table() {
        let started = info("status started");
        let completed = info("status completed");
        let header = "NAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\n";

        let mut out = Vec::new();
        let (ok, logged) = run_rows(&mut out, false);
        assert!(ok);
        assert_eq!(logged, vec![started.clone(), completed.clone()]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{header}a     -      down            0/0\nb     -      down            0/0\n")
        );

        // An error row fails the run, the table is still written.
        let mut out = Vec::new();
        let (ok, logged) = run_rows(&mut out, true);
        assert!(!ok);
        assert_eq!(logged, vec![started, completed]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{header}a     -      down            0/0\nb     -      error   boom\n")
        );
    }

    /// `docs/decisions.md` D27: a closed pipe is silent, any other write error
    /// is logged and fails the run.
    #[test]
    fn write_errors() {
        let started = info("status started");
        let completed = info("status completed");
        for on_flush in [false, true] {
            for broken_b in [false, true] {
                let mut out = Broken {
                    kind: io::ErrorKind::BrokenPipe,
                    on_flush,
                    written: Vec::new(),
                };
                let (ok, logged) = run_rows(&mut out, broken_b);
                assert_eq!(ok, !broken_b, "flush {on_flush}, broken {broken_b}");
                assert_eq!(logged, vec![started.clone(), completed.clone()]);
            }
            let mut out = Broken {
                kind: io::ErrorKind::StorageFull,
                on_flush,
                written: Vec::new(),
            };
            let (ok, logged) = run_rows(&mut out, false);
            assert!(!ok, "flush {on_flush}");
            let error = io::Error::from(io::ErrorKind::StorageFull);
            assert_eq!(
                logged,
                vec![
                    started.clone(),
                    (
                        Level::Error,
                        format!("cannot write the status table: {error}")
                    ),
                    completed.clone(),
                ]
            );
        }
    }

    #[test]
    fn run_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = service("a");
        a.path = Some(dir.path().to_str().unwrap().to_owned());
        let runner = FakeRunner::new([Response::captured(
            true,
            r#"{"State":"running","Status":"Up 2 hours"}"#,
            "",
        )]);
        let mut out = Vec::new();
        assert!(run(&runner, &[&a], None, &mut out, true));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\x1b[1mNAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\x1b[0m\n\
             a     -      \x1b[32mup    \x1b[0m          1/1         2 hours\n"
        );
        assert_eq!(runner.calls().len(), 1);
    }
}

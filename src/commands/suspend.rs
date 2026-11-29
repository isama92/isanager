//! `suspend` and `resume` (`docs/decisions.md` D34).
//!
//! `suspend` saves the codes of the services that run, then stops every
//! service. `resume` starts only the saved services and forgets the list,
//! except the services that failed to start. The list is a plain text file
//! in the state dir, one code per line.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use log::Level;

use super::compose::{self, ComposeCommand};
use super::status::collect::{self, ServiceStatus};
use super::status::summary::{self, State};
use crate::config::Service;
use crate::runner::Runner;
use crate::targets;

/// The saved list, inside the state dir.
pub const SAVED_FILE: &str = "suspended";

/// Splits the collected `rows` into the services that run (`up` or
/// `restarting`, the `status` rules) and the ones whose state could not be
/// read.
#[must_use]
pub fn split_running<'a>(rows: &[ServiceStatus<'a>]) -> (Vec<&'a Service>, Vec<&'a Service>) {
    let mut running = Vec::new();
    let mut unreadable = Vec::new();
    for row in rows {
        match &row.result {
            Ok(containers) if summary::summarize(containers).state != State::Down => {
                running.push(row.service);
            }
            Ok(_) => {}
            Err(_) => unreadable.push(row.service),
        }
    }
    (running, unreadable)
}

/// The `services` named by the saved `codes`, and the codes that match none
/// of them. Like a target (D5, D14), a code matches case insensitively and
/// names every service with that code, each listed once.
#[must_use]
pub fn match_saved<'a>(
    codes: &[String],
    services: &[&'a Service],
) -> (Vec<&'a Service>, Vec<String>) {
    let mut matched: Vec<&Service> = Vec::new();
    let mut skipped = Vec::new();
    for code in codes {
        let target = code.to_lowercase();
        let mut found = false;
        for service in services
            .iter()
            .filter(|service| service.matches(&target, false))
        {
            found = true;
            if !matched.iter().any(|seen| std::ptr::eq(*seen, *service)) {
                matched.push(service);
            }
        }
        if !found {
            skipped.push(code.clone());
        }
    }
    (matched, skipped)
}

/// Reads the saved codes, one per line, blank lines ignored. `None` when
/// there is no saved list.
///
/// # Errors
///
/// Any I/O error other than the file not existing.
pub fn read_saved(path: &Path) -> io::Result<Option<Vec<String>>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(
            content
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Replaces the saved list with `codes`: writes a temp file next to it and
/// renames it over, so the list is never half written. Creates the state dir
/// when needed.
///
/// # Errors
///
/// The I/O error of the step that failed. The temp file is removed.
pub fn write_saved(path: &Path, codes: &[String]) -> io::Result<()> {
    path.parent().map(fs::create_dir_all).transpose()?;
    let temp = path.with_extension("tmp");
    let mut content = codes.join("\n");
    if !content.is_empty() {
        content.push('\n');
    }
    let result = fs::write(&temp, content).and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Deletes the saved list. A list that is already gone is fine.
///
/// # Errors
///
/// Any I/O error other than the file not existing.
pub fn remove_saved(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// `n service` or `n services`.
fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// `suspend`: saves the codes of the running `services` in `state_dir`,
/// then runs `down` on every service in stop order (D30). When nothing runs,
/// nothing is saved or stopped. `log` gets warnings at [`Level::Warn`],
/// which must be shown whatever the level. Reports success.
pub fn suspend(
    runner: &dyn Runner,
    services: &[&Service],
    base_dir: Option<&Path>,
    state_dir: &Path,
    out: &mut dyn Write,
    log: &mut dyn FnMut(Level, &str),
) -> bool {
    let rows = collect::collect(runner, services, base_dir);
    let (running, unreadable) = split_running(&rows);
    for service in &unreadable {
        log(
            Level::Warn,
            &format!(
                "cannot read the state of {}, it is not saved",
                service.display_name()
            ),
        );
    }
    if running.is_empty() {
        log(
            Level::Warn,
            "nothing is running: the saved list is kept and nothing is stopped",
        );
        return unreadable.is_empty();
    }
    let path = state_dir.join(SAVED_FILE);
    let codes: Vec<String> = running.iter().filter_map(|s| s.code.clone()).collect();
    if let Err(err) = write_saved(&path, &codes) {
        log(
            Level::Error,
            &format!("cannot save {}: {err}", path.display()),
        );
        return false;
    }
    let names: Vec<&str> = running.iter().map(|s| s.display_name()).collect();
    let _ = writeln!(
        out,
        "saved {}: {}",
        count(running.len(), "running service"),
        names.join(", ")
    );
    let mut all = services.to_vec();
    targets::order_by_priority(&mut all, true);
    let outcome = compose::run_outcome(runner, ComposeCommand::Down, &all, base_dir, out);
    outcome.success() && unreadable.is_empty()
}

/// `resume`: runs `up` on the services saved by `suspend`, in start order
/// (D30), then deletes the list, or keeps only the services that failed.
/// Saved codes that match no service are skipped with a warning. Reports
/// success.
pub fn resume(
    runner: &dyn Runner,
    services: &[&Service],
    base_dir: Option<&Path>,
    state_dir: &Path,
    out: &mut dyn Write,
    log: &mut dyn FnMut(Level, &str),
) -> bool {
    let path = state_dir.join(SAVED_FILE);
    let codes = match read_saved(&path) {
        Ok(Some(codes)) => codes,
        Ok(None) => {
            let _ = writeln!(out, "nothing to resume");
            return true;
        }
        Err(err) => {
            log(
                Level::Error,
                &format!("cannot read {}: {err}", path.display()),
            );
            return false;
        }
    };
    let (mut matched, skipped) = match_saved(&codes, services);
    for code in &skipped {
        log(
            Level::Warn,
            &format!("{code} from the saved list is not in config.yaml or is disabled, skipped"),
        );
    }
    targets::order_by_priority(&mut matched, false);
    let (success, failed) = if matched.is_empty() {
        let _ = writeln!(out, "nothing to resume");
        (true, Vec::new())
    } else {
        let outcome = compose::run_outcome(runner, ComposeCommand::Up, &matched, base_dir, out);
        let failed: Vec<String> = outcome
            .failed_indices
            .iter()
            .filter_map(|&index| matched.get(index))
            .filter_map(|service| service.code.clone())
            .collect();
        (outcome.success(), failed)
    };
    let saved = if failed.is_empty() {
        remove_saved(&path)
    } else {
        write_saved(&path, &failed)
    };
    if let Err(err) = saved {
        log(
            Level::Error,
            &format!("cannot update {}: {err}", path.display()),
        );
        return false;
    }
    success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::status::collect::StatusError;
    use crate::commands::status::ps::Container;
    use std::path::PathBuf;

    fn service(code: &str) -> Service {
        Service {
            code: Some(code.to_owned()),
            name: Some(code.to_uppercase()),
            ..Service::default()
        }
    }

    fn container(state: &str) -> Container {
        Container {
            state: state.to_owned(),
            ..Container::default()
        }
    }

    fn codes(services: &[&Service]) -> Vec<String> {
        services.iter().filter_map(|s| s.code.clone()).collect()
    }

    #[test]
    fn splits_running_services() {
        let (a, b, c, d) = (service("a"), service("b"), service("c"), service("d"));
        let rows = vec![
            ServiceStatus {
                service: &a,
                result: Ok(vec![container("running")]),
            },
            ServiceStatus {
                service: &b,
                result: Ok(vec![container("exited")]),
            },
            ServiceStatus {
                service: &c,
                result: Ok(vec![container("restarting")]),
            },
            ServiceStatus {
                service: &d,
                result: Err(StatusError::PathNotFound(PathBuf::from("/x"))),
            },
        ];
        let (running, unreadable) = split_running(&rows);
        assert_eq!(codes(&running), ["a", "c"]);
        assert_eq!(codes(&unreadable), ["d"]);
    }

    #[test]
    fn matches_saved_codes() {
        let (a, b) = (service("Alpha"), service("beta"));
        let (d1, d2) = (service("dup"), service("DUP"));
        let services = [&a, &b, &d1, &d2];
        // A code shared by several services names all of them.
        let saved = vec!["dup".to_owned(), "DUP".to_owned()];
        let (matched, skipped) = match_saved(&saved, &services);
        assert_eq!(codes(&matched), ["dup", "DUP"]);
        assert_eq!(skipped.len(), 0, "{skipped:?}");
        let saved: Vec<String> = ["alpha", "BETA", "gone", "alpha"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let (matched, skipped) = match_saved(&saved, &services);
        assert_eq!(codes(&matched), ["Alpha", "beta"]);
        assert_eq!(skipped, ["gone"]);
    }

    #[test]
    fn saved_list_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state").join(SAVED_FILE);
        assert_eq!(read_saved(&path).unwrap(), None);
        let list = vec!["a".to_owned(), "b".to_owned()];
        write_saved(&path, &list).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\n");
        assert!(!path.with_extension("tmp").exists());
        fs::write(&path, "\n a \n\nb\n").unwrap();
        assert_eq!(read_saved(&path).unwrap(), Some(list));
        remove_saved(&path).unwrap();
        assert!(!path.exists());
        remove_saved(&path).unwrap();
        // An empty list is an empty file.
        write_saved(&path, &[]).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn saved_list_errors() {
        let dir = tempfile::tempdir().unwrap();
        // The path is a directory: reading and removing it fail.
        let path = dir.path().join(SAVED_FILE);
        fs::create_dir(&path).unwrap();
        assert!(read_saved(&path).is_err());
        assert!(remove_saved(&path).is_err());
        // The state dir is a file: writing fails and leaves no temp file.
        let blocked = dir.path().join("file");
        fs::write(&blocked, "").unwrap();
        assert!(write_saved(&blocked.join(SAVED_FILE), &["a".to_owned()]).is_err());
        // The target is a non empty directory: the rename fails after the
        // temp file was written, and the temp file is removed.
        fs::write(path.join("x"), "").unwrap();
        assert!(write_saved(&path, &["a".to_owned()]).is_err());
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn counts() {
        assert_eq!(count(1, "running service"), "1 running service");
        assert_eq!(count(2, "running service"), "2 running services");
    }
}

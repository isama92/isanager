//! The entry point: parsing, settings, config, validation, dispatch and exit
//! codes (Part 11).
//!
//! Mirrors `main()` in the Python `main.py`, with the order and exit codes
//! of `docs/decisions.md` D2, D3 and D11. Python's `unknown command` branch has
//! no equivalent: [`Command`] is a closed enum and [`dispatch`] matches it
//! exhaustively.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use crate::cli::{self, Cli, Command};
use crate::commands::compose::{self, ComposeCommand};
use crate::commands::{check_disabled, logs, self_update, status, suspend};
use crate::config::{self, Service};
use crate::runner::Runner;
use crate::runner::system::SystemRunner;
use crate::{logging, settings, targets, validate};

/// Runs the CLI with the given arguments (including the program name).
///
/// Help and version exit 0, parse errors exit 2 (D2). The CLI is parsed
/// before the settings file is read, so help never depends on it (D3).
/// Settings errors, a missing or malformed `config.yaml` (D4) and a command
/// line that fails validation exit 2. Otherwise the command runs on the
/// resolved services and the run exits 0 when it succeeded, 1 when it did
/// not (D11).
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    let cli = match cli::parse(args) {
        Ok(cli) => cli,
        Err(err) => {
            // clap prints help and version to stdout and errors to stderr.
            // A failed write (e.g. a closed pipe) must not turn into a panic.
            let _ = err.print();
            return ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2));
        }
    };
    // Before settings and config: works without a config dir and under sudo
    // (D31).
    if cli.command == Command::SelfUpdate {
        if !cli.targets.is_empty() || cli.group || cli.all || cli.follow {
            let _ = writeln!(io::stderr(), "self-update takes no targets or flags");
            return ExitCode::from(2);
        }
        return exit_code(self_update(&SystemRunner, &mut io::stdout().lock()));
    }
    let settings = match start(|name| std::env::var_os(name)) {
        Ok(settings) => settings,
        Err(err) => {
            // No logger yet: the level is unknown. Write errors are ignored.
            let _ = writeln!(io::stderr(), "{err}");
            return ExitCode::from(2);
        }
    };
    let config_path = &settings.config_file;
    log::debug!("loading {}", config_path.display());
    let config = match config::load(config_path) {
        Ok(config) => config,
        Err(err) => {
            log::error!("{err}");
            return ExitCode::from(2);
        }
    };
    log::debug!("{} loaded", config_path.display());
    for service in &config.disabled {
        log::debug!("ignoring disabled service {}", service.display_name());
    }
    // Before validation: it looks only at the disabled services, so a config
    // where every service is disabled is fine (D33).
    if cli.command == Command::CheckDisabled {
        if !cli.targets.is_empty() || cli.group || cli.all || cli.follow {
            log::error!("check-disabled takes no targets or flags");
            return ExitCode::from(2);
        }
        let disabled: Vec<&Service> = config.disabled.iter().collect();
        let stdout = io::stdout();
        let color = status::use_color(
            stdout.is_terminal(),
            std::env::var_os("NO_COLOR").as_deref(),
        );
        return exit_code(check_disabled::run(
            &SystemRunner,
            &disabled,
            settings.base_dir.as_deref(),
            &mut stdout.lock(),
            color,
        ));
    }
    // Before validation: they take no targets (D34).
    if matches!(cli.command, Command::Suspend | Command::Resume) {
        return suspend_or_resume(&cli, &config, settings.base_dir.as_deref());
    }
    if let Err(err) = validate::validate(&cli, &config) {
        log::error!("{err}");
        return ExitCode::from(2);
    }
    log::debug!("arguments loaded");
    let mut services = targets::resolve(&cli, &config);
    if order_for_command(cli.command, &mut services) && services.len() > 1 {
        let names: Vec<&str> = services.iter().map(|s| s.display_name()).collect();
        log::debug!("run order: {}", names.join(", "));
    }
    let stdout = io::stdout();
    let color = status::use_color(
        stdout.is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
    );
    let ok = dispatch(
        &cli,
        &services,
        settings.base_dir.as_deref(),
        &SystemRunner,
        &mut stdout.lock(),
        color,
    );
    log::debug!("isanager finished");
    exit_code(ok)
}

/// Resolves the config dir, loads the settings file and installs the logger.
fn start<F>(lookup: F) -> Result<settings::Settings, settings::SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let settings = settings::load(&settings::config_dir(&lookup)?, &lookup)?;
    logging::init(settings.log_level);
    for ignored in &settings.ignored {
        logging::warn_always(module_path!(), &ignored.to_string());
    }
    log::info!("isanager started");
    if let Some(path) = &settings.loaded_from {
        log::debug!("{} loaded", path.display());
    }
    if settings.config_file_set {
        log::debug!("config_file: {}", settings.config_file.display());
    }
    if let Some(dir) = &settings.base_dir {
        let from = if settings.base_dir_derived {
            " (folder of config_file)"
        } else {
            ""
        };
        log::debug!("base_dir: {}{from}", dir.display());
    }
    Ok(settings)
}

/// Runs `cli.command` on `services` with `runner`. The summary line of the
/// compose commands and the `status` table go to `out`; `color` only
/// applies to the table. Reports whether the command succeeded.
fn dispatch(
    cli: &Cli,
    services: &[&Service],
    base_dir: Option<&Path>,
    runner: &dyn Runner,
    out: &mut dyn Write,
    color: bool,
) -> bool {
    let compose = match cli.command {
        Command::Up => ComposeCommand::Up,
        Command::Down => ComposeCommand::Down,
        Command::Update => ComposeCommand::Update,
        Command::Recreate => ComposeCommand::Recreate,
        Command::Logs => return logs::run(runner, services, base_dir, cli.follow),
        // `run` handles it before reading the config; kept for completeness.
        Command::SelfUpdate => return self_update(runner, out),
        // `run` handles it before validation, with the disabled services;
        // here there are none.
        Command::CheckDisabled => return check_disabled::run(runner, &[], base_dir, out, color),
        // `run` handles them before validation, with the state dir.
        Command::Suspend | Command::Resume => return false,
        Command::Status => return status::run(runner, services, base_dir, out, color),
    };
    compose::run(runner, compose, services, base_dir, out)
}

/// Puts `services` in priority order for the commands that run several
/// services one after the other (D30): `up`, `update` and `recreate` start
/// in priority order, `down` stops in the reverse order. `status` keeps
/// config order and `logs` runs one service. Returns whether it reordered.
fn order_for_command(command: Command, services: &mut [&Service]) -> bool {
    let stop = match command {
        Command::Up | Command::Update | Command::Recreate => false,
        Command::Down => true,
        Command::Logs
        | Command::Status
        | Command::SelfUpdate
        | Command::CheckDisabled
        | Command::Suspend
        | Command::Resume => return false,
    };
    targets::order_by_priority(services, stop);
    true
}

/// Runs `suspend` or `resume` (D34) on the enabled services, with the state
/// dir from the environment. Exit 2 for targets or flags, or when there is no
/// state dir.
fn suspend_or_resume(cli: &Cli, config: &config::Config, base_dir: Option<&Path>) -> ExitCode {
    let name = if cli.command == Command::Suspend {
        "suspend"
    } else {
        "resume"
    };
    if !cli.targets.is_empty() || cli.group || cli.all || cli.follow {
        log::error!("{name} takes no targets or flags");
        return ExitCode::from(2);
    }
    // The config rules every other command gets: a service without a code
    // could be stopped but never saved (D34).
    if let Err(err) = validate::validate_config(config) {
        log::error!("{err}");
        return ExitCode::from(2);
    }
    let state_dir = match settings::state_dir(|var| std::env::var_os(var)) {
        Ok(dir) => dir,
        Err(err) => {
            log::error!("{err}");
            return ExitCode::from(2);
        }
    };
    let services: Vec<&Service> = config.services.iter().collect();
    let run = if cli.command == Command::Suspend {
        suspend::suspend
    } else {
        suspend::resume
    };
    let ok = run(
        &SystemRunner,
        &services,
        base_dir,
        &state_dir,
        &mut io::stdout().lock(),
        &mut |level, message| match level {
            log::Level::Warn => logging::warn_always(module_path!(), message),
            level => log::log!(level, "{message}"),
        },
    );
    exit_code(ok)
}

/// Runs `self-update` (D31), prints its outcome to `out` or its error to
/// stderr, and reports whether it succeeded. Write errors are ignored.
fn self_update(runner: &dyn Runner, out: &mut dyn Write) -> bool {
    match self_update::run(runner) {
        Ok(outcome) => {
            let _ = writeln!(out, "{outcome}");
            true
        }
        Err(err) => {
            let _ = writeln!(io::stderr(), "{err}");
            false
        }
    }
}

/// 0 when the command succeeded, 1 when it did not (D11).
fn exit_code(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::fake::{FakeRunner, Response};

    /// A one service command line for `command`, as `cli::parse` builds it.
    fn cli(command: Command, follow: bool) -> Cli {
        Cli {
            command,
            targets: vec!["abc".to_owned()],
            group: false,
            all: false,
            follow,
        }
    }

    fn service(path: &str) -> Service {
        Service {
            code: Some("abc".to_owned()),
            path: Some(path.to_owned()),
            name: Some("abc".to_owned()),
            group: None,
            priority: None,
        }
    }

    /// Dispatches `command` on one service in a real temp dir with a fake
    /// runner answering `responses`. Returns the result, the argv of every
    /// docker call and what was written to `out`.
    fn drive(
        command: Command,
        follow: bool,
        color: bool,
        responses: Vec<Response>,
    ) -> (bool, Vec<Vec<String>>, String) {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path().to_str().unwrap());
        let runner = FakeRunner::new(responses);
        let mut out = Vec::new();
        let ok = dispatch(
            &cli(command, follow),
            &[&service],
            None,
            &runner,
            &mut out,
            color,
        );
        for (cwd, _) in runner.calls() {
            assert_eq!(cwd, dir.path(), "{command:?}");
        }
        let argvs = runner.calls().into_iter().map(|(_, argv)| argv).collect();
        (ok, argvs, String::from_utf8(out).unwrap())
    }

    fn argvs(argvs: &[&str]) -> Vec<Vec<String>> {
        argvs
            .iter()
            .map(|argv| argv.split(' ').map(str::to_owned).collect())
            .collect()
    }

    #[test]
    fn compose_commands() {
        let rows: [(Command, &[&str]); 4] = [
            (Command::Up, &["docker compose up -d"]),
            (Command::Down, &["docker compose down"]),
            (
                Command::Recreate,
                &["docker compose up -d --force-recreate"],
            ),
            (
                Command::Update,
                &[
                    "docker compose pull",
                    "docker compose up -d --force-recreate",
                    "docker image prune -f",
                ],
            ),
        ];
        for (command, expected) in rows {
            let (ok, calls, out) = drive(command, false, false, Vec::new());
            assert!(ok, "{command:?}");
            assert_eq!(calls, argvs(expected), "{command:?}");
            assert_eq!(out, "1 ok\n", "{command:?}");

            let (ok, calls, out) = drive(command, false, false, vec![Response::failed(&[])]);
            assert!(!ok, "{command:?}");
            assert_eq!(calls.len(), 1, "{command:?}");
            assert_eq!(out, "0 ok, 1 failed: abc\n", "{command:?}");
        }
    }

    #[test]
    fn logs() {
        let rows = [
            (false, "docker compose logs", true),
            (true, "docker compose logs -f", true),
            (false, "docker compose logs", false),
        ];
        for (follow, argv, expected) in rows {
            let response = if expected {
                Response::ok(&[])
            } else {
                Response::failed(&[])
            };
            let (ok, calls, out) = drive(Command::Logs, follow, false, vec![response]);
            assert_eq!(ok, expected, "{argv}");
            assert_eq!(calls, argvs(&[argv]));
            assert_eq!(out, "", "{argv}");
        }
    }

    #[test]
    fn status() {
        let running = r#"{"State":"running","Health":"","Status":"Up 2 hours"}"#;
        let rows = [
            (Response::captured(true, running, ""), false, true, false),
            (Response::captured(true, running, ""), true, true, true),
            (Response::captured(false, "", "boom"), false, false, false),
        ];
        for (index, (response, color, expected, coloured)) in rows.into_iter().enumerate() {
            let (ok, calls, out) = drive(Command::Status, false, color, vec![response]);
            assert_eq!(ok, expected, "row {index}");
            assert_eq!(
                calls,
                argvs(&["docker compose ps -a --format json"]),
                "row {index}"
            );
            assert!(out.contains("abc"), "row {index}: {out}");
            assert_eq!(out.contains("\x1b["), coloured, "row {index}: {out}");
        }
    }

    #[test]
    fn exit_codes() {
        assert_eq!(exit_code(true), ExitCode::SUCCESS);
        assert_eq!(exit_code(false), ExitCode::FAILURE);
    }

    /// D30: only the compose commands are reordered, `down` in reverse.
    #[test]
    fn orders_only_compose_commands() {
        let services: Vec<Service> = [Some(2), None, Some(1)]
            .into_iter()
            .enumerate()
            .map(|(index, priority)| Service {
                code: Some(index.to_string()),
                priority,
                ..Service::default()
            })
            .collect();
        let rows = [
            (Command::Up, true, ["2", "0", "1"]),
            (Command::Update, true, ["2", "0", "1"]),
            (Command::Recreate, true, ["2", "0", "1"]),
            (Command::Down, true, ["1", "0", "2"]),
            (Command::Status, false, ["0", "1", "2"]),
            (Command::Logs, false, ["0", "1", "2"]),
        ];
        for (command, reordered, expected) in rows {
            let mut refs: Vec<&Service> = services.iter().collect();
            assert_eq!(
                order_for_command(command, &mut refs),
                reordered,
                "{command:?}"
            );
            let codes: Vec<&str> = refs.iter().filter_map(|s| s.code.as_deref()).collect();
            assert_eq!(codes, expected, "{command:?}");
        }
    }
}

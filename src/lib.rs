//! isanager: manage your docker compose services.
//!
//! All logic lives in this library so it can be unit tested; `main.rs` only
//! forwards the process arguments and returns the exit code.

pub mod cli;
pub mod commands;
pub mod config;
pub mod expand;
pub mod logging;
pub mod runner;
pub mod settings;
pub mod targets;
pub mod validate;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

/// Runs the CLI with the given arguments (including the program name).
///
/// Help and version exit 0, parse errors exit 2 (`DECISIONS.md` D2). The CLI
/// is parsed before the settings file is read, so help never depends on it
/// (D3). Settings errors and a missing or malformed `config.yaml` exit 2
/// (D4). A command line that fails validation logs the broken rule and exits
/// 2 (D11). A valid command line does nothing else yet: dispatch arrives
/// with Part 11.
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
    let settings = match start(|name| std::env::var_os(name)) {
        Ok(settings) => settings,
        Err(err) => {
            // No logger yet: the level is unknown. Write errors are ignored.
            let _ = writeln!(std::io::stderr(), "{err}");
            return ExitCode::from(2);
        }
    };
    let config_path = settings.config_dir.join(config::CONFIG_FILE);
    log::debug!("loading {}", config_path.display());
    let config = match config::load(&settings.config_dir) {
        Ok(config) => config,
        Err(err) => {
            log::error!("{err}");
            return ExitCode::from(2);
        }
    };
    log::debug!("{} loaded", config_path.display());
    if let Err(err) = validate::validate(&cli, &config) {
        log::error!("{err}");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

/// Resolves the config dir, loads the settings file and installs the logger.
fn start<F>(lookup: F) -> Result<settings::Settings, settings::SettingsError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let settings = settings::load(&settings::config_dir(lookup)?)?;
    logging::init(settings.log_level);
    for ignored in &settings.ignored {
        logging::warn_always(module_path!(), &ignored.to_string());
    }
    log::info!("isanager started");
    if let Some(path) = &settings.loaded_from {
        log::debug!("{} loaded", path.display());
    }
    Ok(settings)
}

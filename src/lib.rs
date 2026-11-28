//! isanager: manage your docker compose services.
//!
//! All logic lives in this library so it can be unit tested; `main.rs` only
//! forwards the process arguments and returns the exit code.

pub mod app;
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
use std::process::ExitCode;

/// Runs the CLI with the given arguments (including the program name) and
/// returns the exit code (`docs/decisions.md` D11). See [`app::run`].
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    app::run(args)
}

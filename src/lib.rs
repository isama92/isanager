//! isanager: manage your docker compose services.
//!
//! All logic lives in this library so it can be unit tested; `main.rs` only
//! forwards the process arguments and returns the exit code.

use std::ffi::OsString;
use std::process::ExitCode;

/// Runs the CLI with the given arguments (including the program name).
///
/// Placeholder until the migration parts are implemented.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    let _args: Vec<OsString> = args.into_iter().collect();
    ExitCode::SUCCESS
}

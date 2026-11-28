//! isanager: manage your docker compose services.
//!
//! All logic lives in this library so it can be unit tested; `main.rs` only
//! forwards the process arguments and returns the exit code.

pub mod cli;

use std::ffi::OsString;
use std::process::ExitCode;

/// Runs the CLI with the given arguments (including the program name).
///
/// Help and version exit 0, parse errors exit 2 (`DECISIONS.md` D2). A valid
/// command line does nothing else yet: dispatch arrives with Part 11.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    match cli::parse(args) {
        Ok(_cli) => ExitCode::SUCCESS,
        Err(err) => {
            // clap prints help and version to stdout and errors to stderr.
            // A failed write (e.g. a closed pipe) must not turn into a panic.
            let _ = err.print();
            ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2))
        }
    }
}

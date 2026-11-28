use std::process::ExitCode;

fn main() -> ExitCode {
    isanager::run(std::env::args_os())
}

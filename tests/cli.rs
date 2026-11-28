//! End to end tests on the built `isanager` binary.

use std::process::Command;

fn isanager() -> Command {
    Command::new(env!("CARGO_BIN_EXE_isanager"))
}

#[test]
fn binary_runs_and_exits_successfully() {
    let status = isanager().status().expect("failed to spawn isanager");
    assert!(status.success());
}

//! End to end tests on the built `isanager` binary.

use std::process::Command;

fn isanager() -> Command {
    Command::new(env!("CARGO_BIN_EXE_isanager"))
}

#[test]
fn help_exits_successfully() {
    // Stays valid after Part 1: `--help` exits 0 (DECISIONS.md D2).
    let status = isanager()
        .arg("--help")
        .status()
        .expect("failed to spawn isanager");
    assert!(status.success());
}

//! Contract of the fake `docker` in `tests/fixtures/bin`, which the end to
//! end tests rely on. The script is spawned directly here: these tests check
//! the fixture, not the isanager binary.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

const FAKE_ENV: &[&str] = &[
    "FAKE_DOCKER_LOG",
    "FAKE_DOCKER_STDOUT",
    "FAKE_DOCKER_STDERR",
    "FAKE_DOCKER_EXIT",
];

/// The fake docker run in a fresh temp dir, with every `FAKE_DOCKER_*`
/// variable removed except the ones given.
fn fake_docker(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin/docker");
    let mut cmd = Command::new(script);
    cmd.args(args).current_dir(cwd);
    for name in FAKE_ENV {
        cmd.env_remove(name);
    }
    cmd.envs(env.iter().copied());
    cmd.output().expect("failed to run the fake docker")
}

fn temp() -> TempDir {
    tempfile::tempdir().expect("failed to create a temp dir")
}

#[test]
fn defaults_to_silent_success() {
    let dir = temp();
    let out = fake_docker(dir.path(), &["compose", "up", "-d"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"");
    assert_eq!(out.stderr, b"");
}

#[test]
fn prints_and_exits_as_told() {
    let dir = temp();
    let out = fake_docker(
        dir.path(),
        &["compose", "pull"],
        &[
            ("FAKE_DOCKER_STDOUT", "pulled\nsecond"),
            ("FAKE_DOCKER_STDERR", "warning"),
            ("FAKE_DOCKER_EXIT", "3"),
        ],
    );
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "pulled\nsecond\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "warning\n");
}

#[test]
fn logs_cwd_and_argv_per_call() {
    let dir = temp();
    let log = dir.path().join("docker.log");
    let work = temp();
    let env = [("FAKE_DOCKER_LOG", log.to_str().expect("utf-8 temp path"))];
    fake_docker(work.path(), &["compose", "up", "-d"], &env);
    fake_docker(work.path(), &["image", "prune", "-f"], &env);
    let cwd = work.path().canonicalize().expect("canonical temp dir");
    let cwd = cwd.display();
    let logged = std::fs::read_to_string(&log).expect("log written");
    assert_eq!(
        logged,
        format!("{cwd}: compose up -d\n{cwd}: image prune -f\n")
    );
}

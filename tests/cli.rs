//! End to end tests on the built `isanager` binary.
//!
//! Always spawn the binary through [`isanager()`], never with
//! `Command::new` directly: the helper is what isolates each test from the
//! developer's real config, environment and `docker`.

use std::ffi::OsString;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Directory holding the fake `docker` script (added by Part 7).
fn fake_docker_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin")
}

/// Env vars that change isanager's behaviour and must not leak in from the
/// developer's shell. Tests that need one set it explicitly.
const SCRUBBED_ENV: &[&str] = &["LOG_LEVEL", "NO_COLOR", "XDG_CONFIG_HOME"];

/// Name of the fake home dir inside the temp root, so a D1 fallback to
/// `~/.config/isanager` can never reach the developer's real config.
const HOME_DIR: &str = "home";

/// An isolated `isanager` invocation. Derefs to [`Command`], so arguments
/// and env vars are added as usual. Keeps the temp dirs alive until dropped.
struct Isanager {
    cmd: Command,
    root: TempDir,
}

impl Isanager {
    /// The fresh, empty dir passed as `ISANAGER_CONFIG_DIR`. Write
    /// `config.yaml` and `.env` here.
    fn config_dir(&self) -> PathBuf {
        self.root.path().join("config")
    }
}

impl Deref for Isanager {
    type Target = Command;
    fn deref(&self) -> &Command {
        &self.cmd
    }
}

impl DerefMut for Isanager {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.cmd
    }
}

/// Builds a `Command` for the binary that:
/// - uses a fresh temp dir as `ISANAGER_CONFIG_DIR`,
/// - runs from a separate empty temp dir, so CWD lookups cannot pass by accident,
/// - points `HOME` at an empty temp dir,
/// - has the fake docker dir first on `PATH` (empty entries dropped, since
///   POSIX treats them as the current directory),
/// - does not inherit [`SCRUBBED_ENV`].
fn isanager() -> Isanager {
    let root = TempDir::new().expect("failed to create temp dir");
    let config_dir = root.path().join("config");
    let work_dir = root.path().join("work");
    std::fs::create_dir(&config_dir).expect("failed to create config dir");
    std::fs::create_dir(&work_dir).expect("failed to create work dir");
    let home_dir = root.path().join(HOME_DIR);
    std::fs::create_dir(&home_dir).expect("failed to create home dir");

    let mut path = vec![fake_docker_dir()];
    path.extend(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| !p.as_os_str().is_empty()),
    );
    let path: OsString = std::env::join_paths(path).expect("invalid PATH entry");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_isanager"));
    cmd.current_dir(&work_dir)
        .env("ISANAGER_CONFIG_DIR", &config_dir)
        .env("HOME", &home_dir)
        .env("PATH", path);
    for var in SCRUBBED_ENV {
        cmd.env_remove(var);
    }

    Isanager { cmd, root }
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

#[test]
fn helper_isolates_the_binary() {
    let isa = isanager();
    let envs: Vec<_> = isa.get_envs().collect();

    let config_dir = isa.config_dir();
    assert!(config_dir.is_dir());
    assert_eq!(std::fs::read_dir(&config_dir).unwrap().count(), 0);
    assert!(envs.contains(&("ISANAGER_CONFIG_DIR".as_ref(), Some(config_dir.as_os_str()))));

    let path = envs
        .iter()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| *v)
        .expect("PATH not set");
    assert_eq!(std::env::split_paths(path).next(), Some(fake_docker_dir()));

    for var in SCRUBBED_ENV {
        assert!(envs.contains(&(var.as_ref(), None)), "{var} not removed");
    }
    let home = isa.root.path().join(HOME_DIR);
    assert!(envs.contains(&("HOME".as_ref(), Some(home.as_os_str()))));
    assert!(
        std::env::split_paths(path).all(|p| !p.as_os_str().is_empty()),
        "PATH has an empty entry"
    );
    assert_ne!(isa.get_current_dir(), Some(config_dir.as_path()));
}

#[test]
fn version_prints_name_and_version() {
    let out = isanager()
        .arg("--version")
        .output()
        .expect("failed to spawn isanager");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("isanager {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_hides_negated_flags() {
    let out = isanager()
        .arg("--help")
        .output()
        .expect("failed to spawn isanager");
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("Manage your docker compose services"));
    assert!(help.contains("--group"));
    assert!(!help.contains("--no-"), "negations not hidden:\n{help}");
}

/// Parse errors print clap's message on stderr and exit 2 (DECISIONS.md D2).
#[test]
fn parse_errors_exit_2() {
    let cases: &[(&[&str], &str)] = &[
        (&[], "Usage:"),
        (&["UP", "abc"], "invalid value 'UP'"),
        (&["up", "--gr"], "unexpected argument '--gr'"),
    ];
    for (args, message) in cases {
        let out = isanager()
            .args(*args)
            .output()
            .expect("failed to spawn isanager");
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
        assert!(out.stdout.is_empty(), "args: {args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "args: {args:?}, stderr: {stderr}");
    }
}

/// Until Part 11 a valid command parses and does nothing else.
#[test]
fn valid_command_exits_0_silently() {
    let out = isanager()
        .args(["up", "ABC", "-g", "--no-group"])
        .output()
        .expect("failed to spawn isanager");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

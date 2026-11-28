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

/// Env vars that change isanager's or the fake docker's behaviour and must not
/// leak in from the developer's shell. Tests that need one set it explicitly.
const SCRUBBED_ENV: &[&str] = &[
    "NO_COLOR",
    "XDG_CONFIG_HOME",
    "FAKE_DOCKER_LOG",
    "FAKE_DOCKER_STDOUT",
    "FAKE_DOCKER_STDERR",
    "FAKE_DOCKER_EXIT",
];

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
    /// `config.yaml` and `isanager.ini` here.
    fn config_dir(&self) -> PathBuf {
        self.root.path().join("config")
    }

    /// The fake `HOME` dir (empty at start).
    fn home_dir(&self) -> PathBuf {
        self.root.path().join(HOME_DIR)
    }

    /// Writes `config.yaml` into [`Self::config_dir`].
    fn write_config(&self, content: &str) -> &Self {
        std::fs::write(self.config_dir().join("config.yaml"), content)
            .expect("failed to write config.yaml");
        self
    }

    /// Writes `isanager.ini` into [`Self::config_dir`].
    fn write_ini(&self, content: &str) -> &Self {
        std::fs::write(self.config_dir().join("isanager.ini"), content)
            .expect("failed to write isanager.ini");
        self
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

/// A valid `config.yaml` with one service, for tests about something else.
const MINIMAL_CONFIG: &str = "services:\n  - code: abc\n    path: /srv/abc\n";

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

/// Until Part 11 a valid command parses, validates and does nothing else.
/// `ABC` matches the code `abc` (DECISIONS.md D5).
#[test]
fn valid_command_exits_0_silently() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    let out = isa
        .args(["up", "ABC", "-g", "--no-group"])
        .output()
        .expect("failed to spawn isanager");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

/// Runs `status` and returns (exit code, stdout, stderr).
fn run_status(isa: &mut Isanager) -> (Option<i32>, String, String) {
    run(isa, &["status"])
}

/// Runs the binary with `args` and returns (exit code, stdout, stderr).
fn run(isa: &mut Isanager, args: &[&str]) -> (Option<i32>, String, String) {
    let out = isa.args(args).output().expect("failed to spawn isanager");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// True when `line` starts with a `YYYY-MM-DD HH:MM:SS,mmm - ` timestamp.
fn has_timestamp(line: &str) -> bool {
    let shape = "dddd-dd-dd dd:dd:dd,ddd - ";
    line.len() > shape.len()
        && line.bytes().zip(shape.bytes()).all(|(c, s)| {
            if s == b'd' {
                c.is_ascii_digit()
            } else {
                c == s
            }
        })
}

#[test]
fn debug_level_logs_start_and_settings_file() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    isa.write_ini("[logging]\nlevel = debug\n");
    let ini = isa.config_dir().join("isanager.ini");
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "");
    let config = isa.config_dir().join("config.yaml");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 4, "stderr: {stderr}");
    for line in &lines {
        assert!(has_timestamp(line), "line: {line}");
    }
    assert!(
        lines[0].ends_with(" - isanager - INFO - isanager started"),
        "{stderr}"
    );
    assert!(
        lines[1].ends_with(&format!(" - isanager - DEBUG - {} loaded", ini.display())),
        "{stderr}"
    );
    assert!(
        lines[2].ends_with(&format!(
            " - isanager - DEBUG - loading {}",
            config.display()
        )),
        "{stderr}"
    );
    assert!(
        lines[3].ends_with(&format!(
            " - isanager - DEBUG - {} loaded",
            config.display()
        )),
        "{stderr}"
    );
}

#[test]
fn info_level_hides_debug_lines() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    isa.write_ini("[logging]\nlevel = info\n");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    assert_eq!(stderr.lines().count(), 1, "stderr: {stderr}");
    assert!(stderr.contains("INFO - isanager started"));
}

/// DECISIONS.md D3 and D20: an invalid level exits 2 with a clear message.
#[test]
fn invalid_level_exits_2() {
    for value in ["DEBUG", "warn", ""] {
        let mut isa = isanager();
        isa.write_ini(&format!("[logging]\nlevel = {value}\n"));
        let ini = isa.config_dir().join("isanager.ini");
        let (code, stdout, stderr) = run_status(&mut isa);
        assert_eq!(code, Some(2), "value: {value:?}");
        assert_eq!(stdout, "");
        assert_eq!(
            stderr,
            format!(
                "invalid log level '{value}' in {}, expected one of error, warning, info, debug\n",
                ini.display()
            )
        );
    }
}

/// The CLI is parsed before the settings file is read (DECISIONS.md D3).
#[test]
fn help_ignores_invalid_settings() {
    let mut isa = isanager();
    isa.write_ini("[logging]\nlevel = nope\n");
    let status = isa
        .arg("--help")
        .status()
        .expect("failed to spawn isanager");
    assert!(status.success());
}

/// DECISIONS.md D20: `LOG_LEVEL` and `.env` no longer change the level.
#[test]
fn log_level_env_and_dotenv_are_ignored() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    std::fs::write(isa.config_dir().join(".env"), "LOG_LEVEL=debug\n").unwrap();
    // Python read `.env` from the working directory.
    let cwd = isa.get_current_dir().expect("no working dir").to_owned();
    std::fs::write(cwd.join(".env"), "LOG_LEVEL=debug\n").unwrap();
    isa.env("LOG_LEVEL", "debug");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    assert_eq!(stderr, "");
}

#[test]
fn ignored_lines_are_logged_as_warnings() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    isa.write_ini("orphan = 1\n[logging]\nlevel = warning\nnot a setting\n");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "stderr: {stderr}");
    assert!(
        lines[0].ends_with(" - WARNING - isanager.ini line 1 ignored"),
        "{stderr}"
    );
    assert!(
        lines[1].ends_with(" - WARNING - isanager.ini line 4 ignored"),
        "{stderr}"
    );
}

/// Ignored lines are reported whatever the level, since a broken `level`
/// line is exactly what would hide them (DECISIONS.md D20).
#[test]
fn ignored_lines_warn_at_default_level() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    isa.write_ini("[logging]\nlevel debug\n");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "stderr: {stderr}");
    assert!(has_timestamp(lines[0]), "{stderr}");
    assert!(
        lines[0].ends_with(" - isanager - WARNING - isanager.ini line 2 ignored"),
        "{stderr}"
    );
}

/// A config dir that is not a directory is a settings error, not "no file".
#[test]
fn config_dir_that_is_a_file_exits_2() {
    let mut isa = isanager();
    let file = isa.root.path().join("not-a-dir");
    std::fs::write(&file, "").unwrap();
    isa.env("ISANAGER_CONFIG_DIR", &file);
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(2));
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with(&format!(
            "cannot read {}: ",
            file.join("isanager.ini").display()
        )),
        "stderr: {stderr}"
    );
}

#[test]
fn unreadable_settings_file_exits_2() {
    let mut isa = isanager();
    let ini = isa.config_dir().join("isanager.ini");
    std::fs::create_dir(&ini).unwrap();
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(2));
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with(&format!("cannot read {}: ", ini.display())),
        "stderr: {stderr}"
    );
}

/// DECISIONS.md D1: without `ISANAGER_CONFIG_DIR`, `XDG_CONFIG_HOME` then
/// `HOME/.config` locate the settings file.
#[test]
fn config_dir_falls_back_to_xdg_then_home() {
    for use_xdg in [true, false] {
        let mut isa = isanager();
        isa.env_remove("ISANAGER_CONFIG_DIR");
        let base = if use_xdg {
            let xdg = isa.root.path().join("xdg");
            isa.env("XDG_CONFIG_HOME", &xdg);
            xdg
        } else {
            isa.home_dir().join(".config")
        };
        let dir = base.join("isanager");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("isanager.ini"), "[logging]\nlevel = debug\n").unwrap();
        std::fs::write(dir.join("config.yaml"), MINIMAL_CONFIG).unwrap();
        let (code, _, stderr) = run_status(&mut isa);
        assert_eq!(code, Some(0), "xdg: {use_xdg}");
        assert!(
            stderr.contains(&format!("{} loaded", dir.join("isanager.ini").display())),
            "xdg: {use_xdg}, stderr: {stderr}"
        );
    }
}

#[test]
fn missing_config_dir_exits_2() {
    let mut isa = isanager();
    isa.env_remove("ISANAGER_CONFIG_DIR").env_remove("HOME");
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(2));
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "cannot find the config directory: set ISANAGER_CONFIG_DIR, XDG_CONFIG_HOME or HOME\n"
    );
}

/// Asserts that `status` exits 2 with exactly one logged error line that
/// ends with `message`.
fn assert_config_error(isa: &mut Isanager, message: &str) {
    assert_logged_error(isa, &["status"], message);
}

/// Asserts that running `args` exits 2 with exactly one logged error line
/// that ends with `message`.
fn assert_logged_error(isa: &mut Isanager, args: &[&str], message: &str) {
    let (code, stdout, stderr) = run(isa, args);
    assert_eq!(code, Some(2), "stderr: {stderr}");
    assert_eq!(stdout, "");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "stderr: {stderr}");
    assert!(has_timestamp(lines[0]), "{stderr}");
    assert!(
        lines[0].ends_with(&format!(" - isanager - ERROR - {message}")),
        "expected: {message}, stderr: {stderr}"
    );
}

/// DECISIONS.md D4: a missing `config.yaml` is reported and exits 2.
#[test]
fn missing_config_exits_2() {
    let mut isa = isanager();
    let config = isa.config_dir().join("config.yaml");
    assert_config_error(&mut isa, &format!("{} not found", config.display()));
}

/// DECISIONS.md D1: a `config.yaml` in the working directory is never used.
#[test]
fn config_in_working_dir_is_ignored() {
    let mut isa = isanager();
    let cwd = isa.get_current_dir().expect("no working dir").to_owned();
    std::fs::write(cwd.join("config.yaml"), MINIMAL_CONFIG).unwrap();
    let config = isa.config_dir().join("config.yaml");
    assert_config_error(&mut isa, &format!("{} not found", config.display()));
}

/// DECISIONS.md D4: an empty file or a top level that is not a mapping.
#[test]
fn malformed_config_exits_2() {
    for content in ["", "- a\n", "text"] {
        let mut isa = isanager();
        isa.write_config(content);
        let config = isa.config_dir().join("config.yaml");
        assert_config_error(
            &mut isa,
            &format!("{} is empty or malformed", config.display()),
        );
    }
}

/// DECISIONS.md D4: a YAML syntax error carries the parser's position.
#[test]
fn config_syntax_error_exits_2() {
    let mut isa = isanager();
    isa.write_config("services: [abc\n");
    let config = isa.config_dir().join("config.yaml");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains(&format!(
            " - ERROR - {} is empty or malformed: ",
            config.display()
        )),
        "stderr: {stderr}"
    );
    assert!(stderr.contains(" line "), "stderr: {stderr}");
}

/// DECISIONS.md D5: structural problems name the service position.
#[test]
fn config_structure_errors_exit_2() {
    let cases = [
        ("services: abc\n", "`services` must be a list"),
        ("services:\n  - abc\n", "service 1 is not a mapping"),
        (
            "services:\n  - {code: abc, path: [x]}\n",
            "service 1 `path` must be a string, number or boolean",
        ),
    ];
    for (content, message) in cases {
        let mut isa = isanager();
        isa.write_config(content);
        let config = isa.config_dir().join("config.yaml");
        assert_config_error(&mut isa, &format!("{}: {message}", config.display()));
    }
}

#[test]
fn unreadable_config_exits_2() {
    let mut isa = isanager();
    let config = isa.config_dir().join("config.yaml");
    std::fs::create_dir(&config).unwrap();
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains(&format!(" - ERROR - cannot read {}: ", config.display())),
        "stderr: {stderr}"
    );
}

/// Part 4: a validation failure logs the rule's message and exits 2
/// (DECISIONS.md D11). One row per kind of rule.
#[test]
fn validation_errors_exit_2() {
    let cases: [(&[&str], &str, &str); 6] = [
        (
            &["logs", "abc", "-a"],
            MINIMAL_CONFIG,
            "Logs only works with a single service",
        ),
        (&["up"], MINIMAL_CONFIG, "Target is required"),
        (
            &["up", "abc"],
            "services: []\n",
            "Config `services` are required",
        ),
        (
            &["status"],
            "services:\n  - code: abc\n",
            "Service `path` is required",
        ),
        (
            &["up", "XYZ"],
            MINIMAL_CONFIG,
            "Service code 'xyz' does not exist",
        ),
        (
            &["status", "g1", "-g"],
            MINIMAL_CONFIG,
            "Service group 'g1' does not exist",
        ),
    ];
    for (args, config, message) in cases {
        let mut isa = isanager();
        isa.write_config(config);
        assert_logged_error(&mut isa, args, message);
    }
}

/// A broken `config.yaml` is reported before the arguments are validated,
/// as in Python, which loads the config before `verify`.
#[test]
fn config_errors_come_before_validation() {
    let mut isa = isanager();
    let config = isa.config_dir().join("config.yaml");
    assert_logged_error(
        &mut isa,
        &["up", "-f"],
        &format!("{} not found", config.display()),
    );
}

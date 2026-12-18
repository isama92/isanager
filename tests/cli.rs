//! End to end tests on the built `isanager` binary.
//!
//! Always spawn the binary through [`isanager()`], never with
//! `Command::new` directly: the helper is what isolates each test from the
//! developer's real config, environment and `docker`.

use std::ffi::OsString;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    "XDG_STATE_HOME",
    "FAKE_DOCKER_LOG",
    "FAKE_DOCKER_STDOUT",
    "FAKE_DOCKER_STDERR",
    "FAKE_DOCKER_EXIT",
    "FAKE_CURL_DIR",
    "FAKE_CURL_LOG",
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

    /// The copy of the binary run by [`isanager_copy`].
    fn binary_copy(&self) -> PathBuf {
        self.root.path().join("bin").join("isanager")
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

    /// Creates the service dir `abc` and returns a `config.yaml` with one
    /// service `abc` pointing at it, for tests where docker must really run.
    fn service_config(&self) -> String {
        let dir = self.service_dir();
        std::fs::create_dir_all(&dir).expect("failed to create service dir");
        format!("services:\n  - code: abc\n    path: {}\n", dir.display())
    }

    /// The dir of the service written by [`Self::service_config`].
    fn service_dir(&self) -> PathBuf {
        self.root.path().join("srv").join("abc")
    }

    /// Writes [`Self::service_config`] as `config.yaml`.
    fn write_service_config(&self) -> &Self {
        self.write_config(&self.service_config())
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
/// - points `TMPDIR` at an empty temp dir,
/// - does not inherit [`SCRUBBED_ENV`].
fn isanager() -> Isanager {
    isanager_with(false)
}

/// Like [`isanager`], but runs a copy of the binary at
/// `<root>/bin/isanager` ([`Isanager::binary_copy`]), for `self-update`
/// tests that replace the running binary.
fn isanager_copy() -> Isanager {
    isanager_with(true)
}

fn isanager_with(copy_binary: bool) -> Isanager {
    let root = TempDir::new().expect("failed to create temp dir");
    let config_dir = root.path().join("config");
    let work_dir = root.path().join("work");
    std::fs::create_dir(&config_dir).expect("failed to create config dir");
    std::fs::create_dir(&work_dir).expect("failed to create work dir");
    let home_dir = root.path().join(HOME_DIR);
    std::fs::create_dir(&home_dir).expect("failed to create home dir");
    let tmp_dir = root.path().join("tmp");
    std::fs::create_dir(&tmp_dir).expect("failed to create tmp dir");
    let program = if copy_binary {
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).expect("failed to create bin dir");
        let copy = bin.join("isanager");
        std::fs::copy(env!("CARGO_BIN_EXE_isanager"), &copy).expect("failed to copy binary");
        copy
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_isanager"))
    };

    let mut path = vec![fake_docker_dir()];
    path.extend(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| !p.as_os_str().is_empty()),
    );
    let path: OsString = std::env::join_paths(path).expect("invalid PATH entry");

    let mut cmd = Command::new(program);
    cmd.current_dir(&work_dir)
        .env("ISANAGER_CONFIG_DIR", &config_dir)
        .env("HOME", &home_dir)
        .env("TMPDIR", &tmp_dir)
        .env("PATH", path);
    for var in SCRUBBED_ENV {
        cmd.env_remove(var);
    }

    Isanager { cmd, root }
}

#[test]
fn help_exits_successfully() {
    // Stays valid after Part 1: `--help` exits 0 (docs/decisions.md D2).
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

/// Parse errors print clap's message on stderr and exit 2 (docs/decisions.md D2).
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

/// Runs `status` and returns (exit code, stdout, stderr).
fn run_status(isa: &mut Isanager) -> (Option<i32>, String, String) {
    run(isa, &["status"])
}

/// Runs `cmd` and returns its output. Retries a spawn that fails with
/// ETXTBSY: a binary copied by [`isanager_copy`] can still be held open for
/// writing by a child that another test thread forked during the copy
/// (rust-lang/rust#114554).
fn spawn_output(cmd: &mut Command) -> std::process::Output {
    const ETXTBSY: i32 = 26;
    for _ in 0..100 {
        match cmd.output() {
            Err(err) if err.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.expect("failed to spawn isanager"),
        }
    }
    panic!("isanager stayed busy (ETXTBSY)");
}

/// Runs the binary with `args` and returns (exit code, stdout, stderr).
fn run(isa: &mut Isanager, args: &[&str]) -> (Option<i32>, String, String) {
    let out = spawn_output(isa.args(args));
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
    isa.write_service_config();
    isa.write_ini("[logging]\nlevel = debug\n");
    let ini = isa.config_dir().join("isanager.ini");
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(stdout.starts_with("NAME"), "stdout: {stdout}");
    let config = isa.config_dir().join("config.yaml");
    let lines: Vec<&str> = stderr.lines().collect();
    for line in &lines {
        assert!(has_timestamp(line), "line: {line}");
    }
    let expected = [
        " - isanager::app - INFO - isanager started".to_owned(),
        format!(" - isanager::app - DEBUG - {} loaded", ini.display()),
        format!(" - isanager::app - DEBUG - loading {}", config.display()),
        format!(" - isanager::app - DEBUG - {} loaded", config.display()),
        " - isanager::app - DEBUG - arguments loaded".to_owned(),
    ];
    assert!(lines.len() > expected.len(), "stderr: {stderr}");
    for (line, end) in lines.iter().zip(&expected) {
        assert!(
            line.ends_with(end.as_str()),
            "expected: {end}, stderr: {stderr}"
        );
    }
    assert!(
        lines
            .last()
            .is_some_and(|line| line.ends_with(" - isanager::app - DEBUG - isanager finished")),
        "{stderr}"
    );
}

#[test]
fn info_level_hides_debug_lines() {
    let mut isa = isanager();
    isa.write_service_config();
    isa.write_ini("[logging]\nlevel = info\n");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    assert!(stderr.contains("INFO - isanager started"), "{stderr}");
    assert!(stderr.contains("INFO - status completed"), "{stderr}");
    assert!(!stderr.contains("DEBUG"), "{stderr}");
}

/// docs/decisions.md D3 and D20: an invalid level exits 2 with a clear message.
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

/// The CLI is parsed before the settings file is read (docs/decisions.md D3).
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

/// docs/decisions.md D20: `LOG_LEVEL` and `.env` no longer change the level.
#[test]
fn log_level_env_and_dotenv_are_ignored() {
    let mut isa = isanager();
    isa.write_service_config();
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
    isa.write_service_config();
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
/// line is exactly what would hide them (docs/decisions.md D20).
#[test]
fn ignored_lines_warn_at_default_level() {
    let mut isa = isanager();
    isa.write_service_config();
    isa.write_ini("[logging]\nlevel debug\n");
    let (code, _, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "stderr: {stderr}");
    assert!(has_timestamp(lines[0]), "{stderr}");
    assert!(
        lines[0].ends_with(" - isanager::app - WARNING - isanager.ini line 2 ignored"),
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

/// docs/decisions.md D1: without `ISANAGER_CONFIG_DIR`, `XDG_CONFIG_HOME` then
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
        std::fs::write(dir.join("config.yaml"), isa.service_config()).unwrap();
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
        lines[0].ends_with(&format!(" - isanager::app - ERROR - {message}")),
        "expected: {message}, stderr: {stderr}"
    );
}

/// docs/decisions.md D4: a missing `config.yaml` is reported and exits 2.
#[test]
fn missing_config_exits_2() {
    let mut isa = isanager();
    let config = isa.config_dir().join("config.yaml");
    assert_config_error(&mut isa, &format!("{} not found", config.display()));
}

/// docs/decisions.md D1: a `config.yaml` in the working directory is never used.
#[test]
fn config_in_working_dir_is_ignored() {
    let mut isa = isanager();
    let cwd = isa.get_current_dir().expect("no working dir").to_owned();
    std::fs::write(cwd.join("config.yaml"), MINIMAL_CONFIG).unwrap();
    let config = isa.config_dir().join("config.yaml");
    assert_config_error(&mut isa, &format!("{} not found", config.display()));
}

/// docs/decisions.md D4: an empty file or a top level that is not a mapping.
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

/// docs/decisions.md D4: a YAML syntax error carries the parser's position.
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

/// docs/decisions.md D5: structural problems name the service position.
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
/// (docs/decisions.md D11). One row per kind of rule.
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

/// Points the fake docker's call log at a file in the temp root and returns
/// its path.
fn log_docker_calls(isa: &mut Isanager) -> PathBuf {
    let log = isa.root.path().join("docker.log");
    isa.env("FAKE_DOCKER_LOG", &log);
    log
}

/// The fake docker's calls as `<physical cwd>: <argv>` lines, where `argv`
/// leaves out `docker` itself.
fn docker_calls(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Part 11: every compose command runs docker in the service dir, prints
/// the summary line and exits 0 (docs/decisions.md D8 to D11). `ABC` matches the
/// code `abc` (D5).
#[test]
fn compose_commands_run_docker_in_the_service_dir() {
    let cases: [(&str, &[&str]); 4] = [
        ("up", &["compose up -d"]),
        ("down", &["compose down"]),
        ("recreate", &["compose up -d --force-recreate"]),
        (
            "update",
            &[
                "compose pull",
                "compose up -d --force-recreate",
                "image prune -f",
            ],
        ),
    ];
    for (command, argvs) in cases {
        let mut isa = isanager();
        isa.write_service_config();
        let log = log_docker_calls(&mut isa);
        let dir = isa.service_dir().canonicalize().unwrap();
        let (code, stdout, stderr) = run(&mut isa, &[command, "ABC"]);
        assert_eq!(code, Some(0), "{command}: {stderr}");
        assert_eq!(stdout, "1 ok\n", "{command}");
        assert_eq!(stderr, "", "{command}");
        let expected: Vec<String> = argvs
            .iter()
            .map(|argv| format!("{}: {argv}", dir.display()))
            .collect();
        assert_eq!(docker_calls(&log), expected, "{command}");
    }
}

/// D35: with `build: true`, `update` rebuilds from fresh base images
/// between the pull and the recreate, and `recreate` still does not build.
#[test]
fn build_flag_rebuilds_on_update_only() {
    let cases: [(&str, &[&str]); 2] = [
        (
            "update",
            &[
                "compose pull",
                "compose build --pull --no-cache",
                "compose up -d --force-recreate",
                "image prune -f",
            ],
        ),
        ("recreate", &["compose up -d --force-recreate"]),
    ];
    for (command, argvs) in cases {
        let mut isa = isanager();
        isa.write_config(&format!("{}    build: true\n", isa.service_config()));
        let log = log_docker_calls(&mut isa);
        let dir = isa.service_dir().canonicalize().unwrap();
        let (code, stdout, stderr) = run(&mut isa, &[command, "abc"]);
        assert_eq!(code, Some(0), "{command}: {stderr}");
        assert_eq!(stdout, "1 ok\n", "{command}");
        assert_eq!(stderr, "", "{command}");
        let expected: Vec<String> = argvs
            .iter()
            .map(|argv| format!("{}: {argv}", dir.display()))
            .collect();
        assert_eq!(docker_calls(&log), expected, "{command}");
    }
}

/// D7, D10, D11: a failing service is named in the summary and exits 1.
#[test]
fn failing_service_exits_1() {
    let mut isa = isanager();
    isa.write_service_config();
    isa.env("FAKE_DOCKER_EXIT", "1");
    let (code, stdout, _) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "0 ok, 1 failed: abc\n");

    let mut isa = isanager();
    let missing = isa.root.path().join("missing");
    isa.write_config(&format!(
        "services:\n  - code: abc\n    path: {}\n",
        missing.display()
    ));
    let (code, stdout, stderr) = run(&mut isa, &["down", "abc"]);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "0 ok, 1 failed: abc\n");
    assert!(
        stderr.contains(&format!("ERROR - path not found: {}", missing.display())),
        "{stderr}"
    );
}

/// Part 9: `logs` hands the terminal to docker, so its output reaches
/// isanager's stdout as is. A failing docker exits 1.
#[test]
fn logs_passes_docker_output_through() {
    for (follow, argv) in [(false, "compose logs"), (true, "compose logs -f")] {
        let mut isa = isanager();
        isa.write_service_config();
        let log = log_docker_calls(&mut isa);
        isa.env("FAKE_DOCKER_STDOUT", "web-1  | hello");
        let args: &[&str] = if follow {
            &["logs", "abc", "-f"]
        } else {
            &["logs", "abc"]
        };
        let (code, stdout, stderr) = run(&mut isa, args);
        assert_eq!(code, Some(0), "{stderr}");
        assert_eq!(stdout, "web-1  | hello\n");
        let dir = isa.service_dir().canonicalize().unwrap();
        assert_eq!(docker_calls(&log), [format!("{}: {argv}", dir.display())]);
    }

    let mut isa = isanager();
    isa.write_service_config();
    isa.env("FAKE_DOCKER_EXIT", "1");
    let (code, _, _) = run(&mut isa, &["logs", "abc"]);
    assert_eq!(code, Some(1));
}

/// One running container, as `docker compose ps --format json` prints it.
const RUNNING_PS: &str = r#"{"State":"running","Health":"healthy","Status":"Up 2 hours"}"#;

/// Part 10: `status` prints the table, plain on a pipe. An error row exits 1
/// (D11).
#[test]
fn status_prints_the_table() {
    let mut isa = isanager();
    isa.write_service_config();
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let (code, stdout, stderr) = run_status(&mut isa);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "NAME  GROUP  STATUS  HEALTH   CONTAINERS  UPTIME\n\
         abc   -      up      healthy  1/1         2 hours\n"
    );

    let mut isa = isanager();
    isa.write_service_config();
    isa.env("FAKE_DOCKER_EXIT", "1");
    let (code, stdout, _) = run_status(&mut isa);
    assert_eq!(code, Some(1));
    assert!(stdout.contains("error"), "{stdout}");
}

/// D27: a reader that goes away (`isanager status | head -1`) is silent and
/// leaves the exit code alone.
#[test]
fn status_into_a_closed_pipe_is_silent() {
    for (exit, expected) in [("0", 0), ("1", 1)] {
        let mut isa = isanager();
        isa.write_service_config();
        isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS)
            .env("FAKE_DOCKER_EXIT", exit)
            .arg("status")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = isa.spawn().expect("failed to spawn isanager");
        // Close the read end before isanager writes the table.
        drop(child.stdout.take());
        let out = child.wait_with_output().expect("failed to wait");
        assert_eq!(out.status.code(), Some(expected), "exit {exit}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "exit {exit}");
    }
}

/// Runs `isa` with stdout on a pseudo terminal and returns (exit code,
/// what the terminal received, stderr).
fn run_on_pty(isa: &mut Isanager) -> (Option<i32>, String, String) {
    use rustix::fs::OFlags;
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    // Neither end may become the test process's controlling terminal, and
    // the master must not leak into the children of parallel tests. std
    // opens the slave with O_CLOEXEC already.
    let master =
        openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).expect("openpt");
    grantpt(&master).expect("grantpt");
    unlockpt(&master).expect("unlockpt");
    let name = ptsname(&master, Vec::new()).expect("ptsname");
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(i32::try_from(OFlags::NOCTTY.bits()).expect("O_NOCTTY fits in i32"))
        .open(name.to_str().expect("pty name is not UTF-8"))
        .expect("failed to open the pty slave");
    isa.stdin(Stdio::null())
        .stdout(Stdio::from(slave))
        .stderr(Stdio::piped());
    let child = isa.spawn().expect("failed to spawn isanager");
    // Drop our copy of the slave, so reading ends when the child exits.
    isa.stdout(Stdio::null());
    let mut master = std::fs::File::from(master);
    let mut output = Vec::new();
    let mut buf = [0; 4096];
    loop {
        match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => output.extend_from_slice(&buf[..n]),
            // Linux reports EIO once every slave fd is closed.
            Err(err) if err.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => break,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => panic!("failed to read the pty: {err}"),
        }
    }
    // stderr is small at the default level, so its pipe cannot fill up
    // while the master is read.
    let out = child.wait_with_output().expect("failed to wait");
    (
        out.status.code(),
        String::from_utf8_lossy(&output).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Part 10d: on a terminal the table is coloured, unless `NO_COLOR` is set
/// and non empty (Python checks its truthiness).
#[test]
fn status_colours_only_a_terminal_without_no_color() {
    for (no_color, coloured) in [(None, true), (Some("1"), false), (Some(""), true)] {
        let mut isa = isanager();
        isa.write_service_config();
        isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS).arg("status");
        if let Some(value) = no_color {
            isa.env("NO_COLOR", value);
        }
        let (code, output, stderr) = run_on_pty(&mut isa);
        assert_eq!(code, Some(0), "NO_COLOR={no_color:?}: {stderr}");
        assert!(output.contains("abc"), "NO_COLOR={no_color:?}: {output:?}");
        assert_eq!(
            output.contains("\x1b[32m"),
            coloured,
            "NO_COLOR={no_color:?}: {output:?}"
        );
    }
}

/// Part 12: the shipped examples load without warnings and drive a real run.
/// `${SERVICES_DIR}` points at a temp dir holding the folders of the second
/// and third services.
#[test]
fn examples_load_and_run() {
    let mut isa = isanager();
    isa.write_config(include_str!("../config.yaml.example"))
        .write_ini(include_str!("../isanager.ini.example"));
    let services_dir = isa.root.path().join("services");
    for dir in ["second_service", "built_service"] {
        std::fs::create_dir_all(services_dir.join(dir)).expect("failed to create service dir");
    }
    isa.env("SERVICES_DIR", &services_dir)
        .env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let (code, stdout, stderr) = run_status(&mut isa);
    // 0 or 1 depending on whether the absolute example path exists here,
    // never a configuration error.
    assert_ne!(code, Some(2), "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    for name in [
        "Optional Service Name",
        "second_service_code",
        "built_service_code",
    ] {
        assert!(stdout.contains(name), "missing {name:?} in:\n{stdout}");
    }
    assert!(
        stdout
            .lines()
            .any(|line| line.starts_with("second_service_code") && line.contains(" up ")),
        "second service not up:\n{stdout}"
    );
}

/// D15: a relative service path starts from `[services] base_dir`, which is
/// expanded from the environment, and `$VAR` works in service paths (D28).
#[test]
fn relative_paths_start_from_base_dir() {
    let mut isa = isanager();
    let base = isa.root.path().join("services");
    std::fs::create_dir_all(base.join("abc")).unwrap();
    std::fs::create_dir_all(base.join("sub").join("def")).unwrap();
    isa.write_ini("[services]\nbase_dir = ${SERVICES}\n")
        .write_config(
            "services:\n  - code: abc\n    path: abc\n  - code: def\n    path: $SUB/def\n",
        );
    isa.env("SERVICES", &base).env("SUB", "sub");
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["up", "abc", "def"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "2 ok\n");
    let base = base.canonicalize().unwrap();
    assert_eq!(
        docker_calls(&log),
        vec![
            format!("{}: compose up -d", base.join("abc").display()),
            format!("{}: compose up -d", base.join("sub").join("def").display()),
        ]
    );
}

/// D15: an absolute path ignores `base_dir`.
#[test]
fn absolute_paths_ignore_base_dir() {
    let mut isa = isanager();
    let service = isa.service_config();
    isa.write_ini("[services]\nbase_dir = /nonexistent\n")
        .write_config(&service);
    let log = log_docker_calls(&mut isa);
    let (code, _, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    let dir = isa.service_dir().canonicalize().unwrap();
    assert_eq!(
        docker_calls(&log),
        vec![format!("{}: compose up -d", dir.display())]
    );
}

/// D15: `base_dir` must be absolute once expanded, and its variables must be
/// set. Both stop the run with exit 2.
#[test]
fn invalid_base_dir_exits_2() {
    for (value, message) in [
        ("services", "invalid base_dir 'services' in "),
        (
            "$NOPE/x",
            "environment variable 'NOPE' is required, used in '$NOPE/x' in ",
        ),
    ] {
        let mut isa = isanager();
        isa.write_ini(&format!("[services]\nbase_dir = {value}\n"))
            .write_config(MINIMAL_CONFIG);
        let (code, stdout, stderr) = run(&mut isa, &["up", "abc"]);
        assert_eq!(code, Some(2), "{value}: {stderr}");
        assert_eq!(stdout, "", "{value}");
        assert!(stderr.starts_with(message), "{value}: {stderr}");
    }
}

/// D28: a folder that is not found shows, at debug, where its path resolved
/// to and from what.
#[test]
fn missing_folder_shows_resolved_path_at_debug() {
    let mut isa = isanager();
    let base = isa.root.path().join("services");
    std::fs::create_dir_all(&base).unwrap();
    isa.write_ini(&format!(
        "[logging]\nlevel = debug\n[services]\nbase_dir = {}\n",
        base.display()
    ))
    .write_config("services:\n  - code: abc\n    path: nope\n");
    let (code, stdout, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "0 ok, 1 failed: abc\n");
    let missing = base.join("nope");
    assert!(
        stderr.contains(&format!("path not found: {}\n", missing.display())),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "path not found: 'nope' resolved to {} (relative to base_dir {})\n",
            missing.display(),
            base.display()
        )),
        "{stderr}"
    );
}

/// D15: an empty service path (written or expanded) is not found, never the
/// base dir itself, and docker does not run.
#[test]
fn empty_path_is_not_the_base_dir() {
    let mut isa = isanager();
    let base = isa.root.path().join("services");
    std::fs::create_dir_all(&base).unwrap();
    isa.write_ini(&format!("[services]\nbase_dir = {}\n", base.display()))
        .write_config("services:\n  - code: a\n    path: ''\n  - code: b\n    path: $EMPTY\n");
    isa.env("EMPTY", "");
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["up", "-a"]);
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "0 ok, 2 failed: a, b\n");
    assert_eq!(docker_calls(&log), Vec::<String>::new());
}

/// D29: `config_file` loads the service list from anywhere, and relative
/// service paths then start from its folder. Nothing is read from the config
/// dir's `config.yaml`.
#[test]
fn config_file_in_a_repo() {
    let mut isa = isanager();
    let repo = isa.root.path().join("repo");
    std::fs::create_dir_all(repo.join("abc")).unwrap();
    std::fs::write(
        repo.join("isanager.yaml"),
        "services:\n  - code: abc\n    path: abc\n",
    )
    .unwrap();
    isa.write_ini("[logging]\nlevel = debug\n[services]\nconfig_file = ${REPO}/isanager.yaml\n")
        .write_config("this would not parse: [");
    isa.env("REPO", &repo);
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "1 ok\n");
    let file = repo.join("isanager.yaml");
    assert!(
        stderr.contains(&format!("config_file: {}\n", file.display())),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "base_dir: {} (folder of config_file)\n",
            repo.display()
        )),
        "{stderr}"
    );
    let dir = repo.join("abc").canonicalize().unwrap();
    assert_eq!(
        docker_calls(&log),
        vec![format!("{}: compose up -d", dir.display())]
    );
}

/// D29: `base_dir` wins over the folder of `config_file`.
#[test]
fn base_dir_wins_over_config_file_folder() {
    let mut isa = isanager();
    let repo = isa.root.path().join("repo");
    let base = isa.root.path().join("base");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(base.join("abc")).unwrap();
    std::fs::write(
        repo.join("isanager.yaml"),
        "services:\n  - code: abc\n    path: abc\n",
    )
    .unwrap();
    isa.write_ini(&format!(
        "[services]\nconfig_file = {}\nbase_dir = {}\n",
        repo.join("isanager.yaml").display(),
        base.display()
    ));
    let log = log_docker_calls(&mut isa);
    let (code, _, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    let dir = base.join("abc").canonicalize().unwrap();
    assert_eq!(
        docker_calls(&log),
        vec![format!("{}: compose up -d", dir.display())]
    );
}

/// D29: a relative `config_file` and a missing one both exit 2.
#[test]
fn invalid_or_missing_config_file_exits_2() {
    let mut isa = isanager();
    isa.write_ini("[services]\nconfig_file = isanager.yaml\n");
    let (code, _, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("invalid config_file 'isanager.yaml' in "),
        "{stderr}"
    );

    let mut isa = isanager();
    let missing = isa.root.path().join("nope.yaml");
    isa.write_ini(&format!(
        "[services]\nconfig_file = {}\n",
        missing.display()
    ));
    let (code, _, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!("{} not found", missing.display())),
        "{stderr}"
    );
}

/// D30: `priority` orders multi-service runs: lower first and services
/// without one last when starting, the reverse when stopping. Ties keep
/// config order, and explicit codes and groups are ordered too.
#[test]
fn priority_orders_runs() {
    let yaml = |root: &Path| {
        let services: Vec<String> = [("app", ""), ("db", "1"), ("web", "2"), ("traefik", "1")]
            .into_iter()
            .map(|(code, priority)| {
                std::fs::create_dir_all(root.join(code)).unwrap();
                let priority = if priority.is_empty() {
                    String::new()
                } else {
                    format!("    priority: {priority}\n")
                };
                format!(
                    "  - code: {code}\n    group: g\n    path: {}\n{priority}",
                    root.join(code).display()
                )
            })
            .collect();
        format!("services:\n{}", services.concat())
    };
    let rows: [(&[&str], &[&str]); 4] = [
        (&["up", "-a"], &["db", "traefik", "web", "app"]),
        (&["down", "-a"], &["app", "web", "db", "traefik"]),
        (&["up", "app", "db"], &["db", "app"]),
        (&["recreate", "g", "-g"], &["db", "traefik", "web", "app"]),
    ];
    for (args, expected) in rows {
        let mut isa = isanager();
        let root = isa.root.path().join("srv");
        isa.write_config(&yaml(&root));
        let log = log_docker_calls(&mut isa);
        let (code, _, stderr) = run(&mut isa, args);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        let root = root.canonicalize().unwrap();
        let dirs: Vec<String> = docker_calls(&log)
            .iter()
            .filter_map(|line| line.split(": ").next())
            .map(|dir| {
                dir.trim_start_matches(&format!("{}/", root.display()))
                    .to_owned()
            })
            .collect();
        assert_eq!(dirs, expected, "{args:?}");
    }
}

/// D30: a priority that is not an integer stops the run with exit 2.
#[test]
fn non_integer_priority_exits_2() {
    let mut isa = isanager();
    isa.write_config("services:\n  - code: abc\n    path: /srv/abc\n    priority: first\n");
    let (code, _, stderr) = run(&mut isa, &["up", "abc"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains("service 1 `priority` must be an integer"),
        "{stderr}"
    );
}

/// The dummy binary a fake release contains.
const NEW_BINARY: &str = "#!/bin/sh\necho new isanager\n";

/// Fills `<root>/release` with what the fake curl serves for a release
/// `tag`: GitHub's `latest` answer, the tarball holding [`NEW_BINARY`] and
/// its `.sha256` (made with the real `tar` and `sha256sum`). Returns the
/// directory, to pass as `FAKE_CURL_DIR`.
fn fake_release(isa: &Isanager, tag: &str) -> PathBuf {
    let dir = isa.root.path().join("release");
    let staging = isa.root.path().join("staging");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(dir.join("latest"), format!("{{\"tag_name\":\"{tag}\"}}")).unwrap();
    std::fs::write(staging.join("isanager"), NEW_BINARY).unwrap();
    let asset = format!("isanager-{tag}-x86_64-unknown-linux-gnu.tar.gz");
    let tar = Command::new("tar")
        .args(["-czf", &asset, "-C"])
        .arg(&staging)
        .arg("isanager")
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(tar.success());
    let sum = Command::new("sha256sum")
        .arg(&asset)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(sum.status.success());
    std::fs::write(dir.join(format!("{asset}.sha256")), sum.stdout).unwrap();
    dir
}

/// Runs `self-update` on a copy of the binary against `release`. Returns
/// (exit code, stdout, stderr, curl calls).
fn self_update(isa: &mut Isanager, release: &Path) -> (Option<i32>, String, String, Vec<String>) {
    let log = isa.root.path().join("curl.log");
    isa.env("FAKE_CURL_DIR", release).env("FAKE_CURL_LOG", &log);
    let (code, stdout, stderr) = run(isa, &["self-update"]);
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    (code, stdout, stderr, calls)
}

/// D31: a newer release replaces the binary, without any config.
#[test]
fn self_update_installs_a_newer_release() {
    if std::env::consts::ARCH != "x86_64" {
        return;
    }
    let mut isa = isanager_copy();
    let release = fake_release(&isa, "v99.0.0");
    let (code, stdout, stderr, calls) = self_update(&mut isa, &release);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        format!(
            "isanager updated from {} to 99.0.0\n",
            env!("CARGO_PKG_VERSION")
        )
    );
    assert_eq!(
        std::fs::read_to_string(isa.binary_copy()).unwrap(),
        NEW_BINARY
    );
    assert_eq!(calls.len(), 3, "{calls:?}");
    // The temp dir is cleaned up.
    let tmp = std::fs::read_dir(isa.root.path().join("tmp"))
        .unwrap()
        .count();
    assert_eq!(tmp, 0);
}

/// D31: the same version downloads nothing.
#[test]
fn self_update_when_up_to_date() {
    let mut isa = isanager_copy();
    let release = fake_release(&isa, &format!("v{}", env!("CARGO_PKG_VERSION")));
    let (code, stdout, stderr, calls) = self_update(&mut isa, &release);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        format!("isanager {} is up to date\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(calls.len(), 1, "{calls:?}");
}

/// D31: a checksum that does not match leaves the binary alone.
#[test]
fn self_update_checksum_mismatch() {
    if std::env::consts::ARCH != "x86_64" {
        return;
    }
    let mut isa = isanager_copy();
    let release = fake_release(&isa, "v99.0.0");
    let asset = "isanager-v99.0.0-x86_64-unknown-linux-gnu.tar.gz";
    std::fs::write(
        release.join(format!("{asset}.sha256")),
        format!("{}  {asset}\n", "0".repeat(64)),
    )
    .unwrap();
    let before = std::fs::read(isa.binary_copy()).unwrap();
    let (code, stdout, stderr, _) = self_update(&mut isa, &release);
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("self-update failed: checking the checksum: "),
        "{stderr}"
    );
    assert_eq!(std::fs::read(isa.binary_copy()).unwrap(), before);
}

/// D31: a folder it cannot write to gives the sudo hint.
#[test]
fn self_update_without_permission_suggests_sudo() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::consts::ARCH != "x86_64" {
        return;
    }
    let mut isa = isanager_copy();
    let release = fake_release(&isa, "v99.0.0");
    let bin = isa.root.path().join("bin");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (code, _, stderr, _) = self_update(&mut isa, &release);
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert!(
        stderr.starts_with(&format!("cannot replace {}: ", isa.binary_copy().display())),
        "{stderr}"
    );
    assert!(
        stderr.ends_with(", run: sudo isanager self-update\n"),
        "{stderr}"
    );
}

/// D31: `self-update` takes no targets or flags.
#[test]
fn self_update_rejects_targets_and_flags() {
    for args in [
        &["self-update", "abc"][..],
        &["self-update", "-a"],
        &["self-update", "-f"],
    ] {
        let mut isa = isanager_copy();
        let (code, stdout, stderr) = run(&mut isa, args);
        assert_eq!(code, Some(2), "{args:?}");
        assert_eq!(stdout, "");
        assert_eq!(
            stderr, "self-update takes no targets or flags\n",
            "{args:?}"
        );
    }
}

/// Writes a config with an enabled service `on` and a disabled service
/// `off` (both in group `g`, with existing folders), and returns the root of
/// their folders. `off_extra` is appended to the disabled entry.
fn write_disabled_config(isa: &Isanager, off_extra: &str) -> PathBuf {
    let root = isa.root.path().join("srv");
    for code in ["on", "off"] {
        std::fs::create_dir_all(root.join(code)).unwrap();
    }
    isa.write_config(&format!(
        "services:\n  - code: on\n    group: g\n    path: {on}\n  - code: off\n    name: Off\n    group: g\n    path: {off}\n    disabled: true\n{off_extra}",
        on = root.join("on").display(),
        off = root.join("off").display(),
    ));
    root
}

/// D32: a disabled service is ignored like it is not in the file.
#[test]
fn disabled_services_are_ignored() {
    // `up -a` and `-g` run only the enabled service.
    for args in [&["up", "-a"][..], &["up", "g", "-g"]] {
        let mut isa = isanager();
        let root = write_disabled_config(&isa, "");
        let log = log_docker_calls(&mut isa);
        let (code, stdout, stderr) = run(&mut isa, args);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        assert_eq!(stdout, "1 ok\n", "{args:?}");
        let on = root.join("on").canonicalize().unwrap();
        assert_eq!(
            docker_calls(&log),
            vec![format!("{}: compose up -d", on.display())],
            "{args:?}"
        );
    }
    // `status` does not list it.
    let mut isa = isanager();
    write_disabled_config(&isa, "");
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let (code, stdout, _) = run_status(&mut isa);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("on "), "{stdout}");
    assert!(!stdout.contains("Off"), "{stdout}");
    // Naming it is like naming an unknown code.
    let mut isa = isanager();
    write_disabled_config(&isa, "");
    let (code, _, stderr) = run(&mut isa, &["up", "off"]);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains("Service code 'off' does not exist"),
        "{stderr}"
    );
}

/// D32: a group made only of disabled services does not exist, and a config
/// where every service is disabled has no services.
#[test]
fn only_disabled_services() {
    let mut isa = isanager();
    isa.write_config(
        "services:\n  - {code: a, group: old, path: /x, disabled: true}\n  - {code: b, path: /y}\n",
    );
    let (code, _, stderr) = run(&mut isa, &["up", "old", "-g"]);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains("Service group 'old' does not exist"),
        "{stderr}"
    );

    let mut isa = isanager();
    isa.write_config("services:\n  - {code: a, path: /x, disabled: true}\n");
    let (code, _, stderr) = run(&mut isa, &["up", "-a"]);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains("Config `services` are required"),
        "{stderr}"
    );
}

/// D32: each disabled service is mentioned at debug.
#[test]
fn disabled_services_logged_at_debug() {
    let mut isa = isanager();
    write_disabled_config(&isa, "");
    isa.write_ini("[logging]\nlevel = debug\n");
    let (_, _, stderr) = run(&mut isa, &["up", "-a"]);
    assert!(
        stderr.contains("ignoring disabled service Off\n"),
        "{stderr}"
    );
}

/// D33: `check-disabled` shows the disabled services and fails when one
/// still runs.
#[test]
fn check_disabled_reports_running_services() {
    let mut isa = isanager();
    write_disabled_config(&isa, "");
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let (code, stdout, stderr) = run(&mut isa, &["check-disabled"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stdout.starts_with("NAME"), "{stdout}");
    assert!(stdout.contains("Off"), "{stdout}");
    assert!(!stdout.contains("\non "), "{stdout}");
    assert!(
        stdout.ends_with("\n1 disabled service is running: Off\n"),
        "{stdout}"
    );

    let mut isa = isanager();
    write_disabled_config(&isa, "");
    isa.env("FAKE_DOCKER_STDOUT", "");
    let (code, stdout, stderr) = run(&mut isa, &["check-disabled"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stdout.ends_with("\nno disabled service is running\n"),
        "{stdout}"
    );
}

/// D33: no disabled services, and arguments it does not take.
#[test]
fn check_disabled_edge_cases() {
    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    let (code, stdout, _) = run(&mut isa, &["check-disabled"]);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "no disabled services\n");

    // Every service disabled is fine for check-disabled.
    let mut isa = isanager();
    isa.write_config("services:\n  - {code: a, path: /nonexistent/x, disabled: true}\n");
    let (code, stdout, _) = run(&mut isa, &["check-disabled"]);
    assert_eq!(code, Some(1));
    assert!(stdout.ends_with("1 could not be checked: a\n"), "{stdout}");

    let mut isa = isanager();
    isa.write_config(MINIMAL_CONFIG);
    let (code, _, stderr) = run(&mut isa, &["check-disabled", "abc"]);
    assert_eq!(code, Some(2));
    assert!(
        stderr.contains("check-disabled takes no targets or flags"),
        "{stderr}"
    );
}

/// The saved list of `suspend` under the fake `HOME` (D34).
fn saved_list(isa: &Isanager) -> PathBuf {
    isa.home_dir().join(".local/state/isanager/suspended")
}

/// Writes a config with `a` (priority 1) and `b` (no priority), both with
/// existing folders, and returns their root.
fn write_suspend_config(isa: &Isanager) -> PathBuf {
    let root = isa.root.path().join("srv");
    for code in ["a", "b"] {
        std::fs::create_dir_all(root.join(code)).unwrap();
    }
    isa.write_config(&format!(
        "services:\n  - code: a\n    path: {}\n    priority: 1\n  - code: b\n    path: {}\n",
        root.join("a").display(),
        root.join("b").display()
    ));
    root.canonicalize().unwrap()
}

/// The folders (relative to `root`) of the docker calls containing `what`.
fn calls_for(log: &Path, root: &Path, what: &str) -> Vec<String> {
    docker_calls(log)
        .iter()
        .filter(|line| line.contains(what))
        .filter_map(|line| line.split(": ").next())
        .map(|dir| {
            dir.trim_start_matches(&format!("{}/", root.display()))
                .to_owned()
        })
        .collect()
}

/// D34: `suspend` saves the running services, then stops every service in
/// stop order.
#[test]
fn suspend_saves_and_stops() {
    let mut isa = isanager();
    let root = write_suspend_config(&isa);
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["suspend"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stdout.starts_with("saved 2 running services: a, b\n"),
        "{stdout}"
    );
    assert!(stdout.ends_with("2 ok\n"), "{stdout}");
    assert_eq!(std::fs::read_to_string(saved_list(&isa)).unwrap(), "a\nb\n");
    assert_eq!(calls_for(&log, &root, "compose down"), ["b", "a"]);
}

/// D34: with nothing running, `suspend` keeps the saved list and stops
/// nothing.
#[test]
fn suspend_with_nothing_running() {
    let mut isa = isanager();
    let root = write_suspend_config(&isa);
    let saved = saved_list(&isa);
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "old\n").unwrap();
    isa.env("FAKE_DOCKER_STDOUT", "");
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["suspend"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("nothing is running: the saved list is kept and nothing is stopped"),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "old\n");
    assert_eq!(calls_for(&log, &root, "compose down"), Vec::<String>::new());
}

/// D34: `resume` starts the saved services in start order, skips codes that
/// are gone, and deletes the list.
#[test]
fn resume_starts_the_saved_services() {
    let mut isa = isanager();
    let root = write_suspend_config(&isa);
    let saved = saved_list(&isa);
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "b\na\ngone\n").unwrap();
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "2 ok\n");
    assert!(
        stderr.contains("gone from the saved list is not in config.yaml or is disabled, skipped"),
        "{stderr}"
    );
    assert_eq!(calls_for(&log, &root, "compose up"), ["a", "b"]);
    assert!(!saved.exists());
}

/// D34: services that fail to start stay in the list.
#[test]
fn resume_keeps_failed_services() {
    let mut isa = isanager();
    write_suspend_config(&isa);
    let saved = saved_list(&isa);
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "b\na\n").unwrap();
    isa.env("FAKE_DOCKER_EXIT", "1");
    let (code, stdout, _) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "0 ok, 2 failed: a, b\n");
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "a\nb\n");
}

/// D34: nothing saved, and arguments they do not take.
#[test]
fn suspend_resume_edge_cases() {
    let mut isa = isanager();
    write_suspend_config(&isa);
    let (code, stdout, _) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "nothing to resume\n");

    for command in ["suspend", "resume"] {
        let mut isa = isanager();
        write_suspend_config(&isa);
        let (code, _, stderr) = run(&mut isa, &[command, "-a"]);
        assert_eq!(code, Some(2), "{command}");
        assert!(
            stderr.contains(&format!("{command} takes no targets or flags")),
            "{stderr}"
        );
    }
}

/// D34: a service whose state cannot be read is not saved, the others are,
/// and the run exits 1.
#[test]
fn suspend_with_an_unreadable_service() {
    let mut isa = isanager();
    let root = isa.root.path().join("srv");
    std::fs::create_dir_all(root.join("a")).unwrap();
    isa.write_config(&format!(
        "services:\n  - code: a\n    path: {}\n  - code: lost\n    path: /nonexistent/isanager-lost\n",
        root.join("a").display()
    ));
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let (code, stdout, stderr) = run(&mut isa, &["suspend"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("cannot read the state of lost, it is not saved"),
        "{stderr}"
    );
    assert!(
        stdout.starts_with("saved 1 running service: a\n"),
        "{stdout}"
    );
    assert_eq!(std::fs::read_to_string(saved_list(&isa)).unwrap(), "a\n");
}

/// D34: a saved list whose services are all gone is cleared.
#[test]
fn resume_with_only_unknown_codes() {
    let mut isa = isanager();
    write_suspend_config(&isa);
    let saved = saved_list(&isa);
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "gone\n").unwrap();
    let (code, stdout, stderr) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "nothing to resume\n");
    assert!(!saved.exists());
}

/// D34: `suspend` refuses a config where a service has no code, before
/// anything is stopped or saved.
#[test]
fn suspend_requires_codes() {
    let mut isa = isanager();
    let root = write_suspend_config(&isa);
    isa.write_config(&format!(
        "services:\n  - code: a\n    path: {}\n  - name: NoCode\n    path: {}\n",
        root.join("a").display(),
        root.join("b").display()
    ));
    isa.env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["suspend"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.contains("Service `code` is required"), "{stderr}");
    assert!(!saved_list(&isa).exists());
    assert_eq!(docker_calls(&log), Vec::<String>::new());
}

/// D34: a saved code shared by several services starts all of them, like
/// `up <code>` (D14).
#[test]
fn resume_starts_every_service_with_the_code() {
    let mut isa = isanager();
    let root = isa.root.path().join("srv");
    for dir in ["one", "two"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    isa.write_config(&format!(
        "services:\n  - code: dup\n    path: {}\n  - code: DUP\n    path: {}\n",
        root.join("one").display(),
        root.join("two").display()
    ));
    let saved = saved_list(&isa);
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "dup\nDUP\n").unwrap();
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "2 ok\n");
    let root = root.canonicalize().unwrap();
    assert_eq!(calls_for(&log, &root, "compose up"), ["one", "two"]);
}

/// D34: a state dir that cannot be created stops `suspend` before anything
/// is stopped.
#[test]
fn suspend_cannot_save() {
    let mut isa = isanager();
    let root = write_suspend_config(&isa);
    let blocker = isa.root.path().join("not-a-dir");
    std::fs::write(&blocker, "").unwrap();
    isa.env("XDG_STATE_HOME", &blocker)
        .env("FAKE_DOCKER_STDOUT", RUNNING_PS);
    let log = log_docker_calls(&mut isa);
    let (code, stdout, stderr) = run(&mut isa, &["suspend"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.contains("cannot save "), "{stderr}");
    assert_eq!(calls_for(&log, &root, "compose down"), Vec::<String>::new());
}

/// D34: a saved list that cannot be read, or cannot be deleted after a
/// successful `resume`, exits 1.
#[test]
fn resume_list_errors() {
    use std::os::unix::fs::PermissionsExt;
    // The list is a directory: it cannot be read.
    let mut isa = isanager();
    write_suspend_config(&isa);
    std::fs::create_dir_all(saved_list(&isa)).unwrap();
    let (code, _, stderr) = run(&mut isa, &["resume"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("cannot read "), "{stderr}");

    // The state dir is read only: the list cannot be deleted afterwards.
    let mut isa = isanager();
    write_suspend_config(&isa);
    let saved = saved_list(&isa);
    let state = saved.parent().unwrap().to_owned();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(&saved, "a\n").unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (code, stdout, stderr) = run(&mut isa, &["resume"]);
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(stdout, "1 ok\n");
    assert!(stderr.contains("cannot update "), "{stderr}");
}

/// D34: without a state dir, `suspend` and `resume` exit 2.
#[test]
fn suspend_without_state_dir() {
    for command in ["suspend", "resume"] {
        let mut isa = isanager();
        write_suspend_config(&isa);
        isa.env("HOME", "");
        let (code, _, stderr) = run(&mut isa, &[command]);
        assert_eq!(code, Some(2), "{command}: {stderr}");
        assert!(
            stderr.contains("cannot find the state directory: set XDG_STATE_HOME or HOME"),
            "{command}: {stderr}"
        );
    }
}

/// D33, D27: a table `check-disabled` cannot write is an error, exit 1.
#[test]
fn check_disabled_write_error() {
    let mut isa = isanager();
    write_disabled_config(&isa, "");
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    isa.stdout(full);
    let (code, _, stderr) = run(&mut isa, &["check-disabled"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("cannot write the status table"), "{stderr}");
}

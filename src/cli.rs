//! Command line parsing (Part 1).
//!
//! Mirrors `Config.load_args` in the Python reference: a positional command,
//! zero or more targets and the boolean flags `-g`, `-a` and `-f`, each with a
//! negated long form (`--no-group`, ...) where the last one wins. Targets are
//! lowercased after parsing. Help, version and parse errors follow
//! `docs/decisions.md` D2, and abbreviated long options are rejected (D16).

use std::ffi::OsString;

use clap::{Parser, ValueEnum};

/// The command to run on the resolved services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Command {
    Up,
    Down,
    Update,
    Recreate,
    Logs,
    Status,
    /// Replace isanager with the latest release (`docs/decisions.md` D31).
    SelfUpdate,
    /// Show whether services with `disabled: true` still run (D33).
    CheckDisabled,
    /// Save the running services, then stop every service (D34).
    Suspend,
    /// Start the services saved by `suspend` (D34).
    Resume,
}

/// Parsed and normalised command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub command: Command,
    /// Service codes, or group names with `group`, lowercased.
    pub targets: Vec<String>,
    pub group: bool,
    pub all: bool,
    pub follow: bool,
}

impl Cli {
    /// True when `status` runs without targets and without `group`: it then
    /// lists every service (Python's `lists_all_by_default`). `status -g`
    /// without targets is not covered and fails validation.
    #[must_use]
    pub fn lists_all_by_default(&self) -> bool {
        self.command == Command::Status && self.targets.is_empty() && !self.group
    }
}

/// Parses the process arguments, including the program name.
///
/// Help (`-h`), version (`-V`) and parse errors are returned as a
/// [`clap::Error`]; its `exit_code()` is 0 for help and version and 2 for
/// errors (`docs/decisions.md` D2).
///
/// # Errors
///
/// Returns the clap error for help, version or invalid arguments.
pub fn parse<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let raw = RawCli::try_parse_from(args)?;
    Ok(Cli {
        command: raw.command,
        targets: raw.targets.iter().map(|t| t.to_lowercase()).collect(),
        group: raw.group,
        all: raw.all,
        follow: raw.follow,
    })
}

/// The clap view of the arguments. Each flag has a hidden negated twin; the
/// two override each other, so the last one on the command line wins and
/// only the positive field has to be read. `args_override_self` lets a flag
/// be repeated (`-g -g`), which argparse accepts.
#[derive(Debug, Parser)]
#[command(
    name = "isanager",
    version,
    about = "Manage your docker compose services",
    args_override_self = true
)]
#[allow(clippy::struct_excessive_bools)] // the negated twins are clap plumbing
struct RawCli {
    /// The command to run
    #[arg(value_enum)]
    command: Command,

    /// The services or groups the command will be executed on
    // argparse treats `-1` as a positional because no option looks like a
    // number, and integer codes are valid (D5).
    #[arg(allow_negative_numbers = true)]
    targets: Vec<String>,

    /// True if target is a group
    #[arg(short, long, overrides_with = "no_group")]
    group: bool,
    #[arg(long, hide = true, overrides_with = "group")]
    no_group: bool,

    /// Target all services
    #[arg(short, long, overrides_with = "no_all")]
    all: bool,
    #[arg(long, hide = true, overrides_with = "all")]
    no_all: bool,

    /// Follow log output, only with logs
    #[arg(short, long, overrides_with = "no_follow")]
    follow: bool,
    #[arg(long, hide = true, overrides_with = "follow")]
    no_follow: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected outcome of a parse: the normalised CLI, or the exit code of
    /// the clap error.
    type Expected = Result<Cli, i32>;

    #[allow(clippy::unnecessary_wraps)] // reads as `ok(..)` next to `Err(..)` rows
    fn ok(command: Command, targets: &[&str], group: bool, all: bool, follow: bool) -> Expected {
        Ok(Cli {
            command,
            targets: targets.iter().map(ToString::to_string).collect(),
            group,
            all,
            follow,
        })
    }

    fn check(rows: &[(&[&str], Expected)]) {
        for (args, expected) in rows {
            let argv = std::iter::once("isanager").chain(args.iter().copied());
            let actual = parse(argv).map_err(|e| e.exit_code());
            assert_eq!(&actual, expected, "args: {args:?}");
        }
    }

    use Command::{Down, Logs, Recreate, Status, Up, Update};
    const F: bool = false;
    const T: bool = true;

    /// One row per case of `test_config_to_dict` in `tests/test_config.py`
    /// (argument half only, the config half belongs to Part 3). Python turns
    /// parse errors into `command: None`; Rust exits 2 instead (D2).
    #[test]
    fn python_test_config_to_dict_args() {
        check(&[
            (&["up", "abc"], ok(Up, &["abc"], F, F, F)),
            (&["down", "abc", "-g"], ok(Down, &["abc"], T, F, F)),
            (&["down", "abc", "--group"], ok(Down, &["abc"], T, F, F)),
            (&["update"], ok(Update, &[], F, F, F)),
            (&["update", "-a"], ok(Update, &[], F, T, F)),
            (&["update", "--all"], ok(Update, &[], F, T, F)),
            (&["update", "-g", "-a"], ok(Update, &[], T, T, F)),
            (
                &["update", "abc", "-g", "-a"],
                ok(Update, &["abc"], T, T, F),
            ),
            (&["recreate", "abc"], ok(Recreate, &["abc"], F, F, F)),
            (&["-g", "-a"], Err(2)),
            (&["-g"], Err(2)),
            (&["-a"], Err(2)),
            (&[], Err(2)),
            (&["up", "abc"], ok(Up, &["abc"], F, F, F)),
            (&["up", "abc"], ok(Up, &["abc"], F, F, F)),
            (
                &["update", "abc", "DEF"],
                ok(Update, &["abc", "def"], F, F, F),
            ),
            (&["up", "g1", "g2", "-g"], ok(Up, &["g1", "g2"], T, F, F)),
            (&["logs", "abc"], ok(Logs, &["abc"], F, F, F)),
            (&["logs", "abc", "-f"], ok(Logs, &["abc"], F, F, T)),
            (&["status"], ok(Status, &[], F, F, F)),
        ]);
    }

    #[test]
    fn negated_flags_last_one_wins() {
        check(&[
            (&["up", "-g", "--no-group"], ok(Up, &[], F, F, F)),
            (&["up", "--no-group", "-g"], ok(Up, &[], T, F, F)),
            (&["up", "-a", "--no-all"], ok(Up, &[], F, F, F)),
            (&["up", "--no-all", "--all"], ok(Up, &[], F, T, F)),
            (
                &["logs", "x", "-f", "--no-follow"],
                ok(Logs, &["x"], F, F, F),
            ),
            (
                &["logs", "x", "--no-follow", "-f"],
                ok(Logs, &["x"], F, F, T),
            ),
            (&["up", "--no-group"], ok(Up, &[], F, F, F)),
            // Repeating a flag is accepted, as in argparse.
            (&["up", "-g", "-g"], ok(Up, &[], T, F, F)),
            (&["up", "--group", "--group"], ok(Up, &[], T, F, F)),
            (&["up", "-a", "--all"], ok(Up, &[], F, T, F)),
            (&["logs", "x", "-ff"], ok(Logs, &["x"], F, F, T)),
            (&["up", "--no-group", "--no-group"], ok(Up, &[], F, F, F)),
            (&["up", "--no-all", "--no-all", "-a"], ok(Up, &[], F, T, F)),
        ]);
    }

    #[test]
    fn flag_positions_and_forms() {
        check(&[
            (&["up", "-g", "grp"], ok(Up, &["grp"], T, F, F)),
            (&["-g", "up", "grp"], ok(Up, &["grp"], T, F, F)),
            // Python rejects targets after a flag that follows targets (D17).
            (&["up", "a", "-g", "b"], ok(Up, &["a", "b"], T, F, F)),
            // Negative numbers are targets, as in argparse (D5 codes).
            (&["up", "-1"], ok(Up, &["-1"], F, F, F)),
            (&["up", "-1.5", "-g"], ok(Up, &["-1.5"], T, F, F)),
            (&["up", "-ga"], ok(Up, &[], T, T, F)),
            (&["up", "--", "-x"], ok(Up, &["-x"], F, F, F)),
            (&["up", "ÀBC"], ok(Up, &["àbc"], F, F, F)),
        ]);
    }

    #[test]
    fn invalid_arguments_exit_2() {
        check(&[
            (&["UP", "abc"], Err(2)),
            (&["start", "abc"], Err(2)),
            (&["up", "--bogus"], Err(2)),
            (&["up", "-x"], Err(2)),
            // Abbreviated long options are rejected (docs/decisions.md D16).
            (&["up", "--gr"], Err(2)),
            (&["up", "--a"], Err(2)),
            (&["up", "--no-g"], Err(2)),
            (&["up", "--group=true"], Err(2)),
        ]);
    }

    #[test]
    fn help_and_version_exit_0() {
        check(&[
            (&["-h"], Err(0)),
            (&["--help"], Err(0)),
            (&["up", "--help"], Err(0)),
            (&["-V"], Err(0)),
            (&["--version"], Err(0)),
        ]);
    }

    /// D31: `self-update` is a command like the others.
    #[test]
    fn self_update_command() {
        assert_eq!(
            parse(["isanager", "self-update"]).unwrap(),
            Cli {
                command: Command::SelfUpdate,
                targets: Vec::new(),
                group: false,
                all: false,
                follow: false,
            }
        );
        let help = parse(["isanager", "--help"]).unwrap_err().to_string();
        assert!(help.contains("self-update"), "{help}");
    }

    #[test]
    fn help_texts_match_python_and_hide_negations() {
        let help = parse(["isanager", "--help"]).unwrap_err().to_string();
        for text in [
            "Manage your docker compose services",
            "The command to run",
            "The services or groups the command will be executed on",
            "True if target is a group",
            "Target all services",
            "Follow log output, only with logs",
        ] {
            assert!(help.contains(text), "missing {text:?} in:\n{help}");
        }
        assert!(!help.contains("--no-"), "negations not hidden:\n{help}");
    }

    #[test]
    fn lists_all_by_default() {
        let cases: [(&[&str], bool); 7] = [
            (&["status"], true),
            (&["status", "-a"], true),
            (&["status", "-f"], true),
            (&["status", "-g"], false),
            (&["status", "abc"], false),
            (&["status", "g1", "-g"], false),
            (&["up"], false),
        ];
        for (args, expected) in cases {
            let cli = parse(std::iter::once("isanager").chain(args.iter().copied())).unwrap();
            assert_eq!(cli.lists_all_by_default(), expected, "args: {args:?}");
        }
    }
}

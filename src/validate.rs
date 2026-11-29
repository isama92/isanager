//! Validation of the command line against `config.yaml` (Part 4).
//!
//! Mirrors `Config.verify` in the Python reference: the rules run in Python's
//! order and the first one that fails is returned. Validation is pure: it
//! only reads the CLI and the config, because `name` already defaults to
//! `code` at load time (`docs/decisions.md` D6). A failure exits 2 (D11).
//!
//! Python's rule 1 (`Command is required`) has no counterpart here: the
//! command is a required positional, so a missing one is already a parse
//! error that exits 2 (D2).

use thiserror::Error;

use crate::cli::{Cli, Command};
use crate::config::Config;

/// The first rule the command line breaks. Each message is copied from
/// Python. Targets are reported lowercased, as Python logs them.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    /// Rule 2.
    #[error("Logs only works with a single service")]
    LogsSingleService,
    /// Rule 3.
    #[error("Follow can only be used with logs")]
    FollowWithoutLogs,
    /// Rule 4.
    #[error("Target is required")]
    TargetRequired,
    /// Rule 5.
    #[error("Is all cannot be used with target")]
    AllWithTargets,
    /// Rule 6.
    #[error("Is group and is all together are not allowed")]
    GroupWithAll,
    /// Rule 7.
    #[error("Config `services` are required")]
    ServicesRequired,
    /// Rule 8.
    #[error("Service `code` is required")]
    CodeRequired,
    /// Rule 9.
    #[error("Service `path` is required")]
    PathRequired,
    /// Rule 10, without `-g`.
    #[error("Service code '{0}' does not exist")]
    CodeNotFound(String),
    /// Rule 10, with `-g`.
    #[error("Service group '{0}' does not exist")]
    GroupNotFound(String),
}

/// Checks the command line against the config and returns the first broken
/// rule.
///
/// # Errors
///
/// The [`ValidationError`] of the first rule that fails.
pub fn validate(cli: &Cli, config: &Config) -> Result<(), ValidationError> {
    if cli.command == Command::Logs && (cli.group || cli.all || cli.targets.len() != 1) {
        return Err(ValidationError::LogsSingleService);
    }
    if cli.follow && cli.command != Command::Logs {
        return Err(ValidationError::FollowWithoutLogs);
    }
    if cli.targets.is_empty() && !cli.all && !cli.lists_all_by_default() {
        return Err(ValidationError::TargetRequired);
    }
    if !cli.targets.is_empty() && cli.all {
        return Err(ValidationError::AllWithTargets);
    }
    if cli.group && cli.all {
        return Err(ValidationError::GroupWithAll);
    }
    validate_config(config)?;
    if !cli.all {
        let unknown = cli.targets.iter().find(|target| {
            !config
                .services
                .iter()
                .any(|service| service.matches(target, cli.group))
        });
        if let Some(target) = unknown {
            return Err(if cli.group {
                ValidationError::GroupNotFound(target.clone())
            } else {
                ValidationError::CodeNotFound(target.clone())
            });
        }
    }
    Ok(())
}

/// The rules about `config.yaml` alone (Python's rules 6 to 8): at least one
/// service, and each with a `code` and a `path`. Also used by `suspend` and
/// `resume`, which take no targets (`docs/decisions.md` D34).
///
/// # Errors
///
/// The [`ValidationError`] of the first rule that fails.
pub fn validate_config(config: &Config) -> Result<(), ValidationError> {
    if config.services.is_empty() {
        return Err(ValidationError::ServicesRequired);
    }
    for service in &config.services {
        if service.code.is_none() {
            return Err(ValidationError::CodeRequired);
        }
        if service.path.is_none() {
            return Err(ValidationError::PathRequired);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use ValidationError::{
        AllWithTargets, CodeNotFound, CodeRequired, FollowWithoutLogs, GroupNotFound, GroupWithAll,
        LogsSingleService, PathRequired, ServicesRequired, TargetRequired,
    };

    /// Outcome of parsing the arguments and validating them.
    #[derive(Debug, PartialEq, Eq)]
    enum Expected {
        Valid,
        Invalid(ValidationError),
        /// clap rejects the arguments before validation (D2).
        ParseError,
    }
    use Expected::{Invalid, ParseError, Valid};

    fn check(rows: &[(&[&str], &str, Expected)]) {
        for (index, (args, yaml, expected)) in rows.iter().enumerate() {
            let config = match crate::config::parse(yaml, Path::new("config.yaml")) {
                Ok(config) => config,
                Err(err) => panic!("row {}: bad fixture {yaml:?}: {err}", index + 1),
            };
            let argv = std::iter::once("isanager").chain(args.iter().copied());
            let actual = match crate::cli::parse(argv) {
                Err(_) => ParseError,
                Ok(cli) => match validate(&cli, &config) {
                    Ok(()) => Valid,
                    Err(err) => Invalid(err),
                },
            };
            assert_eq!(
                &actual,
                expected,
                "row {}: args {args:?}, config {yaml:?}",
                index + 1
            );
        }
    }

    fn code(target: &str) -> Expected {
        Invalid(CodeNotFound(target.to_owned()))
    }

    fn group(target: &str) -> Expected {
        Invalid(GroupNotFound(target.to_owned()))
    }

    const ONE: &str = "services:\n  - {code: abc, path: /srv/abc}\n";
    const GROUPED: &str = "services:\n  - {code: abc, path: /srv/abc, group: abc}\n";
    const TWO: &str = "services:\n  - {code: abc, path: /srv/abc, group: g1}\n  - {code: def, path: /srv/def, group: g1}\n";
    const THREE: &str = "services:\n  - {code: abc, path: /srv/abc, group: g1}\n  - {code: def, path: /srv/def, group: g1}\n  - {code: ghi, path: /srv/ghi, group: g2}\n";

    /// One row per case of `test_config_verify` in `tests/test_config.py`,
    /// in the same order, each config dict written as YAML. Python only
    /// checks a bool; these rows also pin which rule fails. Python reports
    /// the four argument lists without a command as rule 1, Rust as a parse
    /// error (D2).
    #[test]
    fn python_test_config_verify() {
        check(&[
            (&["up", "abc"], ONE, Valid),                                   // 1
            (&["down", "abc", "-g"], GROUPED, Valid),                       // 2
            (&["down", "abc", "--group"], GROUPED, Valid),                  // 3
            (&["update", "-a"], ONE, Valid),                                // 4
            (&["update", "--all"], ONE, Valid),                             // 5
            (&["update"], ONE, Invalid(TargetRequired)),                    // 6
            (&["update", "-g", "-a"], ONE, Invalid(GroupWithAll)),          // 7
            (&["update", "abc", "-g", "-a"], ONE, Invalid(AllWithTargets)), // 8
            (&["recreate", "abc"], ONE, Valid),                             // 9
            (&["-g", "-a"], ONE, ParseError),                               // 10
            (&["-g"], ONE, ParseError),                                     // 11
            (&["-a"], ONE, ParseError),                                     // 12
            (&[], ONE, ParseError),                                         // 13
            (&["up", "abc"], "{}", Invalid(ServicesRequired)),              // 14
            (&["up", "abc"], "services: []", Invalid(ServicesRequired)),    // 15
            (&["update", "abc", "def"], THREE, Valid),                      // 16
            (&["up", "g1", "g2", "-g"], THREE, Valid),                      // 17
            (&["update", "abc", "xyz"], THREE, code("xyz")),                // 18
            (
                &["update", "abc", "def", "-a"],
                THREE,
                Invalid(AllWithTargets),
            ), // 19
            (&["logs", "abc"], TWO, Valid),                                 // 20
            (&["logs", "abc", "-f"], TWO, Valid),                           // 21
            (&["logs", "abc", "--follow"], TWO, Valid),                     // 22
            (&["logs"], TWO, Invalid(LogsSingleService)),                   // 23
            (&["logs", "abc", "def"], TWO, Invalid(LogsSingleService)),     // 24
            (&["logs", "g1", "-g"], TWO, Invalid(LogsSingleService)),       // 25
            (&["logs", "-a"], TWO, Invalid(LogsSingleService)),             // 26
            (&["logs", "xyz"], TWO, code("xyz")),                           // 27
            (&["up", "abc", "-f"], TWO, Invalid(FollowWithoutLogs)),        // 28
            (&["status"], TWO, Valid),                                      // 29
            (&["status", "-a"], TWO, Valid),                                // 30
            (&["status", "abc"], TWO, Valid),                               // 31
            (&["status", "g1", "-g"], TWO, Valid),                          // 32
            (&["status", "xyz"], TWO, code("xyz")),                         // 33
            (&["status", "-g"], TWO, Invalid(TargetRequired)),              // 34
            (&["status", "-f"], TWO, Invalid(FollowWithoutLogs)),           // 35
        ]);
    }

    /// Rules 8 and 9, which Python's tests never reach: each service is
    /// checked for `code` then `path`, in config order, whatever the targets.
    #[test]
    fn services_need_code_and_path() {
        check(&[
            (
                &["status"],
                "services:\n  - {path: /srv/a}\n",
                Invalid(CodeRequired),
            ),
            (
                &["status"],
                "services:\n  - {code: null, path: /a}\n",
                Invalid(CodeRequired),
            ),
            (
                &["status"],
                "services:\n  - {code: a}\n",
                Invalid(PathRequired),
            ),
            (
                &["status"],
                "services:\n  - {code: a, path: ~}\n",
                Invalid(PathRequired),
            ),
            // Service 1 fails on `path` before service 2 fails on `code`.
            (
                &["status"],
                "services:\n  - {code: a}\n  - {path: /b}\n",
                Invalid(PathRequired),
            ),
            (
                &["status"],
                "services:\n  - {code: a, path: /a}\n  - {path: /b}\n",
                Invalid(CodeRequired),
            ),
            // Every service is checked, not only the targets, and with `-a` too.
            (
                &["up", "a"],
                "services:\n  - {code: a, path: /a}\n  - {code: b}\n",
                Invalid(PathRequired),
            ),
            (
                &["up", "-a"],
                "services:\n  - {code: a}\n",
                Invalid(PathRequired),
            ),
            // A `name` is not required, and an empty string is not missing.
            (&["up", "a"], "services:\n  - {code: a, path: ''}\n", Valid),
        ]);
    }

    /// The first failing rule wins.
    #[test]
    fn rules_run_in_python_order() {
        check(&[
            (
                &["logs", "abc", "-f", "-a"],
                ONE,
                Invalid(LogsSingleService),
            ),
            (
                &["logs", "abc", "def", "-f"],
                "services: []",
                Invalid(LogsSingleService),
            ),
            (&["up", "-f"], ONE, Invalid(FollowWithoutLogs)),
            (&["up", "-g", "-f"], ONE, Invalid(FollowWithoutLogs)),
            (&["up", "-g"], "services: []", Invalid(TargetRequired)),
            (
                &["up", "abc", "-g", "-a"],
                "services: []",
                Invalid(AllWithTargets),
            ),
            (
                &["status", "-g", "-a"],
                "services: []",
                Invalid(GroupWithAll),
            ),
            (&["up", "xyz"], "services: []", Invalid(ServicesRequired)),
            (
                &["up", "xyz"],
                "services:\n  - {path: /a}\n",
                Invalid(CodeRequired),
            ),
        ]);
    }

    /// Rule 10: targets are checked in command line order, codes without
    /// `-g` and groups with it. `-a` skips the rule.
    #[test]
    fn unknown_targets() {
        let partly_grouped =
            "services:\n  - {code: a, path: /a}\n  - {code: b, path: /b, group: g}\n";
        check(&[
            (&["update", "xyz", "qqq"], THREE, code("xyz")),
            (&["update", "abc", "qqq", "xyz"], THREE, code("qqq")),
            (&["status", "g9", "-g"], THREE, group("g9")),
            (&["up", "abc", "-g"], THREE, group("abc")),
            (&["up", "g1"], THREE, code("g1")),
            (&["up", "g", "-g"], partly_grouped, Valid),
            (&["up", "a", "-g"], partly_grouped, group("a")),
            (&["up", "b", "g", "-g"], partly_grouped, group("b")),
            // `name` is display only.
            (
                &["up", "web"],
                "services:\n  - {code: a, path: /a, name: web}\n",
                code("web"),
            ),
            // Repeated targets are fine.
            (&["up", "abc", "abc"], ONE, Valid),
            (&["up", "-a"], THREE, Valid),
        ]);
    }

    /// docs/decisions.md D5: scalars are strings and codes and groups match
    /// targets case insensitively. Targets are lowercased by the CLI.
    #[test]
    fn matching_follows_d5() {
        let upper = "services:\n  - {code: ABC, path: /a, group: G1}\n";
        let numbers = "services:\n  - {code: 2024, path: /a, group: 1}\n";
        check(&[
            (&["up", "abc"], upper, Valid),
            (&["up", "ABC"], upper, Valid),
            (&["up", "g1", "-g"], upper, Valid),
            (&["up", "G1", "-g"], upper, Valid),
            (&["up", "2024"], numbers, Valid),
            (&["up", "1", "-g"], numbers, Valid),
            (
                &["up", "àbc"],
                "services:\n  - {code: ÀBC, path: /a}\n",
                Valid,
            ),
            (&["up", "XYZ"], upper, code("xyz")),
            (&["up", "G2", "-g"], upper, group("g2")),
        ]);
    }

    #[test]
    fn messages_match_python() {
        let cases = [
            (LogsSingleService, "Logs only works with a single service"),
            (FollowWithoutLogs, "Follow can only be used with logs"),
            (TargetRequired, "Target is required"),
            (AllWithTargets, "Is all cannot be used with target"),
            (GroupWithAll, "Is group and is all together are not allowed"),
            (ServicesRequired, "Config `services` are required"),
            (CodeRequired, "Service `code` is required"),
            (PathRequired, "Service `path` is required"),
            (
                CodeNotFound("xyz".to_owned()),
                "Service code 'xyz' does not exist",
            ),
            (
                GroupNotFound("g9".to_owned()),
                "Service group 'g9' does not exist",
            ),
        ];
        for (err, message) in cases {
            assert_eq!(err.to_string(), message);
        }
    }
}

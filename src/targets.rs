//! Target resolution (Part 5).
//!
//! Mirrors `Config.get_targets` in the Python reference: turns a validated
//! command line into the services the command runs on, in order. Matching
//! is case insensitive (`docs/decisions.md` D5) and a service is listed once,
//! identified by its position in `config.yaml` rather than by its fields
//! (D14). [`order_by_priority`] then puts the result in start or stop order
//! for `up`, `update`, `recreate` and `down` (D30).

use std::cmp::Reverse;

use crate::cli::Cli;
use crate::config::{Config, Service};

/// The services the command runs on, in order.
///
/// With `-a`, or `status` without targets and without `-g`, every service in
/// config order. Otherwise, for each target in command line order, every
/// service whose `code` (or `group` with `-g`) matches it, in config order,
/// skipping services already listed.
///
/// Expects a command line that passed [`crate::validate::validate`]. An
/// unknown target is not an error here, it just adds nothing.
#[must_use]
pub fn resolve<'a>(cli: &Cli, config: &'a Config) -> Vec<&'a Service> {
    if cli.all || cli.lists_all_by_default() {
        return config.services.iter().collect();
    }
    let mut resolved: Vec<&Service> = Vec::new();
    for target in &cli.targets {
        for service in &config.services {
            // Identity, not equality: two identical entries stay two (D14).
            // `matches` runs first, so the scan only happens on a match.
            if service.matches(target, cli.group)
                && !resolved.iter().any(|seen| std::ptr::eq(*seen, service))
            {
                resolved.push(service);
            }
        }
    }
    resolved
}

/// Puts `services` in priority order (`docs/decisions.md` D30). Starting:
/// lower priority first, then services without one. Stopping (`down`): the
/// exact reverse rule, services without a priority first, then higher
/// priority first. Services with the same priority keep their order.
pub fn order_by_priority(services: &mut [&Service], stop: bool) {
    if stop {
        services.sort_by_key(|service| (service.priority.is_some(), service.priority.map(Reverse)));
    } else {
        services.sort_by_key(|service| (service.priority.is_none(), service.priority));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Parses `args` and `yaml`, resolves the targets and compares their
    /// `code`s (as written in `config.yaml`) with `expected`.
    fn check(rows: &[(&[&str], &str, &[&str])]) {
        for (index, (args, yaml, expected)) in rows.iter().enumerate() {
            let config = match crate::config::parse(yaml, Path::new("config.yaml")) {
                Ok(config) => config,
                Err(err) => panic!("row {}: bad fixture {yaml:?}: {err}", index + 1),
            };
            let argv = std::iter::once("isanager").chain(args.iter().copied());
            let cli = match crate::cli::parse(argv) {
                Ok(cli) => cli,
                Err(err) => panic!("row {}: bad args {args:?}: {err}", index + 1),
            };
            if let Err(err) = crate::validate::validate(&cli, &config) {
                panic!("row {}: args {args:?} fail validation: {err}", index + 1);
            }
            let actual: Vec<&str> = resolve(&cli, &config)
                .iter()
                .map(|service| service.code.as_deref().unwrap_or("<none>"))
                .collect();
            assert_eq!(
                &actual,
                expected,
                "row {}: args {args:?}, config {yaml:?}",
                index + 1
            );
        }
    }

    const THREE: &str = "services:\n  - {code: abc, path: /srv/abc, group: g1}\n  - {code: def, path: /srv/def, group: g1}\n  - {code: ghi, path: /srv/ghi, group: g2}\n";

    /// One row per case of `test_config_get_targets` in
    /// `tests/test_config.py`, in the same order and with the same config.
    #[test]
    fn python_test_config_get_targets() {
        check(&[
            (&["update", "abc", "ghi"], THREE, &["abc", "ghi"]), // 1
            (&["update", "ghi", "abc"], THREE, &["ghi", "abc"]), // 2
            (&["update", "abc", "abc"], THREE, &["abc"]),        // 3
            (&["up", "g1", "-g"], THREE, &["abc", "def"]),       // 4
            (&["up", "g2", "g1", "-g"], THREE, &["ghi", "abc", "def"]), // 5
            (&["up", "g1", "g1", "-g"], THREE, &["abc", "def"]), // 6
            (&["up", "-a"], THREE, &["abc", "def", "ghi"]),      // 7
            (&["status"], THREE, &["abc", "def", "ghi"]),        // 8
            (&["status", "g2", "-g"], THREE, &["ghi"]),          // 9
        ]);
    }

    #[test]
    fn lists_all_and_keeps_first_occurrence() {
        check(&[
            (&["status", "-a"], THREE, &["abc", "def", "ghi"]),
            (
                &["up", "g1", "g2", "g1", "-g"],
                THREE,
                &["abc", "def", "ghi"],
            ),
            (&["up", "def", "abc", "def"], THREE, &["def", "abc"]),
        ]);
    }

    /// Two identical entries are two services (D14). Python keeps one.
    #[test]
    fn dedup_by_position_d14() {
        let twins = "services:\n  - {code: abc, path: /srv/abc}\n  - {code: abc, path: /srv/abc}\n";
        check(&[
            (&["up", "abc"], twins, &["abc", "abc"]),
            (&["up", "abc", "abc"], twins, &["abc", "abc"]),
            (&["up", "-a"], twins, &["abc", "abc"]),
        ]);
    }

    /// Matching ignores case on both sides, the config text is kept (D5).
    #[test]
    fn matching_follows_d5() {
        let mixed = "services:\n  - {code: ABC, path: /srv/abc, group: G1}\n  - {code: Def, path: /srv/def, group: g1}\n";
        check(&[
            (&["up", "abc"], mixed, &["ABC"]),
            (&["up", "ABC", "DEF"], mixed, &["ABC", "Def"]),
            (&["up", "G1", "-g"], mixed, &["ABC", "Def"]),
        ]);
    }

    /// The same `Service` values come back, not copies.
    #[test]
    fn borrows_from_the_config() {
        let config = match crate::config::parse(THREE, Path::new("config.yaml")) {
            Ok(config) => config,
            Err(err) => panic!("bad fixture: {err}"),
        };
        let cli = match crate::cli::parse(["isanager", "up", "ghi"]) {
            Ok(cli) => cli,
            Err(err) => panic!("bad args: {err}"),
        };
        let resolved = resolve(&cli, &config);
        assert_eq!(resolved.len(), 1);
        assert!(
            resolved
                .first()
                .zip(config.services.get(2))
                .is_some_and(|(a, b)| std::ptr::eq(*a, b))
        );
    }

    /// D30: services as `(code, priority)` in their current order, and the
    /// expected codes when starting and when stopping.
    #[test]
    fn orders_by_priority() {
        type Row<'a> = (&'a [(&'a str, Option<i64>)], &'a [&'a str], &'a [&'a str]);
        let rows: &[Row] = &[
            (&[], &[], &[]),
            (&[("a", None)], &["a"], &["a"]),
            (
                &[
                    ("app", None),
                    ("db", Some(1)),
                    ("web", Some(2)),
                    ("traefik", Some(1)),
                ],
                &["db", "traefik", "web", "app"],
                &["app", "web", "db", "traefik"],
            ),
            // Ties keep their order, without a priority too.
            (
                &[("b", None), ("a", None), ("y", Some(5)), ("x", Some(5))],
                &["y", "x", "b", "a"],
                &["b", "a", "y", "x"],
            ),
            (
                &[("z", Some(0)), ("neg", Some(-2)), ("big", Some(100))],
                &["neg", "z", "big"],
                &["big", "z", "neg"],
            ),
        ];
        for (index, (input, start, stop)) in rows.iter().enumerate() {
            let services: Vec<Service> = input
                .iter()
                .map(|(code, priority)| Service {
                    code: Some((*code).to_owned()),
                    priority: *priority,
                    ..Service::default()
                })
                .collect();
            for (stopping, expected) in [(false, start), (true, stop)] {
                let mut ordered: Vec<&Service> = services.iter().collect();
                order_by_priority(&mut ordered, stopping);
                let codes: Vec<&str> = ordered.iter().filter_map(|s| s.code.as_deref()).collect();
                assert_eq!(&codes, expected, "row {} stop={stopping}", index + 1);
            }
        }
    }
}

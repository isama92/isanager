//! Summarising the containers of a service (`RUST_MIGRATION.md` Part 10c).
//!
//! Mirrors `summarize` and `_uptime` in the Python `status.py`. The fields
//! are already strings, empty when docker gave something else
//! (`DECISIONS.md` D26), so none of Python's crash paths remain.

use super::ps::Container;
use crate::runner::is_python_space;

/// The STATUS column of a service that has a state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// At least one container runs.
    Up,
    /// Nothing runs and a container restarts: a crash loop is neither up
    /// nor a deliberate stop.
    Restarting,
    /// Nothing runs, including when there are no containers.
    Down,
}

impl State {
    /// The text Python prints.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Restarting => "restarting",
            Self::Down => "down",
        }
    }
}

/// The HEALTH column: the worst health among the running containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// No running container reports a known health.
    Empty,
    Healthy,
    Starting,
    Unhealthy,
}

impl Health {
    /// The text Python prints (empty for [`Health::Empty`]).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "",
            Self::Healthy => "healthy",
            Self::Starting => "starting",
            Self::Unhealthy => "unhealthy",
        }
    }
}

/// Python's `summarize` result for one service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub state: State,
    pub health: Health,
    /// Containers whose `State` is `running`.
    pub running: usize,
    /// All containers, stopped ones included.
    pub total: usize,
    /// From the first running container's `Status`, empty if none runs.
    pub uptime: String,
}

/// Python's `summarize`.
#[must_use]
pub fn summarize(containers: &[Container]) -> Summary {
    let running: Vec<&Container> = containers
        .iter()
        .filter(|container| container.state == "running")
        .collect();
    let state = if !running.is_empty() {
        State::Up
    } else if containers
        .iter()
        .any(|container| container.state == "restarting")
    {
        State::Restarting
    } else {
        State::Down
    };
    // Only running containers count. Values other than these three, and
    // the empty value, are ignored.
    let reports = |health: &str| running.iter().any(|container| container.health == health);
    let health = if reports("unhealthy") {
        Health::Unhealthy
    } else if reports("starting") {
        Health::Starting
    } else if reports("healthy") {
        Health::Healthy
    } else {
        Health::Empty
    };
    Summary {
        state,
        health,
        running: running.len(),
        total: containers.len(),
        uptime: running
            .first()
            .map_or_else(String::new, |container| uptime(&container.status)),
    }
}

/// Python's `_uptime`: `Up 3 days (healthy)` gives `3 days`.
///
/// Python applies `\s*\(.*\)\s*$`, then `^Up\s+`, where `\s` is Python
/// whitespace. Written out by hand, without a regex dependency.
fn uptime(status: &str) -> String {
    let status = strip_trailing_parenthesised(status);
    status
        .strip_prefix("Up")
        .filter(|rest| rest.starts_with(is_python_space))
        .map_or(status, |rest| rest.trim_start_matches(is_python_space))
        .to_owned()
}

/// `\s*\(.*\)\s*$` removed from `status`.
///
/// It matches only when the last character that is not whitespace is `)`.
/// `.` does not cross a newline, so the match starts at the first `(` on
/// the line of that `)`, extended back over the whitespace before it (where
/// a newline is allowed). That is the leftmost match, and the only one:
/// whatever follows it holds no `(`.
fn strip_trailing_parenthesised(status: &str) -> &str {
    let Some(inside) = status.trim_end_matches(is_python_space).strip_suffix(')') else {
        return status;
    };
    let line_start = inside.rfind('\n').map_or(0, |newline| newline + 1);
    inside
        .get(line_start..)
        .and_then(|line| line.find('('))
        .and_then(|open| inside.get(..line_start + open))
        .map_or(status, |head| head.trim_end_matches(is_python_space))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python's `_c` helper.
    fn c(state: &str, health: &str, status: &str) -> Container {
        Container {
            state: state.to_owned(),
            health: health.to_owned(),
            status: status.to_owned(),
        }
    }

    fn running() -> Container {
        c("running", "", "Up 3 hours")
    }

    fn summary(
        state: State,
        health: Health,
        running: usize,
        total: usize,
        uptime: &str,
    ) -> Summary {
        Summary {
            state,
            health,
            running,
            total,
            uptime: uptime.to_owned(),
        }
    }

    /// Python `test_summarize`: one row per case.
    #[test]
    fn python_summarize() {
        use Health::{Empty, Healthy, Starting, Unhealthy};
        use State::{Down, Restarting, Up};
        let rows = [
            (vec![], summary(Down, Empty, 0, 0, "")),
            (
                vec![c("exited", "", "Exited (0) 2 days ago")],
                summary(Down, Empty, 0, 1, ""),
            ),
            (
                vec![
                    c("exited", "", "Up 3 hours"),
                    running(),
                    c("exited", "", "Up 3 hours"),
                ],
                summary(Up, Empty, 1, 3, "3 hours"),
            ),
            (
                vec![c("running", "healthy", "Up 2 days (healthy)")],
                summary(Up, Healthy, 1, 1, "2 days"),
            ),
            (
                vec![
                    c("running", "healthy", "Up 3 hours"),
                    c("running", "unhealthy", "Up 3 hours"),
                ],
                summary(Up, Unhealthy, 2, 2, "3 hours"),
            ),
            (
                vec![
                    c("running", "healthy", "Up 3 hours"),
                    c("running", "starting", "Up 3 hours"),
                ],
                summary(Up, Starting, 2, 2, "3 hours"),
            ),
            (
                vec![c("running", "healthy", "Up 3 hours"), running()],
                summary(Up, Healthy, 2, 2, "3 hours"),
            ),
            (
                vec![c("restarting", "", "Restarting (1) 2 seconds ago")],
                summary(Restarting, Empty, 0, 1, ""),
            ),
            (
                vec![c("restarting", "", "Up 3 hours"), running()],
                summary(Up, Empty, 1, 2, "3 hours"),
            ),
            // Health of a stopped container is ignored.
            (
                vec![running(), c("exited", "unhealthy", "Up 3 hours")],
                summary(Up, Empty, 1, 2, "3 hours"),
            ),
        ];
        for (index, (containers, expected)) in rows.iter().enumerate() {
            assert_eq!(&summarize(containers), expected, "row {}", index + 1);
        }
    }

    /// Edge cases beyond the Python tests, with Python's results.
    #[test]
    fn edges() {
        use Health::{Empty, Healthy, Starting, Unhealthy};
        use State::{Down, Restarting, Up};
        let rows = [
            // Unknown and differently cased values count for nothing.
            (
                vec![
                    c("running", "none", "Up 1 hour"),
                    c("Running", "unhealthy", ""),
                ],
                summary(Up, Empty, 1, 2, "1 hour"),
            ),
            (
                vec![
                    c("running", "Unhealthy", "Up 1 hour"),
                    c("running", "healthy", ""),
                ],
                summary(Up, Healthy, 2, 2, "1 hour"),
            ),
            // Unhealthy beats starting whatever the order.
            (
                vec![
                    c("running", "starting", "Up 1 hour"),
                    c("running", "unhealthy", ""),
                    c("running", "healthy", ""),
                ],
                summary(Up, Unhealthy, 3, 3, "1 hour"),
            ),
            (
                vec![c("running", "", "Up 1 hour"), c("running", "starting", "")],
                summary(Up, Starting, 2, 2, "1 hour"),
            ),
            // The uptime comes from the first running container, even when
            // a stopped one comes before it or its own status is empty.
            (
                vec![
                    c("exited", "", "Up 9 days"),
                    c("running", "", "Up 2 minutes"),
                    c("running", "", "Up 5 days"),
                ],
                summary(Up, Empty, 2, 3, "2 minutes"),
            ),
            (
                vec![c("running", "", ""), c("running", "", "Up 5 days")],
                summary(Up, Empty, 2, 2, ""),
            ),
            // Restarting needs the exact state, and nothing running.
            (
                vec![c("Restarting", "", ""), c("exited", "", "")],
                summary(Down, Empty, 0, 2, ""),
            ),
            (
                vec![c("exited", "", ""), c("restarting", "unhealthy", "")],
                summary(Restarting, Empty, 0, 2, ""),
            ),
            (
                vec![c("", "", ""), c("paused", "healthy", "Up 1 hour (Paused)")],
                summary(Down, Empty, 0, 2, ""),
            ),
        ];
        for (index, (containers, expected)) in rows.iter().enumerate() {
            assert_eq!(&summarize(containers), expected, "row {}", index + 1);
        }
    }

    /// Python's two regexes, `\s*\(.*\)\s*$` then `^Up\s+`, where `\s` is
    /// Python whitespace and `.` stops at `\n`.
    #[test]
    fn uptime_text() {
        let rows = [
            ("Up 3 days (healthy)", "3 days"),
            ("Up About a minute (health: starting)", "About a minute"),
            ("Up 3 hours", "3 hours"),
            ("", ""),
            // `Up` needs whitespace after it, and must come first.
            ("Up", "Up"),
            ("Upx 3", "Upx 3"),
            ("  Up 3", "  Up 3"),
            ("up 3", "up 3"),
            ("Up (healthy)", "Up"),
            // All Python whitespace after `Up` goes.
            ("Up\t \u{a0}3 days", "3 days"),
            ("Up\u{1c}3", "3"),
            ("Up\n3", "3"),
            // Only a part that ends the text is removed, with the
            // whitespace around it.
            ("Up 3 (a) b", "3 (a) b"),
            ("Up 3 (a) \n", "3"),
            ("Up 3 (a)\u{2003}\u{1f}", "3"),
            ("Up 3\t(a)", "3"),
            // From the first `(` on the line of the last `)`: parentheses
            // need not balance.
            ("Up 3 (a) b (c)", "3"),
            ("Up 3 (a))", "3"),
            ("Up 3 ((a)", "3"),
            ("()", ""),
            ("Up 3 (", "3 ("),
            ("Up 3 )", "3 )"),
            ("Up 3 )(", "3 )("),
            // `.` does not cross a newline, but the whitespace before `(`
            // may hold one.
            ("Up 3 (a\nb)", "3 (a\nb)"),
            ("Up 3 (a\n(b)", "3 (a"),
            ("Up 3\n(a)", "3"),
            ("Up 3 (a\rb)", "3"),
            // Multi byte text around the cut.
            ("Up é (ü)", "é"),
        ];
        for (index, (status, expected)) in rows.iter().enumerate() {
            assert_eq!(uptime(status), *expected, "row {}: {status:?}", index + 1);
        }
    }

    #[test]
    fn texts() {
        assert_eq!(
            [State::Up, State::Restarting, State::Down].map(State::as_str),
            ["up", "restarting", "down"]
        );
        assert_eq!(
            [
                Health::Empty,
                Health::Healthy,
                Health::Starting,
                Health::Unhealthy
            ]
            .map(Health::as_str),
            ["", "healthy", "starting", "unhealthy"]
        );
    }
}

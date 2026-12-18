//! Rendering the status table (Part 10d).
//!
//! Mirrors `render_table` and `_paint` in the Python `status.py`. Widths are
//! measured on the plain text before colouring, in terminal display width
//! rather than code points (`docs/decisions.md` D12).

use unicode_width::UnicodeWidthStr;

use super::collect::ServiceStatus;
use super::summary::summarize;
use crate::runner::is_python_space;

/// The header line, also the minimum width of every column.
pub const HEADERS: [&str; 6] = ["NAME", "GROUP", "STATUS", "HEALTH", "CONTAINERS", "UPTIME"];

/// The STATUS text of an error row.
const ERROR: &str = "error";
/// Shown in GROUP when a service has none.
const NO_GROUP: &str = "-";
const COLUMN_GAP: &str = "  ";

const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

/// Error rows only count for the widths of NAME, GROUP and STATUS: their
/// message is free text and must not widen HEALTH.
const ERROR_MEASURED: usize = 3;

/// STATUS and HEALTH, the only columns that are ever coloured.
const COLOURED: [usize; 2] = [2, 3];

/// The cells of one row and how many of them count for the widths.
struct Cells {
    values: Vec<String>,
    measured: usize,
}

/// Renders one row per service under [`HEADERS`], without a final newline.
///
/// Every cell but the last of its line is padded to its column, cells are
/// joined by two spaces and each line is right trimmed. With `color`, the
/// header is bold and STATUS and HEALTH cells are coloured by their text,
/// the colour wrapping the padded cell, as in Python.
#[must_use]
pub fn render(rows: &[ServiceStatus], color: bool) -> String {
    let rows: Vec<Cells> = rows.iter().map(cells).collect();
    let mut widths: Vec<usize> = HEADERS.iter().map(|header| header.width()).collect();
    for row in &rows {
        for (width, value) in widths.iter_mut().zip(row.values.iter().take(row.measured)) {
            *width = (*width).max(value.width());
        }
    }
    let headers: Vec<String> = HEADERS.iter().map(|header| (*header).to_owned()).collect();
    let mut table = paint(&line(&headers, &widths, false), Some(BOLD), color);
    for row in &rows {
        table.push('\n');
        table.push_str(&line(&row.values, &widths, color));
    }
    table
}

/// The cells Python builds for a row: the summary of the containers, or
/// `error` and the message.
fn cells(row: &ServiceStatus) -> Cells {
    let name = row.service.display_name().to_owned();
    let group = row.service.group.as_deref().unwrap_or(NO_GROUP).to_owned();
    match &row.result {
        Ok(containers) => {
            let summary = summarize(containers);
            let values = vec![
                name,
                group,
                summary.state.as_str().to_owned(),
                summary.health.as_str().to_owned(),
                format!("{}/{}", summary.running, summary.total),
                summary.uptime,
            ];
            Cells {
                measured: values.len(),
                values,
            }
        }
        Err(err) => Cells {
            values: vec![name, group, ERROR.to_owned(), err.to_string()],
            measured: ERROR_MEASURED,
        },
    }
}

/// One line of the table, right trimmed of Python whitespace.
fn line(values: &[String], widths: &[usize], color: bool) -> String {
    let last = values.len().saturating_sub(1);
    let cells: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let padded = if index == last {
                value.clone()
            } else {
                pad(value, widths.get(index).copied().unwrap_or_default())
            };
            let paint_with = if COLOURED.contains(&index) {
                colour_of(value)
            } else {
                None
            };
            paint(&padded, paint_with, color)
        })
        .collect();
    cells
        .join(COLUMN_GAP)
        .trim_end_matches(is_python_space)
        .to_owned()
}

/// Python's `ljust`, counting display width (`docs/decisions.md` D12).
fn pad(value: &str, width: usize) -> String {
    let fill = width.saturating_sub(value.width());
    format!("{value}{}", " ".repeat(fill))
}

/// Python's `_paint`: wraps `text` in `colour` when colours are enabled.
fn paint(text: &str, colour: Option<&str>, enabled: bool) -> String {
    match colour {
        Some(colour) if enabled => format!("{colour}{text}{RESET}"),
        _ => text.to_owned(),
    }
}

/// The colour of a STATUS or HEALTH cell, picked by its text as Python's
/// `_COLORS` does.
fn colour_of(value: &str) -> Option<&'static str> {
    match value {
        "up" | "healthy" => Some(GREEN),
        "down" | "unhealthy" => Some(RED),
        "restarting" | "error" | "starting" => Some(YELLOW),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::status::collect::StatusError;
    use crate::commands::status::ps::Container;
    use crate::config::Service;

    fn service(name: &str, group: Option<&str>) -> Service {
        Service {
            code: Some(name.to_lowercase()),
            path: Some("/srv".to_owned()),
            name: Some(name.to_owned()),
            group: group.map(str::to_owned),
            priority: None,
            build: false,
        }
    }

    fn c(state: &str, health: &str, status: &str) -> Container {
        Container {
            state: state.to_owned(),
            health: health.to_owned(),
            status: status.to_owned(),
        }
    }

    fn ok(service: &Service, containers: Vec<Container>) -> ServiceStatus<'_> {
        ServiceStatus {
            service,
            result: Ok(containers),
        }
    }

    fn failed<'a>(service: &'a Service, message: &str) -> ServiceStatus<'a> {
        ServiceStatus {
            service,
            result: Err(StatusError::DockerFailed(message.to_owned())),
        }
    }

    /// Python's `ROWS`: Jellyfin up and healthy, Gitea down without a
    /// group, Broken an error row.
    fn python_services() -> [Service; 3] {
        [
            service("Jellyfin", Some("media")),
            service("Gitea", None),
            service("Broken", Some("x")),
        ]
    }

    fn python_rows(services: &[Service; 3]) -> Vec<ServiceStatus<'_>> {
        let [jellyfin, gitea, broken] = services;
        vec![
            ok(
                jellyfin,
                vec![c("running", "healthy", "Up 3 days (healthy)")],
            ),
            ok(gitea, vec![c("exited", "", "Exited (0) 2 days ago")]),
            failed(broken, "environment variable 'FOO' is required"),
        ]
    }

    /// Python `test_render_table_plain`.
    #[test]
    fn python_render_table_plain() {
        let services = python_services();
        let output = render(&python_rows(&services), false);
        let lines: Vec<&str> = output.lines().collect();
        assert!(!output.contains('\x1b'));
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            HEADERS.to_vec()
        );
        let status_col = lines[0].find("STATUS").unwrap();
        assert!(lines[1][status_col..].starts_with("up"));
        assert!(lines[2][status_col..].starts_with("down"));
        assert!(lines[3][status_col..].starts_with("error"));
        assert!(lines[2].split_whitespace().any(|cell| cell == "-"));
        assert!(lines[3].ends_with("environment variable 'FOO' is required"));
        assert!(lines.iter().all(|line| *line == line.trim_end()));
    }

    /// Python `test_render_table_color`.
    #[test]
    fn python_render_table_color() {
        let services = python_services();
        let output = render(&python_rows(&services), true);
        assert!(output.contains("\x1b[32mup"));
        assert!(output.contains("\x1b[32mhealthy"));
        assert!(output.contains("\x1b[31mdown"));
        assert!(output.contains("\x1b[33merror"));
        assert!(!output.contains("\x1b[32mJellyfin"));
    }

    /// Python `test_render_table_non_string_values`. YAML numbers are
    /// already strings once loaded (`docs/decisions.md` D5).
    #[test]
    fn python_render_table_non_string_values() {
        let services = [service("2024", Some("1")), service("7", Some("0"))];
        let rows = [
            ok(&services[0], vec![c("running", "", "Up 1 hour")]),
            failed(&services[1], "boom"),
        ];
        let output = render(&rows, false);
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(
            lines[1].split_whitespace().take(2).collect::<Vec<_>>(),
            ["2024", "1"]
        );
        assert_eq!(
            lines[2].split_whitespace().take(2).collect::<Vec<_>>(),
            ["7", "0"]
        );
    }

    /// Python `test_render_table_restarting_color`.
    #[test]
    fn python_render_table_restarting_color() {
        let a = service("a", None);
        let rows = [ok(&a, vec![c("restarting", "", "")])];
        assert!(render(&rows, true).contains("\x1b[33mrestarting"));
    }

    /// Byte for byte what Python's `render_table(ROWS, ...)` returns.
    #[test]
    fn python_golden() {
        let services = python_services();
        let rows = python_rows(&services);
        assert_eq!(
            render(&rows, false),
            "NAME      GROUP  STATUS  HEALTH   CONTAINERS  UPTIME\n\
             Jellyfin  media  up      healthy  1/1         3 days\n\
             Gitea     -      down             0/1\n\
             Broken    x      error   environment variable 'FOO' is required"
        );
        assert_eq!(
            render(&rows, true),
            "\x1b[1mNAME      GROUP  STATUS  HEALTH   CONTAINERS  UPTIME\x1b[0m\n\
             Jellyfin  media  \x1b[32mup    \x1b[0m  \x1b[32mhealthy\x1b[0m  1/1         3 days\n\
             Gitea     -      \x1b[31mdown  \x1b[0m           0/1\n\
             Broken    x      \x1b[33merror \x1b[0m  environment variable 'FOO' is required"
        );
    }

    #[test]
    fn layout() {
        let long = service("a", Some("g"));
        let short = service("bb", Some("g"));
        let rows = [
            failed(&long, "a very long error message that is wider than HEALTH"),
            ok(
                &short,
                vec![c("running", "", "Up 1 hour"), c("exited", "", "")],
            ),
        ];
        // The error message does not widen HEALTH.
        assert_eq!(
            render(&rows, false),
            "NAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\n\
             a     g      error   a very long error message that is wider than HEALTH\n\
             bb    g      up              1/2         1 hour"
        );
        // An error message that is empty, and no rows at all.
        let rows = [failed(&long, "")];
        assert_eq!(
            render(&rows, false),
            "NAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\na     g      error"
        );
        assert_eq!(
            render(&rows, true),
            "\x1b[1mNAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\x1b[0m\n\
             a     g      \x1b[33merror \x1b[0m"
        );
        assert_eq!(
            render(&[], false),
            "NAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME"
        );
        // Every other kind of error row shows its message.
        let rows = [ServiceStatus {
            service: &long,
            result: Err(StatusError::MissingVar("FOO".to_owned())),
        }];
        assert!(render(&rows, false).ends_with("error   missing env var FOO"));
    }

    /// `docs/decisions.md` D12: wide characters take two columns, combining
    /// marks none.
    #[test]
    fn display_width() {
        let services = [
            service("日本", Some("e\u{301}t\u{e9}")),
            service("abcde", Some("x")),
        ];
        let rows = [
            ok(&services[0], vec![]),
            ok(&services[1], vec![c("running", "", "Up 2 days")]),
        ];
        assert_eq!(
            render(&rows, false),
            "NAME   GROUP  STATUS  HEALTH  CONTAINERS  UPTIME\n\
             日本   e\u{301}t\u{e9}    down            0/0\n\
             abcde  x      up              1/1         2 days"
        );
        // Unlike Python's `len`, `\r\n` counts as one column: Python pads
        // `a\r\nb` to 5 with one space, Rust with two.
        assert_eq!(pad("a\r\nb", 5), "a\r\nb  ");
        assert_eq!(pad("abc", 5), "abc  ");
        assert_eq!(pad("abcdef", 5), "abcdef");
    }

    /// Colours follow the cell text in STATUS and HEALTH only, as in Python,
    /// so an error message that is exactly a colour key is coloured too.
    #[test]
    fn colours() {
        let rows = [
            ("up", Some("\x1b[32m")),
            ("healthy", Some("\x1b[32m")),
            ("down", Some("\x1b[31m")),
            ("unhealthy", Some("\x1b[31m")),
            ("restarting", Some("\x1b[33m")),
            ("error", Some("\x1b[33m")),
            ("starting", Some("\x1b[33m")),
            ("", None),
            ("Up", None),
            ("running", None),
        ];
        for (value, colour) in rows {
            assert_eq!(colour_of(value), colour, "{value:?}");
        }
        let up = service("up", Some("down"));
        let rows = [failed(&up, "healthy")];
        assert_eq!(
            render(&rows, true).lines().nth(1),
            Some("up    down   \x1b[33merror \x1b[0m  \x1b[32mhealthy\x1b[0m")
        );
    }
}

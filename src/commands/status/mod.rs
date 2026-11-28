//! `status` (`RUST_MIGRATION.md` Part 10).
//!
//! Mirrors `status`, `service_status` and the `status.py` module of the
//! Python reference, built up in steps:
//!
//! - 10a [`collect`]: one `docker compose ps` per service, in parallel, kept
//!   in target order, every failure turned into an error row.
//! - 10b [`ps`]: parsing the ps JSON into containers.
//! - 10c: summarising the containers of a service.
//! - 10d: rendering the table.

pub mod collect;
pub mod ps;

/// The characters Python's `str.splitlines` ends a line at. Splitting on
/// them turns `\r\n` into two boundaries with an empty piece between them,
/// which is harmless for both callers: [`collect`] only takes the first
/// line, and [`ps`] skips blank lines.
pub(crate) fn is_line_boundary(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\u{b}'
            | '\u{c}'
            | '\u{1c}'
            | '\u{1d}'
            | '\u{1e}'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

//! `status` (`RUST_MIGRATION.md` Part 10).
//!
//! Mirrors `status`, `service_status` and the `status.py` module of the
//! Python reference, built up in steps:
//!
//! - 10a [`collect`]: one `docker compose ps` per service, in parallel, kept
//!   in target order, every failure turned into an error row.
//! - 10b [`ps`]: parsing the ps JSON into containers.
//! - 10c [`summary`]: summarising the containers of a service.
//! - 10d: rendering the table.

pub mod collect;
pub mod ps;
pub mod summary;

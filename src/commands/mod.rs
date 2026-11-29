//! The commands isanager runs on the resolved services (Parts 8 to 10), and
//! `self-update`, which updates isanager itself (`docs/decisions.md` D31).

pub mod check_disabled;
pub mod compose;
pub mod logs;
pub mod self_update;
pub mod status;
pub mod suspend;

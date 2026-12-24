//! What the shell knows of the system: sound, network, power, trays, players, notifications, each as values and a
//! stream of changes. Must never know GPUI, a surface, or how anything is shown.
//!
//! WP 2F and its neighbours fill it with FormalShell's `fs-*` crates (`docs/research/reuse.md`), one module for each
//! service. Nothing here wakes up while nothing changes.
#![warn(missing_docs)]

pub mod apps;
pub mod clock;

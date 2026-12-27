//! What the shell knows of the system: sound, network, power, trays, players, notifications, each as values and a
//! stream of changes. Must never know GPUI, a surface, or how anything is shown.
//!
//! WP 2F and its neighbours fill it with FormalShell's `fs-*` crates (`docs/research/reuse.md`), one module for each
//! service. Nothing here wakes up while nothing changes.
#![warn(missing_docs)]

pub mod agents;
pub mod apps;
pub mod asked;
pub mod audio;
pub mod background;
pub mod brightness;
pub mod bus;
pub mod calendar;
pub mod chimes;
pub mod clock;
pub mod drives;
pub mod fingerprint;
pub mod headphones;
mod keyring;
pub mod machine;
pub mod media;
pub mod notices;
pub mod privacy;
pub mod text;
pub mod tray;

/// Has the kernel give this process small pages only. An app that [`apps`] starts gets them as the system has them.
pub fn use_small_pages() -> std::io::Result<()> {
    Ok(rustix::thread::disable_transparent_huge_pages(true)?)
}

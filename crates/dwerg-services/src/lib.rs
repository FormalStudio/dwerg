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
pub mod bluetooth_agent;
pub mod brightness;
pub mod bus;
pub mod calendar;
pub mod calendars;
pub mod chimes;
pub mod clock;
pub mod colord;
pub mod default_apps;
pub mod drives;
pub mod engines;
pub mod feeds;
pub mod files;
pub mod fingerprint;
pub mod games;
pub mod headphones;
pub mod hotspot;
mod keyring;
pub mod live;
pub mod location;
pub mod machine;
pub mod media;
pub mod nearby;
pub mod network;
pub mod notices;
mod notify;
pub mod obex;
pub mod online;
pub mod power;
pub mod power_care;
pub mod printers;
pub mod privacy;
pub mod proxy;
pub mod reminders;
pub mod run;
pub mod search;
pub mod sounding;
pub mod text;
pub mod tray;
pub mod updates;
mod web;
pub mod xembed;

/// Has the kernel give this process small pages only. An app that [`apps`] starts gets them as the system has them.
pub fn use_small_pages() -> std::io::Result<()> {
    Ok(rustix::thread::disable_transparent_huge_pages(true)?)
}

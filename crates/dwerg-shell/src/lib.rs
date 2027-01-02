//! The shell: panel, dash, popups, search, the lock's screen, each a surface with a role. Must never know where on an
//! output it is shown, never move, scale or fade a whole surface, and never run a timer for motion; the compositor does
//! those.
//!
//! [`surface`] opens windows with a role and brings their events, [`model`] is the desktop they show, and [`look`] what
//! they are drawn with. Each part of the shell is a module of its own beside them.
#![warn(missing_docs)]

mod a11y;
pub mod apps;
pub mod background;
mod calendar;
mod capture;
pub mod chimes;
mod choices;
mod clipboard;
pub mod dash;
mod desktop_menu;
mod dialog;
pub mod dialogs;
mod displays;
mod emoji;
mod face;
mod focus;
mod game_panel;
pub mod greeter;
mod grid;
mod hanging;
mod held;
mod icon;
mod label;
mod layouts;
pub mod light;
mod live;
pub mod lock;
pub mod look;
pub mod machine;
pub mod memory;
mod menu;
pub mod model;
pub mod nearby;
pub mod notifications;
pub mod now_playing;
pub mod osd;
pub mod panel;
mod parts;
mod picture;
mod popup;
mod previews;
pub mod privacy;
mod question;
mod quick;
mod reader;
mod results;
mod search;
pub mod settings;
mod sharing;
mod shell;
pub mod sound;
pub mod surface;
pub mod surroundings;
mod switcher;
pub mod upkeep;
mod window_menu;
mod words;

pub use quick::{headphone_pictures, scan_every};
pub use results::providers::wait_for_providers;
pub use shell::Shell;

//! The shell: panel, dash, popups, search, the lock's screen, each a surface with a role. Must never know where on an
//! output it is shown, never move, scale or fade a whole surface, and never run a timer for motion; the compositor does
//! those.
//!
//! [`surface`] opens windows with a role and brings their events. Each part of the shell is a module of its own beside
//! it.
#![warn(missing_docs)]

pub mod surface;

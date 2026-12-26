//! What only the shell draws with, such as the notch, the dash's shape and the popup at the caret. GNOME's controls and
//! tokens are not here but in NativeDesktop's `nd-adwaita`, which apps use too. Must never know a surface role, a
//! service or a setting; a value it needs is a parameter.
//!
//! GPUI is reached through here, so that all of the shell has the one version and the one text system.
#![warn(missing_docs)]

pub mod bar;
pub mod calendar;
pub mod caption;
pub mod caret_popup;
pub mod dash;
pub mod dots;
pub mod entry;
pub mod field;
pub mod fingerprint;
pub mod glide;
pub mod label;
pub mod message;
pub mod quick;
mod sight;
pub mod soft;
pub mod spring;
pub mod style;

pub use nd_gpui::gpui;

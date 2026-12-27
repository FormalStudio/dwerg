//! The backend of `xdg-desktop-portal`: what apps can ask a desktop for, sandboxed ones too. D-Bus starts it for the first
//! app that asks, and it stays for the session, since apps are told of changes. Must never draw anything itself; it asks
//! the shell for its dialogs.

mod background;
pub mod cast;
pub mod picture;
mod request;
mod screencast;
mod screenshot;
mod session;
pub mod settings;

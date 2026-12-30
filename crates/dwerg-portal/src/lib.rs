//! The backend of `xdg-desktop-portal`: what apps can ask a desktop for, sandboxed ones too. D-Bus starts it for the first
//! app that asks, and it stays for the session, since apps are told of changes. Must never draw anything itself; it asks
//! the shell for its dialogs.

mod access;
mod background;
mod capture;
pub mod cast;
mod chooser;
mod eis;
mod inhibit;
mod notification;
pub mod picture;
mod remote;
mod request;
mod roles;
mod screencast;
mod screenshot;
mod session;
mod sessions;
pub mod settings;
mod shell;
mod shortcuts;

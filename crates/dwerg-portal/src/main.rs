//! The backend of `xdg-desktop-portal`: what apps can ask a desktop for, sandboxed ones too. D-Bus starts it for the first
//! app that asks, and it stays for the session, since apps are told of changes. Must never draw anything itself; it asks
//! the shell for its dialogs.
//!
//! The settings are here. Screenshots, screen casts and global shortcuts are WP 3B.

mod settings;

use std::process::ExitCode;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    match async_io::block_on(settings::serve()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

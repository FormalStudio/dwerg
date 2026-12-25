//! What surrounds the compositor in a login session: its systemd units, what follows when it exits, autostart,
//! restoring windows, and `dwerg-session report`. Must never start or restart the shell, which only the compositor can.
//!
//! The login screen starts this program without a word. It is the login for as long as it lives, and everything else is a
//! unit of the user's systemd: `packaging/systemd` says which, and in which order they end.

mod autostart;
mod environment;
mod leader;
mod restore;
mod systemd;

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};

/// The Dwerg desktop's session. The login screen starts it.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    #[command(subcommand)]
    what: Option<What>,
}

#[derive(Subcommand)]
enum What {
    /// The session itself, once the user's login shell has read its files.
    #[command(hide = true)]
    Lead,
    /// Takes back what the session did to the user's systemd.
    #[command(hide = true)]
    Restore,
}

type Failure = Box<dyn std::error::Error>;

/// Where the parts of the session leave word for each other. It is gone with the user's last login.
fn folder() -> Result<PathBuf, Failure> {
    Ok(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("there is no XDG_RUNTIME_DIR")?).join("dwerg"))
}

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).without_time().init();
    let done = match Arguments::parse().what {
        None => leader::through_login_shell(),
        Some(What::Lead) => leader::lead(),
        Some(What::Restore) => restore::restore(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

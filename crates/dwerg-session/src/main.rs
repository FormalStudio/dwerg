//! What surrounds the compositor in a login session: its systemd units, what follows when it exits, autostart,
//! restoring windows, and `dwerg-session report`. Must never start or restart the shell, which only the compositor can.
//!
//! The login screen starts this program without a word. It is the login for as long as it lives, and everything else is a
//! unit of the user's systemd: `packaging/systemd` says which, and in which order they end.

mod apps;
mod autostart;
mod environment;
mod greet;
mod housekeeping;
mod leader;
mod live;
mod preview;
mod report;
mod restore;
mod systemd;
mod topology;

use std::{io::Write as _, path::PathBuf, process::ExitCode};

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
    /// The login screen, for greetd to start.
    #[command(hide = true)]
    Greet,
    /// The desktop is seen. Says so to the login screen, and tells the session's programs which display X11 apps have.
    #[command(hide = true)]
    Display,
    /// Writes how the desktop does on this machine. It names no window, app, file or person.
    Report,
    /// Run a command with its elapsed time in the bar.
    Live {
        /// Show this title in the bar and notifications. Defaults to the program name without arguments.
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        #[arg(required = true, trailing_var_arg = true)]
        command: Vec<std::ffi::OsString>,
    },
    /// Has apps that nobody sees or hears on the efficient cores, and says when a disk is almost full.
    #[command(hide = true)]
    Housekeeping {
        /// Only gives all cores back to every app.
        #[arg(long)]
        take_back: bool,
        /// Where the kernel's files are, for a test.
        #[arg(long, default_value = "/")]
        root: PathBuf,
    },
    /// Deletes old thumbnails and what a crash has left of files that were being written.
    #[command(hide = true)]
    Clean,
    /// Takes back what the session did to the user's systemd.
    #[command(hide = true)]
    Restore,
}

type Failure = Box<dyn std::error::Error>;

/// Where the parts of the session leave word for each other. It is gone with the user's last login.
fn folder() -> Result<PathBuf, Failure> {
    Ok(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("there is no XDG_RUNTIME_DIR")?).join("dwerg"))
}

/// For Dwerg's own login screen, which would say else that the desktop did not start.
fn is_seen() {
    match dwerg_curtain::tell(&dwerg_curtain::socket(), &dwerg_curtain::Order::Shown) {
        // Another login screen has none.
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("the login screen does not hear that the desktop is there: {error}");
        }
        _ => {}
    }
}

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).without_time().init();
    let done = match Arguments::parse().what {
        None => leader::through_login_shell(),
        Some(What::Lead) => leader::lead(),
        Some(What::Live { title, command }) => return live::run(command, title),
        Some(What::Greet) => greet::greet(),
        Some(What::Display) => {
            is_seen();
            restore::set_x11_display()
        }
        Some(What::Report) => report::report().map(|text| {
            // A reader that has seen enough closes the pipe.
            std::io::stdout().write_all(text.as_bytes()).ok();
        }),
        Some(What::Housekeeping { take_back: true, root }) => housekeeping::take_back(&root),
        Some(What::Housekeeping { root, .. }) => housekeeping::keep(&root),
        Some(What::Clean) => return housekeeping::clean(),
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

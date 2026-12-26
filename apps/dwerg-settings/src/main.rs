//! The Settings app of Dwerg. `dwerg-settings keyboard` opens it on a page, and
//! `dwerg-settings windows.buttons` at a setting.

use std::process::ExitCode;

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    match dwerg_settings_app::run(std::env::args().nth(1).as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

//! The Settings app of Dwerg. `dwerg-settings keyboard` opens it on a page.

use std::process::ExitCode;

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let Some(file) = dwerg_settings::user_file(|name| std::env::var_os(name)) else {
        tracing::error!("there is no home folder, so there are no settings");
        return ExitCode::FAILURE;
    };
    let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
    match dwerg_settings_app::run(&file, kept, std::env::args().nth(1).as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

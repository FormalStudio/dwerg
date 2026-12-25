//! Gives back what a session of Dwerg's has written into the user's GNOME, for GTK's apps. The end of the session runs it,
//! and the next login into another desktop, for when the power went before that.

use std::{
    io::{Write, stderr},
    process::ExitCode,
};

fn main() -> ExitCode {
    let variable = |name: &str| std::env::var_os(name);
    let (why, code) = match dwerg_settings::give_back(variable) {
        Ok(Some(_)) => ("the system has a lock on some of GNOME's settings".into(), ExitCode::SUCCESS),
        Ok(None) => ("a session of Dwerg's still runs".into(), ExitCode::SUCCESS),
        Err(error) => (error.to_string(), ExitCode::FAILURE),
    };
    if let Some(file) = dwerg_settings::lent_file(variable) {
        let told = "What GNOME's settings were before is still in";
        writeln!(stderr(), "dwerg-give-back: {why}. {told} {}", file.display()).ok();
    } else if code != ExitCode::SUCCESS {
        writeln!(stderr(), "dwerg-give-back: {why}").ok();
    }
    code
}

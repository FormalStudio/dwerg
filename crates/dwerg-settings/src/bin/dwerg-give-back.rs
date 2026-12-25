//! Gives back what a session of Dwerg's has written into the user's GNOME, for GTK's apps. The end of the session runs it,
//! and the next login into another desktop, for when the power went before that.

use std::{
    io::{Write, stderr},
    process::ExitCode,
};

fn main() -> ExitCode {
    match dwerg_settings::give_back(|name| std::env::var_os(name)) {
        Ok(Some(_)) => ExitCode::SUCCESS,
        Ok(None) => {
            let told = "a session of Dwerg's still runs, so what it has of GNOME's settings goes back later";
            writeln!(stderr(), "dwerg-give-back: {told}").ok();
            ExitCode::SUCCESS
        }
        Err(error) => {
            writeln!(stderr(), "dwerg-give-back: {error}").ok();
            ExitCode::FAILURE
        }
    }
}

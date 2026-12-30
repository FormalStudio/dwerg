//! Looks for updates once, when the settings say that it is time, and tells the user of new ones. systemd starts it once a
//! day (`packaging/systemd/dwerg-update-check.timer`), so nothing waits for that all day long.

use std::process::ExitCode;

use dwerg_services::{bus, updates::Updates};
use dwerg_settings::{UpdateCheck, read_settings, user_file};

fn main() -> ExitCode {
    let file = user_file(|name| std::env::var_os(name));
    let how = file.map(|file| read_settings(&file, None).0).unwrap_or_default().updates.check;
    if how == UpdateCheck::Never {
        return ExitCode::SUCCESS;
    }
    async_io::block_on(async {
        let Ok(user) = bus::session().await else { return ExitCode::FAILURE };
        match Updates::of_machine().check_when_due(how, &user).await {
            // It is started again after a while, when there may be a network.
            Some(found) if found.offline => ExitCode::FAILURE,
            _ => ExitCode::SUCCESS,
        }
    })
}

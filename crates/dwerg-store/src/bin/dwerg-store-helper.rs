//! Changes the packages of the distribution, as root. polkit asks the user before it starts (`packaging/store`), so all
//! that it gets is taken for something that anybody could have written: it knows the six things of
//! [`VERBS`](helper::VERBS) and takes names and files for them, and nothing else. No shell is involved.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use dwerg_store::helper::{self, Place};

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            // 126 and 127 are what pkexec says for itself.
            say(&format!("error: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// Whoever listens can be gone. That is no reason to stop.
fn say(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn run() -> io::Result<bool> {
    let arguments: Option<Vec<_>> = std::env::args_os().skip(1).map(|it| it.into_string().ok()).collect();
    let arguments = arguments.ok_or_else(|| io::Error::other("an argument is no text"))?;
    let change = helper::parse(&arguments).map_err(io::Error::other)?;
    if !rustix::process::geteuid().is_root() {
        return Err(io::Error::other("only root can change packages"));
    }
    let place = Place {
        pacman: "/usr/bin/pacman".into(),
        database: "/var/lib/pacman".into(),
        kept: "/var/cache/dwerg-store".into(),
        asker: std::env::var("PKEXEC_UID").ok().and_then(|uid| uid.parse().ok()),
    };
    helper::serve(change, &place, &fspec_gate::Machine::live(), io::stdin(), &mut say)
}

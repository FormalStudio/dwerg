//! Takes over what the user has set in GNOME: prints the settings file it would be, and what goes nowhere. With
//! `--write` it goes into the user's file, where that says nothing of a key yet, and what changes there is printed first.

use std::{
    io::{Write, stderr, stdout},
    process::ExitCode,
};

use dwerg_settings::{FromGnome, user_file};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            writeln!(stderr(), "dwerg-import: {error}").ok();
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let writes = match &*arguments.iter().map(String::as_str).collect::<Vec<_>>() {
        [] => false,
        ["--write"] => true,
        _ => return Err("usage: dwerg-import [--write]".into()),
    };
    let from = FromGnome::of_session()?;
    if writes {
        let file = user_file(|name| std::env::var_os(name)).ok_or("neither XDG_CONFIG_HOME nor HOME is set")?;
        for (key, value) in from.news(&file) {
            writeln!(stdout(), "{key} = {value}")?;
        }
        from.write(&file)?;
    } else {
        write!(stdout(), "{from}")?;
    }
    for name in &from.left {
        writeln!(stderr(), "not taken over: {name}")?;
    }
    Ok(())
}

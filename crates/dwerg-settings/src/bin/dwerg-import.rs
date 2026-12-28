//! Takes over what the user has set in GNOME: prints the settings file it would be, and what goes nowhere. With
//! `--write` it goes into the user's file, where that says nothing of a key yet, and what changes there is printed first.
//! `--first` is for the login: it writes only at the user's first one, and only where there is no file.

use std::{
    fs::{self, File},
    io::{ErrorKind, Write, stderr, stdout},
    path::Path,
    process::ExitCode,
};

use dwerg_settings::{FromGnome, kept_file, user_file, write_new};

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
    let file = || user_file(|name| std::env::var_os(name)).ok_or("neither XDG_CONFIG_HOME nor HOME is set");
    let writes = match &*arguments.iter().map(String::as_str).collect::<Vec<_>>() {
        [] => false,
        ["--write"] => true,
        ["--first"] => return first(&file()?),
        ["--check"] => {
            let (_, mistakes) = dwerg_settings::read_settings(&file()?, None);
            if mistakes.is_empty() {
                return Ok(());
            }
            for mistake in mistakes {
                writeln!(stderr(), "{:?}: {mistake}", mistake.origin)?;
            }
            return Err("invalid settings".into());
        }
        _ => return Err("usage: dwerg-import [--write | --first | --check]".into()),
    };
    let from = FromGnome::of_session()?;
    if writes {
        let file = file()?;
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

fn first(file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let kept = kept_file(|name| std::env::var_os(name)).ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let done = kept.with_file_name("gnome-imported");
    if let Some(folder) = done.parent() {
        fs::create_dir_all(folder)?;
    }
    // Before anything is asked, so that what fails or hangs does so at one login only.
    match File::create_new(done) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(()),
        made => made?,
    };
    // A link to a file that is not there is the user's too.
    if dwerg_settings::has_declarations(file)
        || !file.symlink_metadata().is_err_and(|error| error.kind() == ErrorKind::NotFound)
    {
        return Ok(());
    }
    let from = FromGnome::of_session()?;
    if !from.values.is_empty() && write_new(file, &from.to_string())? {
        // It goes to the journal, where nobody looks for the user's commands and folders.
        writeln!(stdout(), "settings taken over from GNOME: {}", from.values.len())?;
    }
    Ok(())
}

//! Sets the limit of the battery and the time until a sleeping machine hibernates, as root. polkit lets whoever is at the
//! machine start it (`packaging/power`), so what it gets is taken for something that anybody could have written.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use dwerg_services::power_care::helper;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // 126 and 127 are what pkexec says for itself. Whoever listens can be gone.
            let _ = writeln!(io::stdout(), "{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let arguments: Option<Vec<_>> = std::env::args_os().skip(1).map(|it| it.into_string().ok()).collect();
    let arguments = arguments.ok_or_else(|| io::Error::other("an argument is no text"))?;
    let change = helper::parse(&arguments).map_err(io::Error::other)?;
    if !rustix::process::geteuid().is_root() {
        return Err(io::Error::other("only root can do that"));
    }
    helper::serve(change, "/".as_ref())
}

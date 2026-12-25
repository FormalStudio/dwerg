//! The compositor on real displays with its test control socket, as `tests/vm` starts it in the virtual machine:
//! `dwerg-tty-desk <control socket> <wayland socket>`, and the shell's program with its arguments after that.
//! `dwerg-tty-desk would-light` only says which displays that would light, and needs no seat. With
//! `DWERG_TTY_TEST=loop` its main thread runs without a rest for a second, two seconds after the start. With
//! `DWERG_TTY_TEST=leaves` it leaves an open file to every program it starts, as Mesa does with the render node of some GPUs.

use std::{
    io::Write,
    os::fd::IntoRawFd,
    time::{Duration, Instant},
};

use dwerg_comp::{Compositor, Options, backend::BackendError};
use rustix::fs::{Mode, OFlags};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::builder().with_default_directive(LevelFilter::INFO.into()).from_env_lossy();
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
    let mut arguments = std::env::args_os().skip(1);
    let mut next = || arguments.next().ok_or("too few arguments");
    let control = next()?;
    // Alone, so that a build without this has too few arguments and ends as well.
    if control == "would-light" {
        let card = std::env::var_os("DWERG_GPU").ok_or("DWERG_GPU names no card")?;
        let names = dwerg_tty::would_light(card.as_ref())?;
        return Ok(std::io::stdout().write_all((names.join("\n") + "\n").as_bytes())?);
    }
    let control = control.into();
    let socket = next()?.to_string_lossy().into_owned();
    let shell = arguments.collect();
    let options = Options { socket: Some(socket), control: Some(control), pointer: true, shell, ..Default::default() };
    let test = std::env::var("DWERG_TTY_TEST").unwrap_or_default();
    let loops = test == "loop";
    if test == "leaves" {
        let _ = rustix::fs::open("/dev/zero", OFlags::RDONLY, Mode::empty())?.into_raw_fd();
    }
    let compositor = Compositor::new(options, |handle| {
        if loops {
            let forever = |_, _: &mut (), _: &mut _| {
                let begin = Instant::now();
                while begin.elapsed() < Duration::from_secs(1) {}
                TimeoutAction::Drop
            };
            let timer = Timer::from_duration(Duration::from_secs(2));
            handle.insert_source(timer, forever).map_err(|error| BackendError::Unavailable(error.to_string()))?;
        }
        dwerg_tty::open(handle)
    })?;
    compositor.run()?;
    Ok(())
}

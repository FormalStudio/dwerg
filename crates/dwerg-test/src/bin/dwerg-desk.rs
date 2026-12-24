//! The compositor with its test control socket, as [`Desk`](dwerg_test::Desk) starts it:
//! `dwerg-desk <control socket> <wayland socket> <real|virtual> <output>... [-- <shell> <argument>...]`.

use std::ffi::OsString;

use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::builder().with_default_directive(LevelFilter::WARN.into()).from_env_lossy();
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    // Where the kernel gives them to everybody, 1 MB more is lost in a page of 2 MB. The shell inherits it.
    rustix::thread::disable_transparent_huge_pages(true)?;
    let mut arguments = std::env::args_os().skip(1);
    let mut next = || arguments.next().ok_or("too few arguments");
    let control = next()?.into();
    let socket = next()?.to_string_lossy().into_owned();
    let clock = if next()? == "virtual" { ClockKind::Virtual } else { ClockKind::Real };
    let mut outputs = Vec::new();
    let mut shell: Vec<OsString> = Vec::new();
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            shell.extend(arguments.by_ref());
        } else {
            outputs.push(argument.to_string_lossy().parse()?);
        }
    }
    let options = Options { socket: Some(socket), clock, shell, control: Some(control), ..Default::default() };
    Compositor::new(options, |_| Headless::open(&outputs, clock))?.run()?;
    Ok(())
}

//! The compositor with its test control socket, as [`Desk`](dwerg_test::Desk) starts it:
//! `dwerg-desk <control socket> <wayland socket> <real|virtual> <output>... [-- <shell> <argument>...]`, or
//! `--greeter <program> <argument>...` at the end for the login screen. The settings are `settings.toml` beside the control
//! socket, and wallpapers are kept in `DWERG_DESK_WALLPAPERS` if that is set, and the look of the user in `DWERG_CURTAIN`.

use std::{ffi::OsString, path::PathBuf};

use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::builder().with_default_directive(LevelFilter::WARN.into()).from_env_lossy();
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    let mut arguments = std::env::args_os().skip(1);
    let mut next = || arguments.next().ok_or("too few arguments");
    let control = PathBuf::from(next()?);
    let socket = next()?.to_string_lossy().into_owned();
    let clock = if next()? == "virtual" { ClockKind::Virtual } else { ClockKind::Real };
    let mut outputs = Vec::new();
    let (mut shell, mut lock): (Vec<OsString>, Vec<OsString>) = Default::default();
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            shell.extend(arguments.by_ref());
        } else if argument == "--greeter" {
            lock.extend(arguments.by_ref());
        } else {
            outputs.push(argument.to_string_lossy().parse()?);
        }
    }
    let settings = Some(control.with_file_name("settings.toml"));
    let backgrounds = Some(control.with_file_name("backgrounds"));
    let options = Options {
        socket: Some(socket),
        clock,
        shell,
        greeter: !lock.is_empty(),
        lock,
        settings,
        backgrounds,
        wallpapers: std::env::var_os("DWERG_DESK_WALLPAPERS").map(PathBuf::from),
        curtain: std::env::var_os("DWERG_CURTAIN").map(PathBuf::from),
        control: Some(control),
        ..Default::default()
    };
    Compositor::new(options, |_| Headless::open(&outputs, clock))?.run()?;
    Ok(())
}

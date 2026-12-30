//! The compositor with its test control socket, as [`Desk`](dwerg_test::Desk) starts it:
//! `dwerg-desk <control socket> <wayland socket> <real|virtual> <output>... [-- <shell> <argument>...]`, or
//! `--greeter <program> <argument>...` at the end for the login screen. The settings of a session are `settings.toml` beside the control
//! socket, and wallpapers are kept in `DWERG_DESK_WALLPAPERS` if that is set, and the look of the user in `DWERG_CURTAIN`.
//! The windows of the session are kept in the file `DWERG_DESK_SESSION`, if that is set.
//! With `DWERG_DESK_BUS` it is on the user's bus at this address, by the thread that the desktop has for that.
//! With `DWERG_DESK_LOCK` it has this program for its lock, and starts while another session has the displays.

use std::{ffi::OsString, path::PathBuf};

use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if dwerg_comp::idle::effect_process()? || dwerg_comp::seat::layout_process()? {
        return Ok(());
    }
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
    let greeter = !lock.is_empty();
    let after_greeter = std::env::var_os("DWERG_DESK_LOCK");
    let is_away = after_greeter.is_some();
    lock.extend(after_greeter.into_iter().flat_map(|program| [program, "--lock".into()]));
    let settings = (!greeter).then(|| control.with_file_name("settings.toml"));
    let backgrounds = Some(control.with_file_name("backgrounds"));
    let options = Options {
        socket: Some(socket),
        clock,
        shell,
        greeter,
        lock,
        settings,
        backgrounds,
        wallpapers: std::env::var_os("DWERG_DESK_WALLPAPERS").map(PathBuf::from),
        session: std::env::var_os("DWERG_DESK_SESSION").map(PathBuf::from),
        curtain: std::env::var_os("DWERG_CURTAIN").map(PathBuf::from),
        control: Some(control),
        ..Default::default()
    };
    // It opens the renderer, which the compositor has to prepare for first.
    let open = || if is_away { Headless::open_away(clock) } else { Headless::open(&outputs, clock) };
    let mut compositor = Compositor::new(options, |_| open())?;
    if let Some(user) = std::env::var_os("DWERG_DESK_BUS") {
        let user = Some(user.to_string_lossy().into_owned());
        let places = Places { system: Some("unix:path=/nowhere".into()), user, session: None };
        compositor.connect_bus(|teller| dwerg_bus::start(places, teller))?;
    }
    compositor.run()?;
    Ok(())
}

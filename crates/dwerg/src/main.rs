//! The compositor's binary: reads the command line, picks a backend and runs `dwerg-comp` with it. Must never hold any
//! behaviour of its own, so that the tests, which start `dwerg-desk` instead, miss nothing.

use std::{ffi::OsString, path::PathBuf};

use clap::{Parser, ValueEnum};
use dwerg_bus::Places;
use dwerg_comp::{
    ClockKind, Compositor, Options,
    backend::{
        headless::{Headless, HeadlessOutput},
        nested,
    },
};

/// The Dwerg desktop's compositor.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// What shows the frames.
    #[arg(long, value_enum, default_value = "tty")]
    backend: Backend,
    /// An output of the headless and the nested backend, like 1920x1080@120*2+notch=200x32. Can be given more than once.
    #[arg(long, default_value = "1920x1080@60")]
    output: Vec<HeadlessOutput>,
    /// The name of the Wayland socket. The next free one without it.
    #[arg(long)]
    socket: Option<String>,
    /// A picture behind the windows while the settings name none, before `--shell`.
    #[arg(long)]
    wallpaper: Option<PathBuf>,
    /// The shell's program with its arguments, or nothing for no shell.
    #[arg(long, num_args = 0.., allow_hyphen_values = true, default_value = "dwerg-shell")]
    shell: Vec<OsString>,
    /// The program that shows the lock when it is started with `--lock`, before `--shell`.
    #[arg(long, default_value = "dwerg-shell")]
    lock: OsString,
}

#[derive(Clone, Copy, ValueEnum)]
enum Backend {
    /// The displays of this machine.
    Tty,
    /// A window of another compositor.
    Nested,
    /// Memory.
    Headless,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    dwerg_tty::hold_signals()?;
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let Arguments { backend, output, socket, wallpaper, shell, lock } = Arguments::parse();
    let pointer = !matches!(backend, Backend::Nested);
    let settings = dwerg_settings::user_file(|name| std::env::var_os(name));
    let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
    let wallpapers =
        dwerg_settings::cache_folder(|name| std::env::var_os(name)).map(|folder| folder.join("wallpapers"));
    let lock = vec![lock, "--lock".into()];
    let backgrounds = Some(PathBuf::from(dwerg_settings::BACKGROUNDS));
    let options = Options {
        socket,
        pointer,
        wallpaper,
        backgrounds,
        settings,
        kept,
        wallpapers,
        shell,
        lock,
        ..Default::default()
    };
    let mut compositor = Compositor::new(options, |handle| match backend {
        Backend::Tty => dwerg_tty::open(handle),
        Backend::Nested => nested::open(handle, &output),
        Backend::Headless => Headless::open(&output, ClockKind::Real),
    })?;
    // In a window or without a display it is a guest of somebody else's session.
    if matches!(backend, Backend::Tty) {
        let session = std::env::var("XDG_SESSION_ID").ok();
        compositor.connect_bus(|teller| dwerg_bus::start(Places { session, ..Places::default() }, teller))?;
    } else {
        dwerg_tty::listen_for_exit(&compositor.state().handle())?;
    }
    compositor.run()?;
    Ok(())
}

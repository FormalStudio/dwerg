//! The compositor's binary: reads the command line, picks a backend and runs `dwerg-comp` with it. Must never hold any
//! behaviour of its own, so that the tests, which start `dwerg-desk` instead, miss nothing.

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use clap::{Parser, ValueEnum};
use dwerg_bus::Places;
use dwerg_comp::{
    ClockKind, Compositor, Error, Options,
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
    /// Be the login screen, which `--lock` shows when it is started with `--greeter`. It has no session, and ends once somebody is
    /// let in.
    #[arg(long)]
    greeter: bool,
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

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    if dwerg_comp::idle::effect_process()? || dwerg_comp::seat::layout_process()? {
        return Ok(ExitCode::SUCCESS);
    }
    dwerg_tty::hold_signals()?;
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let Arguments { backend, output, socket, wallpaper, shell, lock, greeter } = Arguments::parse();
    let pointer = !matches!(backend, Backend::Nested);
    // The login screen is nobody's, so there is no file with settings for it.
    let variable = |name: &str| if greeter { None } else { std::env::var_os(name) };
    let options = Options {
        socket,
        pointer,
        wallpaper,
        backgrounds: Some(PathBuf::from(dwerg_settings::BACKGROUNDS)),
        settings: dwerg_settings::user_file(variable),
        kept: dwerg_settings::kept_file(variable),
        // The windows of one in a window are not those of the user's session.
        session: dwerg_settings::kept_file(variable)
            .filter(|_| matches!(backend, Backend::Tty))
            .map(|kept| dwerg_settings::session_beside(&kept)),
        wallpapers: dwerg_settings::cache_folder(variable).map(|folder| folder.join("wallpapers")),
        // One in a window is a guest of a session that has its own look.
        curtain: matches!(backend, Backend::Tty).then(dwerg_curtain::socket),
        shell: if greeter { Vec::new() } else { shell },
        lock: vec![lock, if greeter { "--greeter" } else { "--lock" }.into()],
        greeter,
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
    let ended = compositor.run();
    if let Err(error @ Error::NoGreeter) = &ended {
        eprintln!("{error}");
        return Ok(dwerg_curtain::NO_GREETER.into());
    }
    ended?;
    Ok(ExitCode::SUCCESS)
}

//! The compositor on real displays with its test control socket, as `tests/vm` starts it in the virtual machine:
//! `dwerg-tty-desk <control socket> <wayland socket>`.

use dwerg_comp::{Compositor, Options};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::builder().with_default_directive(LevelFilter::INFO.into()).from_env_lossy();
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
    let mut arguments = std::env::args_os().skip(1);
    let mut next = || arguments.next().ok_or("too few arguments");
    let control = next()?.into();
    let socket = next()?.to_string_lossy().into_owned();
    let options = Options { socket: Some(socket), control: Some(control), pointer: true, ..Default::default() };
    Compositor::new(options, dwerg_tty::open)?.run()?;
    Ok(())
}

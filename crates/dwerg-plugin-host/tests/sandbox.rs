//! The sandbox is irreversible and applies to all threads, so this test runs without a test harness.

#[path = "../src/sandbox.rs"]
mod sandbox;

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::net::UnixDatagram;

fn denied<T>(result: io::Result<T>) {
    assert!(result.is_err_and(|error| error.raw_os_error() == Some(libc::EPERM)));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut inherited = File::open("/dev/zero")?;
    sandbox::limit_process()?;
    sandbox::restrict()?;

    denied(File::open("/dev/null"));
    denied(inherited.read(&mut [0]));
    denied(UnixDatagram::unbound());
    Ok(())
}

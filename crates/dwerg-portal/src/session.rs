//! The way to the compositor.

use std::{io, os::unix::net::UnixStream, path::PathBuf};

use wayland_client::Connection;

/// A new connection, and the same socket once more, to end it from another thread.
pub(crate) fn connect() -> io::Result<(Connection, UnixStream)> {
    let missing = |what| io::Error::new(io::ErrorKind::NotFound, what);
    let name = std::env::var_os("WAYLAND_DISPLAY").ok_or_else(|| missing("WAYLAND_DISPLAY is not set"))?;
    let path = PathBuf::from(name);
    let path = if path.is_absolute() {
        path
    } else {
        let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| missing("XDG_RUNTIME_DIR is not set"))?;
        PathBuf::from(folder).join(path)
    };
    let socket = UnixStream::connect(path)?;
    let own = socket.try_clone()?;
    Ok((Connection::from_socket(socket).map_err(io::Error::other)?, own))
}

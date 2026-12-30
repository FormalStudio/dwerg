//! The way to the compositor.

use std::{
    io,
    os::unix::{fs::FileExt, net::UnixStream},
    path::PathBuf,
};

use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_keyboard::{self, WlKeyboard},
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};

/// Where the compositor listens.
pub(crate) fn socket() -> io::Result<PathBuf> {
    let missing = |what| io::Error::new(io::ErrorKind::NotFound, what);
    let name = std::env::var_os("WAYLAND_DISPLAY").ok_or_else(|| missing("WAYLAND_DISPLAY is not set"))?;
    let path = PathBuf::from(name);
    if path.is_absolute() {
        return Ok(path);
    }
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| missing("XDG_RUNTIME_DIR is not set"))?;
    Ok(PathBuf::from(folder).join(path))
}

/// A new connection, and the same socket once more, to end it from another thread.
pub(crate) fn connect() -> io::Result<(Connection, UnixStream)> {
    let socket = UnixStream::connect(socket()?)?;
    let own = socket.try_clone()?;
    Ok((Connection::from_socket(socket).map_err(io::Error::other)?, own))
}

/// The layouts of the user's keyboard, in the words of XKB and with the zero at their end.
pub(crate) fn keymap() -> io::Result<Vec<u8>> {
    let (connection, _) = connect()?;
    let (globals, mut queue) = registry_queue_init::<Keymap>(&connection).map_err(io::Error::other)?;
    let seat: WlSeat = globals.bind(&queue.handle(), 1..=7, ()).map_err(io::Error::other)?;
    seat.get_keyboard(&queue.handle(), ());
    let mut keymap = Keymap(None);
    queue.roundtrip(&mut keymap).map_err(io::Error::other)?;
    keymap.0.unwrap_or_else(|| Err(io::Error::new(io::ErrorKind::NotFound, "there is no keyboard")))
}

struct Keymap(Option<io::Result<Vec<u8>>>);

delegate_noop!(Keymap: ignore WlSeat);

impl Dispatch<WlKeyboard, ()> for Keymap {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap { fd, size, .. } = event {
            let mut text = vec![0; size as usize];
            // Others have the same file, so where it is read to is not ours to move.
            state.0 = Some(std::fs::File::from(fd).read_exact_at(&mut text, 0).map(|()| text));
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Keymap {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

//! Layer-shell for every app: overlays, wallpapers and bars that are not the shell's. They are below the lock and the
//! authentication dialogs, and cannot take the keyboard from either.

use smithay::reexports::wayland_server::DisplayHandle;

/// The surfaces there are. WP 1H fills it in; until then no client is offered layer-shell.
#[derive(Debug)]
pub struct Layers {}

impl Layers {
    pub(crate) fn new(_display: &DisplayHandle) -> Self {
        Self {}
    }
}

//! Commits that wait for their turn: `fifo-v1` and `commit-timing-v1`, the tearing hint, and the frame callbacks of windows
//! nobody sees.

use smithay::reexports::wayland_server::DisplayHandle;

/// What is waiting. WP 1H fills it in; until then no client is offered any of it.
#[derive(Debug)]
pub struct Fifo {}

impl Fifo {
    pub(crate) fn new(_display: &DisplayHandle) -> Self {
        Self {}
    }
}

//! Commits whose buffer is not ready: the fence of a dmabuf, or a point on a `linux-drm-syncobj` timeline. Such a commit is
//! held back with Smithay's blockers, the surface keeps its last picture, and nothing on the compositor's thread waits.

use smithay::reexports::wayland_server::DisplayHandle;

/// What holds commits back. WP 1C fills it in; until then only shm buffers are taken, which are always ready.
#[derive(Debug)]
pub struct Sync {}

impl Sync {
    pub(crate) fn new(_display: &DisplayHandle) -> Self {
        Self {}
    }
}

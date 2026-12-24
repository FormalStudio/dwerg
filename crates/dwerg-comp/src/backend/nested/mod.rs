//! A backend that shows its outputs as windows of another compositor.

use super::{Backend, BackendError};

/// Connects to the compositor that `WAYLAND_DISPLAY` names. WP 1C writes it; until then it is unavailable.
pub fn open() -> Result<Box<dyn Backend>, BackendError> {
    Err(BackendError::Unavailable("the nested backend is not written yet".into()))
}

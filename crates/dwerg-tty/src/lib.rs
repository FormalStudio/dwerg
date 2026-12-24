//! The backend for real displays: DRM planes, variable refresh, the cursor plane, HDR metadata. Must never know a
//! protocol, a role or the layout; it gets a sampled frame and says when that was seen.
//!
//! WP 2A writes it. The interface is [`Backend`], and the features of Smithay it needs (`backend_drm`, `backend_gbm`,
//! `backend_session_libseat`, `backend_udev`) are added to the one Smithay line in the root `Cargo.toml` then.
#![warn(missing_docs)]

use dwerg_comp::{
    State,
    backend::{Backend, BackendError},
};
use smithay::reexports::calloop::LoopHandle;

/// Takes the seat and its displays.
pub fn open(_handle: &LoopHandle<'static, State>) -> Result<Box<dyn Backend>, BackendError> {
    Err(BackendError::Unavailable("real displays come with WP 2A; use --backend headless".into()))
}

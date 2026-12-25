//! What apps use beside windows and input: the clipboard, the way to the front, the list of windows, pictures of the screen,
//! blur behind a window, and which buffers to share. Who may see the ones that are not for everybody is [`access`](crate::access)'s to say.

mod activation;
mod blur;
mod capture;
mod feedback;
mod selection;
mod windows;

pub(crate) use capture::Of;

use dwerg_settings::Settings;
use smithay::reexports::wayland_server::DisplayHandle;

use crate::access::Access;

/// The state of all of them.
pub struct Protocols {
    selections: selection::Selections,
    activation: activation::Activation,
    windows: windows::Windows,
    buffers: feedback::Buffers,
    captures: capture::Captures,
    effects: blur::Effects,
}

impl Protocols {
    pub(crate) fn new(display: &DisplayHandle, access: &Access, settings: &Settings) -> Self {
        Self {
            selections: selection::Selections::new(display, access),
            activation: activation::Activation::new(display),
            windows: windows::Windows::new(display, access),
            buffers: feedback::Buffers::new(),
            captures: capture::Captures::new(display, access),
            effects: blur::Effects::new(display, &settings.appearance),
        }
    }
}

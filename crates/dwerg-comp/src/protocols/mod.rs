//! What apps use beside windows and input: the clipboard, the way to the front, the list of windows, pictures of the screen,
//! blur behind a window, a parent in another app, how displays are arranged, and which buffers to share. Who may see the ones that are not for everybody is [`access`](crate::access)'s to say.

mod activation;
mod apps;
mod barriers;
mod blur;
mod capture;
mod control;
mod displays;
mod feedback;
mod input_method;
mod obstruction;
pub(crate) mod selection;
mod share;
mod windows;

pub(crate) use blur::blurred_parts;
pub(crate) use capture::{Of, Recording, when_reached};

use dwerg_settings::Settings;
use smithay::{
    reexports::wayland_server::DisplayHandle,
    wayland::xdg_foreign::{XdgForeignHandler, XdgForeignState},
};

use crate::{State, access::Access};

/// The state of all of them.
pub struct Protocols {
    selections: selection::Selections,
    activation: activation::Activation,
    windows: windows::Windows,
    buffers: feedback::Buffers,
    captures: capture::Captures,
    effects: blur::Effects,
    displays: displays::Displays,
    obstruction: obstruction::Watches,
    shares: share::Shares,
    controls: control::Controls,
    barriers: barriers::Captures,
    apps: apps::Apps,
    methods: input_method::Methods,
    /// Windows that an app names for another one, as for the portal, whose dialog then belongs to it.
    foreign: XdgForeignState,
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
            displays: displays::Displays::new(display, access),
            obstruction: obstruction::Watches::new(display),
            shares: share::Shares::new(display, access),
            controls: control::Controls::default(),
            barriers: barriers::Captures::default(),
            apps: apps::Apps::default(),
            methods: input_method::Methods::default(),
            foreign: XdgForeignState::new::<State>(display),
        }
    }
}

impl XdgForeignHandler for State {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.protocols.foreign
    }
}

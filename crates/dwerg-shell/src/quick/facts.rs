//! What the quick settings show of the machine. GPUI draws a view again for each change of an entity that it was drawn
//! from, seen or not, so they are drawn from this copy, which stands still while they are closed.

use std::time::Instant;

use dwerg_services::{
    audio::{self, Choice, Device, Playing, Way},
    machine::{Known, network::Failure},
};
use dwerg_ui::gpui::{App, SharedString};

use super::layout::Level;
use crate::panel::Shown;

#[derive(Clone, Default, PartialEq)]
pub(super) struct Facts {
    pub machine: Known,
    /// The network that was not joined, and why.
    pub refused: Option<(String, Failure)>,
    pub speakers: Option<Device>,
    pub microphone: Option<Device>,
    pub outputs: Vec<Choice>,
    pub inputs: Vec<Choice>,
    pub apps: Vec<Playing>,
    pub is_recording: bool,
    /// How bright the built-in display is.
    pub light: Option<f64>,
    /// See [`Desktop::awake`](crate::model::Desktop::awake), with the same in words.
    pub awake: Option<Option<Instant>>,
    pub awake_until: Option<SharedString>,
    pub is_quiet: bool,
}

impl Facts {
    pub fn of(shown: &Shown, cx: &App) -> Self {
        let (machine, sound) = (shown.machine.read(cx), shown.sound.read(cx));
        let known = sound.known();
        Self {
            machine: machine.known().clone(),
            refused: machine.refused().cloned(),
            speakers: sound.device(Way::Out),
            microphone: sound.device(Way::In),
            outputs: known.devices(Way::Out),
            inputs: known.devices(Way::In),
            apps: sound.playing(),
            is_recording: known.is_recording(),
            light: shown.light.read(cx).level(),
            awake: shown.desktop.read(cx).awake,
            awake_until: shown.awake_until(cx),
            is_quiet: shown.notices.read(cx).is_quiet(),
        }
    }

    /// Why a network was not joined.
    pub fn refused(&self, name: &str) -> Option<Failure> {
        self.refused.as_ref().filter(|(of, _)| of == name).map(|(_, why)| *why)
    }

    /// How loud or bright what a slider is for is.
    pub fn level(&self, of: Level) -> Option<audio::Level> {
        let bright = |volume| audio::Level { volume, muted: false };
        match of {
            Level::Out => Some(self.speakers.as_ref()?.level),
            Level::In => Some(self.microphone.as_ref()?.level),
            Level::App(id) => Some(self.app(id)?.level),
            Level::Light => self.light.map(bright),
            Level::Keys => self.machine.keys.map(|keys| bright(keys.share())),
        }
    }

    pub fn app(&self, id: u32) -> Option<&Playing> {
        self.apps.iter().find(|app| app.id == id)
    }

    /// What is to be seen beside the tiles while no menu is open.
    pub fn front(&self) -> impl PartialEq + use<> {
        let levels = [Level::Out, Level::In, Level::Light].map(|of| self.level(of));
        (self.machine.battery, levels, self.is_recording, self.has_more(Level::Out), self.has_more(Level::In))
    }

    /// Whether a slider has a menu.
    pub fn has_more(&self, level: Level) -> bool {
        match level {
            Level::Out => self.outputs.len() > 1 || !self.apps.is_empty(),
            Level::In => self.inputs.len() > 1,
            _ => false,
        }
    }
}

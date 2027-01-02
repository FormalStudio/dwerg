//! What the quick settings show of the machine. GPUI draws a view again for each change of an entity that it was drawn
//! from, seen or not, so they are drawn from this copy, which stands still while they are closed.

use std::time::Instant;

use dwerg_protocol::client::dwerg_desktop_v1::NightLight;
use dwerg_services::{
    audio::{self, Choice, Device, Playing, Way},
    machine::{Known, network::Failure},
};
use dwerg_ui::gpui::{App, SharedString};

use super::layout::Level;
use crate::{
    apps::{Apps, Found, one_line},
    nearby::Sides,
    panel::Shown,
};

/// An app without a window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Away {
    pub app: Found,
    /// By which the portal knows it.
    pub id: String,
    pub instances: Vec<String>,
    pub offer: bool,
    /// What it says that it does.
    pub says: Option<SharedString>,
    /// It was asked to end, and has not yet.
    pub leaves: bool,
}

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
    pub night: Option<NightLight>,
    pub extra: Option<bool>,
    /// See [`Desktop::awake`](crate::model::Desktop::awake), with the same in words.
    pub awake: Option<Option<Instant>>,
    pub awake_until: Option<SharedString>,
    pub is_quiet: bool,
    /// The installed apps that run without a window, by their names.
    pub away: Vec<Away>,
    /// How the computer is shown to the devices near it, where that can be.
    pub nearby: Option<Sides>,
}

impl Facts {
    pub fn of(shown: &Shown, apps: &Apps, cx: &App) -> Self {
        let (machine, sound) = (shown.machine.read(cx), shown.sound.read(cx));
        let known = sound.known();
        let away = shown.background.read(cx).apps().filter_map(|(app, leaves, offer)| {
            let found = apps.find(Some(&app.id), "")?;
            // The portal can take several seconds to notice a new window.
            if shown.desktop.read(cx).windows.iter().any(|(id, window)| {
                window.app_id == app.id || apps.of_window(*id).is_some_and(|entry| entry.id == found.id)
            }) {
                return None;
            }
            let says = app.message.as_deref().map(one_line);
            Some(Away { app: found, id: app.id.clone(), instances: app.instances.clone(), offer, says, leaves })
        });
        let mut away: Vec<_> = away.collect();
        away.sort_by_cached_key(|away| away.app.name.to_lowercase());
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
            night: shown.desktop.read(cx).night,
            extra: shown.light.read(cx).extra(),
            awake: shown.desktop.read(cx).awake,
            awake_until: shown.awake_until(cx),
            is_quiet: shown.notices.read(cx).is_quiet(),
            away,
            nearby: shown.nearby.read(cx).sides(),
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
        let more = [Level::Out, Level::In].map(|of| self.has_more(of));
        (self.machine.battery, levels, self.is_recording, more, self.away.len())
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

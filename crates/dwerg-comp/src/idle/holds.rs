//! What holds the displays or the machine: one list, whatever name somebody asked by. A hold counts for as long as whoever
//! has it is there, and for the displays only while the session is not locked: nobody watches a film behind the lock. What
//! holds the displays holds the machine as well, and behind the lock only what asks for the machine does.

use std::collections::{BTreeSet, HashMap};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, View};
use smithay::reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface};

use crate::{
    State, TimerId,
    access::{Kind, Program},
    state::ClientState,
    surface::root_of,
};

/// What a program has asked for on a bus, all of it in one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// That the displays stay on.
    pub displays: bool,
    /// That the machine does not sleep.
    pub machine: bool,
    /// Who it is, as far as it can be read.
    pub program: Program,
    /// The apps that it says it asks for.
    pub apps: Vec<String>,
}

/// How many surfaces can hold the displays at a time.
const MOST: usize = 1024;

#[derive(Default)]
pub(super) struct Holds {
    /// The surfaces that something of `idle-inhibit` is for, and how many.
    surfaces: HashMap<WlSurface, u32>,
    asked: Vec<Asked>,
    /// Somebody has an inhibitor of logind's against `idle`. It does not say who, or for what.
    by_logind: bool,
    /// The user wants the machine awake, for good or until then.
    awake: Option<Option<(Time, TimerId)>>,
}

impl Holds {
    /// The surfaces that something of `idle-inhibit` is for.
    pub fn surfaces(&self) -> impl Iterator<Item = &WlSurface> {
        self.surfaces.keys()
    }

    /// All that programs ask for on the buses.
    pub fn asked(&self) -> &[Asked] {
        &self.asked
    }
}

/// What is held now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    /// The displays, by anything but a game.
    pub others: bool,
    /// The displays, by games.
    pub games: bool,
    /// The machine.
    pub machine: bool,
}

impl State {
    pub(super) fn idle_held(&self) -> Held {
        let mut held = Held::default();
        let holds = &self.idle.holds;
        let mut seen = self.seen_windows();
        let asks = holds.surfaces.keys().map(root_of).filter(|root| self.layers.output(root).is_some());
        seen.extend(asks.map(|root| (root, false)));
        for (root, fullscreen) in &seen {
            if *fullscreen || holds.surfaces.keys().any(|surface| root_of(surface) == *root) {
                *(if self.is_game(root) { &mut held.games } else { &mut held.others }) = true;
            }
        }
        if !holds.asked.is_empty() {
            let units = self.units_of_games();
            for asked in &holds.asked {
                let game = asked.program.game || asked.program.unit.as_ref().is_some_and(|unit| units.contains(unit));
                *(if game { &mut held.games } else { &mut held.others }) |= asked.displays;
                held.machine |= asked.machine;
            }
        }
        let awake = holds.awake.is_some();
        held.others |= awake || holds.by_logind;
        // What is only seen holds nothing behind the lock, or a film that was left open would empty the battery.
        if self.is_locked() {
            (held.others, held.games) = (false, false);
            held.machine |= awake;
        } else {
            held.machine |= held.others || held.games;
        }
        held
    }

    /// The windows on the workspaces that are shown, and whether each fills its screen.
    fn seen_windows(&self) -> Vec<(WlSurface, bool)> {
        let layout = self.desktop.layout();
        let shows = |output: &OutputId| {
            let shown = layout.active_workspace(*output);
            layout.workspaces(*output).filter(move |workspace| Some(workspace.id) == shown).flat_map(|it| &it.windows)
        };
        let outputs = self.outputs.ids();
        let windows = outputs.iter().flat_map(shows).filter_map(|id| layout.window(*id));
        let on_desktop = self.desktop.view() == View::Desktop;
        let seen = windows.filter(|window| !window.state.minimized);
        seen.filter_map(|window| Some((self.xdg.surface(window.id)?.clone(), window.state.fullscreen && on_desktop)))
            .collect()
    }

    /// The units that games run in. What starts a game holds the displays for it, and is in the same one.
    fn units_of_games(&self) -> BTreeSet<String> {
        let windows = self.desktop.layout().used().filter_map(|window| self.xdg.surface(window.id));
        let unit = |root: &WlSurface| match &root.client()?.get_data::<ClientState>()?.kind {
            Kind::App(program) => program.unit.clone(),
            _ => None,
        };
        windows.filter(|root| self.is_game(root)).filter_map(unit).collect()
    }

    /// Another surface holds the displays while it is seen, or one hold of it is gone.
    pub(super) fn hold_surface(&mut self, surface: WlSurface, on: bool) {
        #[allow(clippy::mutable_key_type, reason = "its hash is made of its number")]
        let surfaces = &mut self.idle.holds.surfaces;
        let new = !surfaces.contains_key(&surface);
        // They are looked at whenever a window changes. More of them than anybody needs hold nothing.
        if new && (!on || surfaces.len() >= MOST) {
            return;
        }
        let count = surfaces.entry(surface).or_default();
        *count = if on { *count + 1 } else { count.saturating_sub(1) };
        surfaces.retain(|surface, count| *count > 0 && surface.is_alive());
        self.holds_changed();
    }

    /// All that programs ask for on the buses now.
    pub(crate) fn asked_on_bus(&mut self, asked: Vec<Asked>) {
        self.idle.holds.asked = asked;
        self.holds_changed();
    }

    /// What logind says of its own inhibitors.
    pub(crate) fn held_by_logind(&mut self, held: bool) {
        self.idle.holds.by_logind = held;
        self.holds_changed();
    }

    /// The user wants the machine awake for so many seconds, for good, or not any more.
    pub(crate) fn keep_awake(&mut self, wanted: Option<Option<u32>>) {
        if let Some(Some((_, timer))) = self.idle.holds.awake.take() {
            self.cancel(timer);
        }
        self.idle.holds.awake = wanted.map(|seconds| {
            let end = self.now() + std::time::Duration::from_secs(seconds?.into());
            Some((end, self.at(end, |state| state.keep_awake(None))))
        });
        self.tell_awake();
        self.holds_changed();
    }

    /// How many seconds the user has the machine stay awake yet: 0 for not at all, and the most there are for good.
    pub(crate) fn awake_for(&self) -> u32 {
        match &self.idle.holds.awake {
            None => 0,
            Some(None) => u32::MAX,
            Some(Some((end, _))) => (*end - self.now()).as_secs_f64().ceil() as u32,
        }
    }
}

//! Which apps need every core of the processor, for whoever keeps the others on its efficient ones
//! (`dwerg-session housekeeping`). An app is known by the systemd unit that its process runs in, never by what a window calls
//! itself. It needs them while something of it is seen, and while it holds the displays or the machine.

use std::collections::BTreeMap;

use dwerg_layout::WindowId;
use smithay::reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface};

use crate::{
    State,
    access::{Kind, Program},
    bus::Needs,
    state::ClientState,
    surface::root_of,
};

#[derive(Default)]
pub(super) struct Rest {
    /// A window keeps its unit, also when the process that opened it has gone.
    units: BTreeMap<WindowId, String>,
    told: Vec<Needs>,
    changed: bool,
}

impl State {
    /// A window came, went, or is seen again or not any more, or somebody holds something else.
    pub(crate) fn needs_changed(&mut self) {
        self.idle.rest.changed = true;
    }

    /// Tells what the apps need when that is not the same any more. Once for each turn of the event loop, so that who is
    /// told hears of a window in the turn that draws its first pixel.
    pub(crate) fn tell_needs(&mut self) {
        if !std::mem::take(&mut self.idle.rest.changed) {
            return;
        }
        let needs = self.needs();
        if needs != self.idle.rest.told {
            self.idle.rest.told.clone_from(&needs);
            self.tell_bus(|bus| bus.apps_need(needs));
        }
    }

    /// What was told last.
    #[cfg(feature = "test-control")]
    pub(crate) fn told_needs(&self) -> &[Needs] {
        &self.idle.rest.told
    }

    fn needs(&mut self) -> Vec<Needs> {
        let windows = self.xdg.in_use();
        let mut before = std::mem::take(&mut self.idle.rest.units);
        for (window, _) in &windows {
            if let Some(unit) = before.remove(window).or_else(|| self.unit_of_window(*window)) {
                self.idle.rest.units.insert(*window, unit);
            }
        }
        // Whether each needs every core, and whether it is a game.
        let mut all = BTreeMap::<String, (bool, bool)>::new();
        for (window, is_used) in windows {
            let Some(unit) = self.idle.rest.units.get(&window) else { continue };
            let Some(root) = self.xdg.surface(window) else { continue };
            let holds = || self.idle.holds.surfaces().any(|surface| root_of(surface) == *root);
            let (every, game) = all.entry(unit.clone()).or_default();
            *every |= is_used || holds();
            *game |= self.is_game(root);
        }
        for asked in self.idle.holds.asked() {
            let Program { unit, game, .. } = &asked.program;
            if let Some(unit) = unit {
                let (every, is_game) = all.entry(unit.clone()).or_default();
                *every = true;
                *is_game |= game;
            }
            // The portal asks for apps that run in units of their own.
            for (_, (every, _)) in all.iter_mut().filter(|(unit, _)| asked.apps.iter().any(|app| is_of(unit, app))) {
                *every = true;
            }
        }
        all.into_iter().map(|(unit, (every_core, game))| Needs { unit, every_core, game }).collect()
    }

    fn unit_of_window(&mut self, window: WindowId) -> Option<String> {
        if self.xdg.x11_window(window).is_some() {
            return Program::of_process(self.x11_process_number(window)?).unit;
        }
        let client = self.xdg.surface(window).and_then(WlSurface::client)?;
        match &client.get_data::<ClientState>()?.kind {
            Kind::App(program) => program.unit.clone(),
            // What made the sandbox can be in another unit than what runs in it.
            Kind::Sandboxed { .. } => {
                let peer = client.get_credentials(&self.display).ok()?;
                Program::of_process(peer.pid.try_into().ok()?).unit
            }
            Kind::Shell | Kind::Lock => None,
        }
    }
}

/// Whether a unit is named after an app, in which a dash of its id is escaped.
fn is_of(unit: &str, app: &str) -> bool {
    !app.is_empty() && unit.split(['-', '@']).any(|part| part == app.replace('-', r"\x2d"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_is_an_apps_by_its_name() {
        assert!(is_of("app-flatpak-org.example.Call-2871.scope", "org.example.Call"));
        assert!(is_of(r"app-dwerg-org.example.Note\x2dPad@00af.service", "org.example.Note-Pad"));
        assert!(is_of("dbus-:1.2-org.gnome.Nautilus@0.service", "org.gnome.Nautilus"));
        assert!(!is_of("app-dwerg-org.example.Caller@1.service", "org.example.Call"));
        assert!(!is_of("app-dwerg-org.example.Call@1.service", ""));
    }
}

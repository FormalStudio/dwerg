//! Which Flatpaks have windows, for the portal, whose frontend ends one that has none and may not go on without. So an app is
//! known by its sandbox and never by what a window calls itself, and a window whose app cannot be known is said to be there.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use dwerg_layout::WindowId;
use dwerg_protocol::share::server::dwerg_share_manager_v1::DwergShareManagerV1;
use smithay::reexports::wayland_server::Resource;

use crate::{
    State,
    access::{Kind, Program},
    state::ClientState,
};

/// Whose a window is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Flatpak(String),
    Other,
    Unknown,
}

/// Who hears of the apps, and what was told last.
#[derive(Default)]
pub(super) struct Apps {
    followers: Vec<DwergShareManagerV1>,
    /// A window keeps its owner, and Xwayland is asked for that of an X11 one with a wait.
    owners: BTreeMap<WindowId, Owner>,
    told: BTreeSet<Owner>,
}

impl Apps {
    fn tell(&self, to: &DwergShareManagerV1) {
        for owner in &self.told {
            if let Owner::Flatpak(app_id) = owner {
                to.app(app_id.clone());
            }
        }
        to.apps((!self.told.contains(&Owner::Unknown)).into());
    }

    /// Nobody hears of them from here on.
    pub(super) fn forget(&mut self, follower: &DwergShareManagerV1) {
        self.followers.retain(|other| other != follower);
    }
}

impl State {
    pub(super) fn follow_apps(&mut self, follower: &DwergShareManagerV1) {
        if self.protocols.apps.followers.contains(follower) {
            return;
        }
        let is_new = self.look_at_apps();
        let apps = &mut self.protocols.apps;
        if is_new {
            apps.followers.iter().for_each(|other| apps.tell(other));
        }
        apps.tell(follower);
        apps.followers.push(follower.clone());
    }

    /// Tells of the apps when they are not the same any more. Once for each turn of the event loop.
    pub(crate) fn tell_apps(&mut self) {
        if !self.protocols.apps.followers.is_empty() && self.look_at_apps() {
            let apps = &self.protocols.apps;
            apps.followers.iter().for_each(|follower| apps.tell(follower));
        }
    }

    /// Whether there are others than before.
    fn look_at_apps(&mut self) -> bool {
        let apps = &self.protocols.apps;
        let windows = || self.desktop.layout().all_windows().map(|window| window.id);
        if windows().count() == apps.owners.len() && windows().all(|window| apps.owners.contains_key(&window)) {
            return false;
        }
        let before = std::mem::take(&mut self.protocols.apps.owners);
        let windows: Vec<_> = self.desktop.layout().all_windows().map(|window| window.id).collect();
        let owners: BTreeMap<_, _> = windows
            .into_iter()
            .map(|window| (window, before.get(&window).cloned().unwrap_or_else(|| self.owner(window))))
            .collect();
        let now = owners.values().filter(|owner| **owner != Owner::Other).cloned().collect();
        let apps = &mut self.protocols.apps;
        apps.owners = owners;
        std::mem::replace(&mut apps.told, now) != apps.told
    }

    fn owner(&mut self, window: WindowId) -> Owner {
        if self.xdg.x11_window(window).is_some() {
            let Some(process) = self.x11_process_number(window) else { return Owner::Unknown };
            let owner = of_program(&Program::of_process(process));
            // The one that connected can be gone, with another one of its app that goes on. One that is there still was there
            // to be read.
            let is_there = Path::new("/proc").join(process.to_string()).join("cgroup").exists();
            return if is_there { owner } else { Owner::Unknown };
        }
        let client = self.xdg.surface(window).and_then(Resource::client);
        match client.as_ref().and_then(|client| client.get_data::<ClientState>()).map(|data| &data.kind) {
            Some(Kind::Sandboxed { app_id: Some(app_id), .. }) => Owner::Flatpak(app_id.clone()),
            // An older Flatpak does not speak for what it starts.
            Some(Kind::App(program)) => of_program(program),
            Some(Kind::Sandboxed { app_id: None, .. }) | None => Owner::Unknown,
            Some(Kind::Shell | Kind::Lock) => Owner::Other,
        }
    }
}

/// The app of a program by the scope that Flatpak runs it in, `app-flatpak-<app>-<number>.scope`.
fn of_program(program: &Program) -> Owner {
    let app = program.unit.as_deref().and_then(|unit| {
        let name = unit.strip_prefix("app-flatpak-")?.strip_suffix(".scope")?;
        // A dash of the name itself is escaped, and nothing else that an app id can have in it is.
        Some(name.rsplit_once('-')?.0.replace(r"\x2d", "-"))
    });
    app.map_or(Owner::Other, Owner::Flatpak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flatpak_is_known_by_its_scope() {
        let of = |unit: &str| of_program(&Program { unit: Some(unit.into()), ..Program::default() });
        assert_eq!(of("app-flatpak-org.example.Call-2871.scope"), Owner::Flatpak("org.example.Call".into()));
        assert_eq!(of(r"app-flatpak-org.example.Note\x2dPad-7.scope"), Owner::Flatpak("org.example.Note-Pad".into()));
        assert_eq!(of("app-dwerg-org.example.Call@1.service"), Owner::Other);
        assert_eq!(of_program(&Program::default()), Owner::Other);
    }
}

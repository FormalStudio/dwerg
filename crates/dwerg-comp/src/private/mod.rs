//! Which parts of the scene to replace before a picture leaves the desktop.

mod entry;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{SyncSender, sync_channel},
};

use dwerg_layout::WindowId;
use dwerg_scene::{Color, NodeId, Replacement};
use dwerg_settings::Scheme;
use smithay::reexports::{
    calloop::{
        LoopHandle,
        channel::{Event, channel},
    },
    wayland_server::Resource,
};

use crate::{
    State,
    access::{Kind, Program},
    state::ClientState,
};

/// Remember each name until unmap. A rename can precede the answer about the old desktop file.
/// A client that keeps renaming itself must not grow the list without bound.
#[derive(Default)]
struct Identity {
    mapped: u64,
    missing: bool,
    names: BTreeMap<String, Option<bool>>,
}

const MOST_NAMES: usize = 8;

struct Lookup {
    window: WindowId,
    mapped: u64,
    name: String,
}

pub(crate) struct Private {
    windows: BTreeMap<WindowId, Identity>,
    look: SyncSender<Lookup>,
    serial: u64,
}

impl Private {
    /// A desktop file can be on a filesystem that never answers. No frame waits for it.
    pub(crate) fn new(handle: &LoopHandle<'static, State>) -> Result<Self, crate::Error> {
        let (look, reads) = sync_channel::<Lookup>(128);
        let (tell, answers) = channel();
        let receive = |event, (): &mut (), state: &mut State| {
            if let Event::Msg((Lookup { window, mapped, name }, requested)) = event
                && let Some(now) = state.private.windows.get_mut(&window)
                && now.mapped == mapped
                && let Some(answer) = now.names.get_mut(&name)
            {
                *answer = Some(requested);
                state.redraw_shares();
            }
        };
        handle.insert_source(answers, receive).map_err(|error| crate::Error::Loop(error.to_string()))?;
        std::thread::Builder::new().name("private-apps".into()).spawn(move || {
            let folders = entry::folders();
            for lookup in reads {
                let requested = entry::requested(&folders, &lookup.name);
                if tell.send((lookup, requested)).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { windows: BTreeMap::new(), look, serial: 0 })
    }

    pub(crate) fn forget(&mut self, window: WindowId) {
        self.windows.remove(&window);
    }
}

impl State {
    fn owner_id(&mut self, window: WindowId) -> Option<String> {
        if self.xdg.x11_window(window).is_some() {
            let program = Program::of_process(self.x11_process_number(window)?);
            return entry::unit(program.unit.as_deref()?);
        }
        let client = self.xdg.surface(window)?.client()?;
        match &client.get_data::<ClientState>()?.kind {
            Kind::App(program) => entry::unit(program.unit.as_deref()?),
            Kind::Sandboxed { app_id, .. } => app_id.clone(),
            _ => None,
        }
    }

    /// The app can supply its id after mapping. It cannot lift a known cover by renaming itself.
    pub(crate) fn identify_window(&mut self, window: WindowId) {
        let app = self.xdg.info(window).app_id;
        let owner = if self.private.windows.contains_key(&window) {
            None
        } else {
            // A lookup for a previous mapping of the same toplevel can still be in flight.
            self.private.serial += 1;
            self.owner_id(window)
        };
        let identity = self
            .private
            .windows
            .entry(window)
            .or_insert_with(|| Identity { mapped: self.private.serial, ..Identity::default() });
        identity.missing = app.trim().is_empty();
        for name in owner.into_iter().chain([app]) {
            if name.is_empty() || identity.names.contains_key(&name) || identity.names.len() >= MOST_NAMES {
                continue;
            }
            identity.names.insert(name.clone(), None);
            // If the queue is full the window stays covered.
            let _ = self.private.look.try_send(Lookup { window, mapped: identity.mapped, name });
        }
        self.redraw_shares();
    }

    fn redraw_shares(&mut self) {
        if self.outputs.lit_mirrors().next().is_some()
            || self.outputs.ids().into_iter().any(|id| self.wants_capture(id))
        {
            self.redraw_all();
        }
    }

    pub(crate) fn private_window(&self, mut window: WindowId) -> bool {
        for _ in 0..=self.private.windows.len() {
            let Some(identity) = self.private.windows.get(&window) else { return true };
            let private = |(name, answer): (&String, &Option<bool>)| {
                answer.is_none_or(|requested| self.settings.private_app(name, requested))
            };
            if identity.missing || identity.names.len() >= MOST_NAMES || identity.names.iter().any(private) {
                return true;
            }
            let Some(parent) = self.desktop.layout().window(window).and_then(|w| w.parent) else { return false };
            window = parent;
        }
        true
    }

    /// An app can put its own pixels in the cursor as well as in a menu.
    pub(crate) fn private_pointer(&self) -> bool {
        let focus = self.seats.pointer_handle().and_then(|pointer| pointer.current_focus());
        focus.and_then(|surface| self.xdg.window(&self.base_of(&surface))).is_some_and(|id| self.private_window(id))
    }

    pub(crate) fn private_cover(&self) -> Color {
        let dark = self.settings.appearance.style == Scheme::Dark;
        Color::from_argb(if dark { 0xff22_2226 } else { 0xfffa_fafb })
    }

    /// Only the frame for others sees these changes. The node with the title bar and all surfaces
    /// keeps its geometry, clips and motion. The shadow is its sibling.
    pub(crate) fn replacements(&self) -> BTreeMap<NodeId, Replacement> {
        let private: BTreeSet<_> =
            self.desktop.layout().all_windows().map(|w| w.id).filter(|id| self.private_window(*id)).collect();
        let cover = Replacement::Cover(self.private_cover());
        let mut changes = BTreeMap::new();
        changes.extend(private.iter().filter_map(|id| self.window_content(*id)).map(|node| (node, cover)));
        changes.extend(self.private_leaving().map(|node| (node, cover)));
        changes.extend(self.private_popups(&private).map(|node| (node, cover)));
        self.private_parts(&private, &mut changes);
        if self.private_pointer() {
            for id in self.outputs.ids() {
                if let Some(node) = self.cursor_node(id) {
                    changes.insert(node, Replacement::Omit);
                }
            }
        }
        if self.private_drag() {
            for id in self.outputs.ids() {
                if let Some(node) = self.desktop.layer(id, crate::desktop::Layer::Drag) {
                    changes.insert(node, Replacement::Omit);
                }
            }
        }
        changes
    }
}

//! Which parts of the scene to replace before a picture leaves the desktop.

mod entry;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{SyncSender, TrySendError, sync_channel},
};

use dwerg_layout::{Command, WindowId};
use dwerg_scene::{Color, NodeId, Replacement};
use dwerg_settings::{Scheme, Settings};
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
    inherited: bool,
    names: BTreeMap<String, Option<bool>>,
}

const MOST_NAMES: usize = 8;

struct Lookup {
    window: WindowId,
    mapped: u64,
    name: String,
}

/// Only a public picture can change its status during the closing animation.
pub(crate) struct Closing {
    hidden: bool,
    names: Vec<(String, bool)>,
}

impl Closing {
    pub(crate) fn hidden(&self, settings: &Settings) -> bool {
        self.hidden || self.names.iter().any(|(name, requested)| settings.private_app(name, *requested))
    }
}

pub(crate) struct Private {
    windows: BTreeMap<WindowId, Identity>,
    look: SyncSender<Lookup>,
    deferred: BTreeMap<WindowId, Vec<Lookup>>,
    serial: u64,
}

impl Private {
    /// A desktop file can be on a filesystem that never answers. No frame waits for it.
    pub(crate) fn new(handle: &LoopHandle<'static, State>) -> Result<Self, crate::Error> {
        let (look, reads) = sync_channel::<Lookup>(128);
        let (tell, answers) = channel();
        let receive = |event, (): &mut (), state: &mut State| {
            if let Event::Msg((lookup, requested)) = event
                && state.private.answer(lookup, requested)
            {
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
        Ok(Self::with_sender(look))
    }

    fn with_sender(look: SyncSender<Lookup>) -> Self {
        Self { windows: BTreeMap::new(), look, deferred: BTreeMap::new(), serial: 0 }
    }

    fn send(&mut self, lookup: Lookup) {
        if let Err(TrySendError::Full(lookup)) = self.look.try_send(lookup) {
            // At most MOST_NAMES per mapped window. Unmapping cancels all its unsent work.
            self.deferred.entry(lookup.window).or_default().push(lookup);
        }
    }

    fn answer(&mut self, Lookup { window, mapped, name }: Lookup, requested: bool) -> bool {
        // Even a stale reply means the worker took an item off the queue.
        if let Some(mut pending) = self.deferred.first_entry()
            && let Some(next) = pending.get_mut().pop()
        {
            if pending.get().is_empty() {
                pending.remove();
            }
            self.send(next);
        }
        let Some(now) = self.windows.get_mut(&window).filter(|now| now.mapped == mapped) else { return false };
        let Some(answer) = now.names.get_mut(&name) else { return false };
        *answer = Some(requested);
        true
    }

    pub(crate) fn forget(&mut self, window: WindowId) {
        self.windows.remove(&window);
        self.deferred.remove(&window);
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
        let mut reads = Vec::new();
        for name in owner.into_iter().chain([app]) {
            if name.is_empty() || identity.names.contains_key(&name) || identity.names.len() >= MOST_NAMES {
                continue;
            }
            identity.names.insert(name.clone(), None);
            reads.push(Lookup { window, mapped: identity.mapped, name });
        }
        for lookup in reads {
            self.private.send(lookup);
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

    /// The layout drops a transient relationship when the parent goes away or the client changes it.
    /// The child may still show the same private content right up to its own unmap.
    pub(crate) fn keep_inherited_privacy(&mut self, command: &Command) {
        match *command {
            Command::RemoveWindow(parent) if self.private_window(parent) => {
                for child in self.desktop.layout().all_windows().filter(|w| w.parent == Some(parent)) {
                    if let Some(identity) = self.private.windows.get_mut(&child.id) {
                        identity.inherited = true;
                    }
                }
            }
            Command::SetParent { window, parent } => {
                let old = self.desktop.layout().window(window).and_then(|w| w.parent);
                if old != parent
                    && old.is_some_and(|id| self.private_window(id))
                    && let Some(identity) = self.private.windows.get_mut(&window)
                {
                    identity.inherited = true;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn closing_privacy(&self, window: WindowId) -> Closing {
        let mut names = Vec::new();
        let hidden = self.private_by(window, |name, requested| {
            names.push((name.to_owned(), requested));
            self.settings.private_app(name, requested)
        });
        Closing { hidden, names }
    }

    pub(crate) fn private_window(&self, window: WindowId) -> bool {
        self.private_by(window, |name, requested| self.settings.private_app(name, requested))
    }

    fn private_by(&self, mut window: WindowId, mut check: impl FnMut(&str, bool) -> bool) -> bool {
        for _ in 0..=self.private.windows.len() {
            let Some(identity) = self.private.windows.get(&window) else { return true };
            let private =
                |(name, answer): (&String, &Option<bool>)| answer.is_none_or(|requested| check(name, requested));
            if identity.inherited
                || identity.missing
                || identity.names.len() >= MOST_NAMES
                || identity.names.iter().any(private)
            {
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
        self.private_tool_cursor()
            || focus
                .and_then(|surface| self.xdg.window(&self.base_of(&surface)))
                .is_some_and(|id| self.private_window(id))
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
        changes.extend(self.preview.hidden().map(|node| (node, Replacement::Omit)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_retries_when_even_a_stale_reply_comes_back() {
        let (send, receive) = sync_channel(1);
        let mut private = Private::with_sender(send);
        let window = WindowId::new(1).unwrap();
        let name = "org.example.Public".to_owned();
        private.send(Lookup { window, mapped: 1, name: name.clone() });
        private.forget(window);
        let names = BTreeMap::from([(name.clone(), None)]);
        private.windows.insert(window, Identity { mapped: 2, names, ..Identity::default() });
        private.send(Lookup { window, mapped: 2, name: name.clone() });
        assert!(!private.answer(receive.try_recv().unwrap(), false));
        assert_eq!(private.windows[&window].names[&name], None);
        assert!(private.answer(receive.try_recv().unwrap(), false));
        assert_eq!(private.windows[&window].names[&name], Some(false));
        assert!(private.deferred.is_empty());
    }

    #[test]
    fn unmap_cancels_the_lookup_waiting_for_a_free_slot() {
        let (send, receive) = sync_channel(1);
        let mut private = Private::with_sender(send);
        let first = WindowId::new(1).unwrap();
        let other = WindowId::new(2).unwrap();
        private.send(Lookup { window: first, mapped: 1, name: "org.example.First".into() });
        private.send(Lookup { window: other, mapped: 2, name: "org.example.Other".into() });
        assert!(private.deferred.contains_key(&other));
        private.forget(other);
        private.answer(receive.try_recv().unwrap(), false);
        assert!(private.deferred.is_empty());
        assert!(receive.try_recv().is_err());
    }
}

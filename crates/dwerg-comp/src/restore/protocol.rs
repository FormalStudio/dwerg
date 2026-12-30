//! `xdg-session-management-v1`: an app names its windows, and gets them back by these names after its next start.

use std::collections::BTreeMap;

use dwerg_layout::Window;
use dwerg_protocol::session::server::{
    xdg_session_manager_v1::{self, Reason, XdgSessionManagerV1},
    xdg_session_v1::{self, XdgSessionV1},
    xdg_toplevel_session_v1::{self, XdgToplevelSessionV1},
};
use rustix::rand::{GetRandomFlags, getrandom};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel,
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::{MOST_NAMES, MOST_SESSIONS, Restore, Session, Tag};
use crate::State;

/// What apps hold of it.
pub(super) struct Objects {
    /// The one object that each session in use has.
    sessions: BTreeMap<String, XdgSessionV1>,
    windows: Vec<Named>,
}

/// Whether a window is still followed by the name that its app gave it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Follows {
    /// The app holds the object.
    Object,
    /// The app gave the object up, which says nothing about the window. Another window can take the name.
    Name,
    /// The session of the app ended, and what was known of the window then is what is kept.
    Nothing,
}

/// A window in a session.
pub(super) struct Named {
    object: XdgToplevelSessionV1,
    surface: WlSurface,
    pub tag: Tag,
    /// Its app wants it back as it was.
    pub restores: bool,
    pub is_told: bool,
    pub follows: Follows,
}

impl Objects {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<State, XdgSessionManagerV1, _>(1, Manager);
        Self { sessions: BTreeMap::new(), windows: Vec::new() }
    }

    pub fn of(&self, surface: &WlSurface) -> Option<&Named> {
        self.windows.iter().find(|named| named.surface == *surface)
    }

    pub fn is_used(&self, session: &str) -> bool {
        self.sessions.contains_key(session)
    }

    /// Whether a window is followed by this name.
    pub fn has_named(&self, session: &str, name: &str) -> bool {
        self.with_name(session, name).any(|named| named.follows != Follows::Nothing)
    }

    fn with_name(&self, session: &str, name: &str) -> impl Iterator<Item = &Named> {
        self.windows.iter().filter(move |named| named.tag.session == session && named.tag.name == name)
    }

    /// Takes a name from the windows whose app does not hold the object any more, for another one has it now.
    fn retire(&mut self, tag: &Tag) {
        self.windows.retain(|named| named.follows == Follows::Object || named.tag != *tag);
    }

    pub fn forget(&mut self, surface: &WlSurface) {
        self.windows.retain(|named| named.surface != *surface);
    }

    pub fn tell(&mut self, surface: &WlSurface, is_back: bool) {
        if let Some(named) = self.windows.iter_mut().find(|named| named.surface == *surface)
            && !std::mem::replace(&mut named.is_told, true)
            && is_back
            && named.follows == Follows::Object
        {
            named.object.restored();
        }
    }
}

/// A name that nobody guesses, for whoever knows it gets the session.
fn new_id() -> Option<String> {
    let mut id = [0; 16];
    // The kernel gives as few as these at once or not at all.
    getrandom(&mut id, GetRandomFlags::empty())
        .inspect_err(|error| tracing::warn!(%error, "an app gets no session"))
        .ok()?;
    Some(format!("{:032x}", u128::from_ne_bytes(id)))
}

impl State {
    fn open_app_session(&mut self, object: XdgSessionV1, id: Option<String>) {
        let known = id.filter(|id| self.restore.session(id).is_some());
        if let Some(id) = known {
            if let Some(before) = self.restore.objects.sessions.get(&id).cloned() {
                before.replaced();
                self.close_app_session(&before, &id);
            }
            object.restored();
            // The one used last is at the end.
            self.restore.sessions.sort_by_key(|session| session.id == id);
            self.restore.objects.sessions.insert(id, object);
            return;
        }
        let Some(id) = object.data::<Of>().map(|of| of.0.clone()) else { return };
        object.created(id.clone());
        let Self { restore, .. } = self;
        restore.sessions.push(Session { id: id.clone(), names: BTreeMap::new() });
        restore.objects.sessions.insert(id, object);
        self.forget_old_sessions();
        self.session_changed();
    }

    /// As many as are too many, but none that an app has now.
    fn forget_old_sessions(&mut self) {
        while self.restore.sessions.len() > MOST_SESSIONS {
            let Restore { sessions, objects, .. } = &mut self.restore;
            let Some(at) = sessions.iter().position(|session| !objects.is_used(&session.id)) else { return };
            let gone = sessions.remove(at);
            self.forget_named(|tag| tag.session == gone.id);
        }
    }

    /// Its windows stay, and are followed no longer.
    fn close_app_session(&mut self, object: &XdgSessionV1, id: &str) {
        if self.restore.objects.sessions.get(id) != Some(object) {
            return;
        }
        self.end_names(id);
        self.restore.objects.sessions.remove(id);
    }

    /// The windows of a session are followed no longer. It keeps where they are now, or were to open.
    fn end_names(&mut self, session: &str) {
        let is_of = |named: &Named| named.tag.session == session && named.follows != Follows::Nothing;
        if !self.restore.objects.windows.iter().any(is_of) {
            return;
        }
        // An app that goes can take this away before its windows.
        self.windows_go();
        let ends = |named: &mut Named| {
            named.follows = Follows::Nothing;
            (named.surface.clone(), named.tag.clone())
        };
        let ended: Vec<_> = self.restore.objects.windows.iter_mut().filter(|named| is_of(named)).map(ends).collect();
        for (surface, tag) in ended {
            let Some(id) = self.xdg.window(&surface) else { continue };
            if let Some(window) = self.desktop.layout().window(id).cloned() {
                self.note_place(&tag, &window, true);
            } else if let Some(awaited) = self.awaited_by_name(&tag) {
                self.note_place(&tag, &Window { id, ..awaited }, false);
            }
        }
        self.session_changed();
    }

    /// Nobody asks for these any more.
    fn forget_named(&mut self, which: impl Fn(&Tag) -> bool) {
        self.restore.objects.windows.retain(|named| !which(&named.tag));
        self.wait_no_longer(|of| of.tag.as_ref().is_some_and(&which));
        self.session_changed();
    }

    /// The session of an object, unless another app has it now.
    fn session_of(&self, object: &XdgSessionV1) -> Option<String> {
        self.restore.objects.sessions.iter().find(|(_, other)| *other == object).map(|(id, _)| id.clone())
    }

    fn name_window(
        &mut self,
        session: &XdgSessionV1,
        object: XdgToplevelSessionV1,
        toplevel: &XdgToplevel,
        name: String,
        restores: bool,
    ) {
        let Some(id) = self.session_of(session) else { return };
        let Some(window) = self.xdg.of_toplevel(toplevel) else { return };
        let Some(surface) = self.xdg.surface(window).cloned() else { return };
        let objects = &self.restore.objects;
        if objects.of(&surface).is_some_and(|named| named.follows == Follows::Object) {
            return session.post_error(xdg_session_v1::Error::AlreadyAdded, "the window is in a session");
        }
        let is_known = self.restore.sessions.iter().any(|s| s.id == id && s.names.contains_key(&name));
        let is_held = objects.with_name(&id, &name).any(|named| named.follows == Follows::Object);
        if is_held || !restores && is_known {
            return session.post_error(xdg_session_v1::Error::NameInUse, "another window has this name");
        }
        if restores && self.xdg.has_begun(window) {
            return session.post_error(xdg_session_v1::Error::AlreadyMapped, "the window had its first commit");
        }
        let Some(known) = self.restore.session(&id) else { return };
        if known.names.len() >= MOST_NAMES && !is_known {
            return tracing::warn!("an app has named too many windows");
        }
        known.names.entry(name.clone()).or_default();
        let tag = Tag { session: id, name };
        // One that is new in the session and has its place already hears nothing.
        let is_told = !restores;
        let objects = &mut self.restore.objects;
        objects.retire(&tag);
        objects.forget(&surface);
        objects.windows.push(Named { object, surface, tag, restores, is_told, follows: Follows::Object });
        self.session_changed();
    }

    fn rename_window(&mut self, object: &XdgToplevelSessionV1, name: String) {
        let Restore { objects, sessions, .. } = &mut self.restore;
        let is_it = |named: &&mut Named| named.object == *object && named.follows == Follows::Object;
        let Some(named) = objects.windows.iter_mut().find(is_it) else { return };
        let session = sessions.iter_mut().find(|session| session.id == named.tag.session);
        let Some(session) = session.filter(|_| named.tag.name != name) else { return };
        if session.names.contains_key(&name) {
            return object.post_error(xdg_session_v1::Error::NameInUse, "another window has this name");
        }
        let place = session.names.remove(&named.tag.name).flatten();
        session.names.insert(name.clone(), place);
        let before = std::mem::replace(&mut named.tag.name, name);
        let tag = named.tag.clone();
        let waiting = self.restore.waiting.iter_mut().filter_map(|waiting| waiting.of.tag.as_mut());
        let tags = waiting.chain(self.restore.offered.values_mut());
        tags.filter(|of| of.session == tag.session && of.name == before).for_each(|of| *of = tag.clone());
        self.restore.objects.retire(&tag);
        self.session_changed();
    }
}

struct Manager;

impl GlobalDispatch2<XdgSessionManagerV1, State> for Manager {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgSessionManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager);
    }
}

impl Dispatch2<XdgSessionManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        manager: &XdgSessionManagerV1,
        request: xdg_session_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let xdg_session_manager_v1::Request::GetSession { id, reason, session_id } = request else { return };
        let used = session_id.as_ref().and_then(|id| state.restore.objects.sessions.get(id));
        let is_own = used.is_some_and(|object| object.client().is_some_and(|other| other.id() == client.id()));
        let known = session_id.filter(|id| state.restore.session(id).is_some());
        let Some(name) = known.clone().or_else(new_id) else {
            init.init(id, Of(String::new()));
            return;
        };
        let object = init.init(id, Of(name));
        if !matches!(reason, WEnum::Value(Reason::Launch | Reason::Recover | Reason::SessionRestore)) {
            return manager.post_error(xdg_session_manager_v1::Error::InvalidReason, "there is no such reason");
        }
        if is_own {
            return manager.post_error(xdg_session_manager_v1::Error::InUse, "the app has this session");
        }
        state.open_app_session(object, known);
    }
}

/// The session that an object was made for.
struct Of(String);

impl Dispatch2<XdgSessionV1, State> for Of {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        session: &XdgSessionV1,
        request: xdg_session_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        match request {
            xdg_session_v1::Request::AddToplevel { id, toplevel, name } => {
                let object = init.init(id, Handle);
                state.name_window(session, object, &toplevel, name, false);
            }
            xdg_session_v1::Request::RestoreToplevel { id, toplevel, name } => {
                let object = init.init(id, Handle);
                state.name_window(session, object, &toplevel, name, true);
            }
            xdg_session_v1::Request::RemoveToplevel { name } => {
                let Some(id) = state.session_of(session) else { return };
                if let Some(session) = state.restore.session(&id) {
                    session.names.remove(&name);
                }
                state.forget_named(|tag| tag.session == id && tag.name == name);
            }
            xdg_session_v1::Request::Remove => {
                let Some(id) = state.session_of(session) else { return };
                state.restore.sessions.retain(|session| session.id != id);
                state.restore.objects.sessions.remove(&id);
                state.forget_named(|tag| tag.session == id);
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, session: &XdgSessionV1) {
        state.close_app_session(session, &self.0);
        state.forget_old_sessions();
    }
}

/// The object for a window in a session.
struct Handle;

impl Dispatch2<XdgToplevelSessionV1, State> for Handle {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &XdgToplevelSessionV1,
        request: xdg_toplevel_session_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        if let xdg_toplevel_session_v1::Request::Rename { name } = request {
            state.rename_window(object, name);
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &XdgToplevelSessionV1) {
        let windows = &mut state.restore.objects.windows;
        if let Some(named) =
            windows.iter_mut().find(|named| named.object == *object && named.follows == Follows::Object)
        {
            named.follows = Follows::Name;
        }
    }
}

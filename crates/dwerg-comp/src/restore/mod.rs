//! Windows after a login, back where they were at the logout.
//!
//! The layout waits for them ([`Desktop::returning`]), so that workspaces, orders, shares and the homes on displays that are
//! away are those of the last session from the first frame on. Here is which new window is which of those: one that its app
//! names with `xdg-session-management-v1` ([`protocol`]) by that name, and any other by its app and the order in which the
//! app's windows open. Each is waited for once. What is not back after [`WAITS`] is let go, and opens like any new window.
//! That goes for places of windows with a name too, but for those that have closed since the login.
//!
//! The session is written a moment after it changes, so it is there after a crash too ([`file`]). When systemd ends a
//! session it stops the apps before the compositor. So while windows close, what was before the first of them is kept, and
//! that is what a logout writes. What is to be forgotten goes the same way as what is written ([`forget`]), so that no write
//! that was on its way brings it back.

mod file;
mod forget;
mod protocol;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Duration,
};

use dwerg_layout::{
    Command, Desktop, Memory, NewWindow, OutputId, Point, Rect, Size, Standing, Window, WindowId, WindowState,
    WorkspaceId,
};
use dwerg_protocol::saved::server::dwerg_forgetting_v1::DwergForgettingV1;
use dwerg_scene::Time;
use serde::{Deserialize, Serialize};
use smithay::reexports::{
    calloop::channel::{Event, channel},
    wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
};

use self::protocol::Follows;
use crate::{
    State, TimerId,
    access::Access,
    output::{Identity, recognise},
};

/// How long after the login a window can still take the place of an old one.
const WAITS: Duration = Duration::from_secs(60);
/// From a change until it is written, with all that change until then.
const SAVES: Duration = Duration::from_secs(3);
/// How long after a window has closed that can have been the beginning of a logout.
const ENDS: Duration = Duration::from_secs(10);
/// How many sessions of apps are remembered. The ones used longest ago go first.
const MOST_SESSIONS: usize = 256;
/// How many windows each of them can name.
const MOST_NAMES: usize = 256;

/// The name that an app gave a window, within a session of the app.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Tag {
    session: String,
    name: String,
}

/// What a window is known by after the next login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    window: WindowId,
    app: String,
    tag: Option<Tag>,
}

/// A window of the last session.
struct Waiting {
    of: Known,
    /// The new window that is to be it, and has no picture yet.
    by: Option<WindowId>,
}

/// Where a window was that its app has closed, and may open again by its name.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    output: OutputId,
    workspace: WorkspaceId,
    rect: Rect,
    state: WindowState,
    floats: Option<bool>,
    /// It was noted since the login, and not read from the file.
    #[serde(skip)]
    is_of_now: bool,
    /// The window that is there or is to open there. An app can give the name to another one while it is open.
    #[serde(skip)]
    held_by: Option<WindowId>,
}

/// A session of an app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Session {
    id: String,
    /// Its windows, each with its last place if it is closed.
    names: BTreeMap<String, Option<Place>>,
}

/// All that is written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Saved {
    version: u32,
    desktop: Memory,
    outputs: Vec<(OutputId, Identity)>,
    windows: Vec<Known>,
    /// The one used last at the end.
    sessions: Vec<Session>,
}

/// The number of that form. A file with another one is not read.
const VERSION: u32 = 1;

pub(crate) struct Restore {
    /// None where no session is kept: in a test, on the login screen, and in a window of another session.
    file: Option<file::File>,
    waiting: Vec<Waiting>,
    sessions: Vec<Session>,
    /// The windows that were told the size of a closed one with that name, and have no picture yet.
    offered: BTreeMap<WindowId, Tag>,
    objects: protocol::Objects,
    /// Every monitor that something can belong to.
    monitors: BTreeMap<OutputId, Identity>,
    save: Option<TimerId>,
    /// The session before the first of the windows closed that have closed since then.
    before: Option<(Time, Vec<u8>)>,
}

impl Restore {
    pub(crate) fn new(display: &DisplayHandle, access: &Access) -> Self {
        forget::offer(display, access);
        Self {
            file: None,
            waiting: Vec::new(),
            sessions: Vec::new(),
            offered: BTreeMap::new(),
            objects: protocol::Objects::new(display),
            monitors: BTreeMap::new(),
            save: None,
            before: None,
        }
    }

    fn session(&mut self, id: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    /// Notes which displays are there.
    pub(crate) fn displays_come<'a>(&mut self, all: impl Iterator<Item = (OutputId, &'a Identity)>) {
        self.monitors.extend(all.map(|(id, identity)| (id, identity.clone())));
    }
}

/// The place and size of its own that a window has.
fn own(window: &Window) -> Rect {
    window.restore.unwrap_or(window.rect)
}

impl State {
    fn restores(&self) -> bool {
        self.restore.file.is_some() && self.settings.session.restore
    }

    /// Takes up the session in this file, and keeps this one there. Before the layout hears of any output.
    pub(crate) fn recall(&mut self, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        let is_wanted = self.settings.session.restore;
        let (saved, last) = is_wanted.then(|| file::recall(&path)).flatten().unzip();
        let (tell, hears) = channel();
        let hear = |event, (): &mut (), state: &mut Self| {
            if let Event::Msg(done) = event {
                state.session_file_did(done);
            }
        };
        let started = self.handle.insert_source(hears, hear).map_err(|error| std::io::Error::other(error.to_string()));
        match started.and_then(|_| file::File::start(path, last.unwrap_or_default(), tell)) {
            Ok(file) => self.restore.file = Some(file),
            Err(error) => return tracing::warn!(%error, "no session is kept"),
        }
        if !is_wanted {
            return self.remove_session(None);
        }
        let Some(Saved { mut desktop, outputs, windows, mut sessions, .. }) = saved else { return };
        let numbers: BTreeMap<_, _> = self.backend.recall(&outputs).into_iter().collect();
        let to = |id: OutputId| numbers.get(&id).copied().unwrap_or(id);
        desktop.renumber(to);
        let places = sessions.iter_mut().flat_map(|session| session.names.values_mut()).flatten();
        places.for_each(|place| place.output = to(place.output));
        let last = desktop.windows().max();
        let Some(layout) = Desktop::returning(desktop) else { return };
        self.desktop.go_on(layout);
        last.into_iter().for_each(|last| self.xdg.count_from(last));
        self.restore.monitors = outputs.into_iter().map(|(id, identity)| (to(id), identity)).collect();
        self.restore.waiting = windows.into_iter().map(|of| Waiting { of, by: None }).collect();
        self.restore.sessions = sessions;
        self.after(WAITS, Self::end_the_wait);
    }

    fn session_file_did(&mut self, done: file::Done) {
        match done {
            file::Done::Written => self.restore.file.iter_mut().for_each(file::File::was_written),
            file::Done::Removed { asked: Some(asked), is_gone: true } => asked.done(),
            file::Done::Removed { asked: Some(asked), is_gone: false } => asked.failed(),
            file::Done::Removed { asked: None, .. } => {}
        }
    }

    /// The setting may be another one.
    pub(crate) fn restore_setting_changed(&mut self) {
        if self.restores() {
            return self.session_changed();
        }
        if self.restore.file.is_some() {
            self.forget_session(None);
        }
    }

    /// Waits for no window any longer, knows of no place of a closed one, and has the file go.
    fn forget_session(&mut self, asked: Option<DwergForgettingV1>) {
        let Restore { sessions, objects, .. } = &mut self.restore;
        sessions.retain(|session| objects.is_used(&session.id));
        for session in sessions {
            session.names.retain(|name, place| {
                *place = None;
                objects.has_named(&session.id, name)
            });
        }
        self.wait_no_longer(|_| true);
        // Last, for what goes from the layout has the session written again.
        self.remove_session(asked);
    }

    /// Has the file go, and writes nothing that was to be written before.
    fn remove_session(&mut self, asked: Option<DwergForgettingV1>) {
        self.restore.before = None;
        if let Some(timer) = self.restore.save.take() {
            self.cancel(timer);
        }
        let refused = match &self.restore.file {
            Some(file) => file.remove(asked),
            None => asked,
        };
        if let Some(asked) = refused {
            // The answer destroys the object, which the request that makes it still writes to.
            self.handle.insert_idle(move |_| asked.failed());
        }
    }

    fn end_the_wait(&mut self) {
        let layout = self.desktop.layout();
        let is_open = |place: &Place| place.held_by.is_some_and(|id| layout.window(id).is_some());
        for place in self.restore.sessions.iter_mut().flat_map(|session| session.names.values_mut()) {
            place.take_if(|place| !place.is_of_now && !is_open(place));
        }
        self.wait_no_longer(|_| true);
        self.session_changed();
    }

    /// Lets go of windows of the last session. A new one that was told to be one of them and has no picture yet hears that it
    /// is not, and so does one whose closed window has no place any more.
    fn wait_no_longer(&mut self, which: impl Fn(&Known) -> bool) {
        let gone: Vec<_> = self.restore.waiting.extract_if(.., |waiting| which(&waiting.of)).collect();
        for waiting in &gone {
            self.apply_for_an_app(Command::LetGo(waiting.of.window));
        }
        gone.into_iter().filter_map(|waiting| waiting.by).for_each(|id| self.configure_again(id));
        let offered: Vec<_> = self.restore.offered.keys().copied().collect();
        for id in offered {
            if self.place_of_name(id).is_none() {
                self.restore.offered.remove(&id);
                self.configure_again(id);
            }
        }
    }

    /// A window of the last session that has this name and is waited for.
    fn awaited_by_name(&self, tag: &Tag) -> Option<Window> {
        let waiting = self.restore.waiting.iter().find(|waiting| waiting.of.tag.as_ref() == Some(tag))?;
        self.desktop.layout().awaited().find(|window| window.id == waiting.of.window).cloned()
    }

    fn note_place(&mut self, tag: &Tag, window: &Window, is_of_now: bool) {
        let Some(output) = self.output_with(window.workspace).filter(|_| self.restores()) else { return };
        let (rect, state, floats, workspace) = (own(window), window.state, window.floats, window.workspace);
        if let Some(place) = self.restore.session(&tag.session).and_then(|session| session.names.get_mut(&tag.name)) {
            *place = Some(Place { output, workspace, rect, state, floats, is_of_now, held_by: Some(window.id) });
            // It can have been the place that another window was to open in.
            self.wait_no_longer(|_| false);
        }
    }

    /// The window of the last session that a new one is, as far as that can be said already.
    pub(crate) fn window_before(&mut self, id: WindowId, new: &NewWindow) -> Option<WindowId> {
        let can = new.parent.is_none() && new.standing == Standing::Listed && self.corner_in_hand(id).is_none();
        if !can {
            self.is_not_back(id);
            // The name is that of this window now, wherever it is.
            let named = self.xdg.surface(id).and_then(|surface| self.restore.objects.of(surface));
            if let Some(tag) = named.map(|named| named.tag.clone()) {
                self.wait_no_longer(|of| of.tag.as_ref() == Some(&tag));
            }
            return None;
        }
        if let Some(waiting) = self.restore.waiting.iter().find(|waiting| waiting.by == Some(id)) {
            return Some(waiting.of.window);
        }
        let app = self.xdg.info(id).app_id;
        let named = self.xdg.surface(id).and_then(|surface| self.restore.objects.of(surface));
        let is_it = |of: &Known| match named {
            Some(named) => named.restores && of.tag.as_ref() == Some(&named.tag),
            None => of.tag.is_none() && !app.is_empty() && of.app == app,
        };
        let waiting = self.restore.waiting.iter_mut().find(|waiting| waiting.by.is_none() && is_it(&waiting.of))?;
        waiting.by = Some(id);
        Some(waiting.of.window)
    }

    /// How a new window will be in the place of one of the last session.
    pub(crate) fn as_before(&self, awaited: WindowId, new: &NewWindow) -> Option<(Window, Size)> {
        let layout = self.desktop.layout();
        let size = own(layout.awaited().find(|window| window.id == awaited)?).size();
        let window = NewWindow { size, ..new.clone() };
        let layout = layout.imagine(Command::ReturnWindow { awaited, window });
        Some((layout.window(new.id)?.clone(), size))
    }

    /// A window that was to be one of the last session is gone before its first picture, or is something else.
    pub(crate) fn is_not_back(&mut self, id: WindowId) {
        self.restore.waiting.iter_mut().filter(|waiting| waiting.by == Some(id)).for_each(|waiting| waiting.by = None);
    }

    /// A window has its first picture, and its place with that, or is gone before.
    pub(crate) fn is_offered_no_more(&mut self, id: WindowId) {
        self.restore.offered.remove(&id);
    }

    /// A window has the place of the one that it was.
    pub(crate) fn is_back(&mut self, awaited: WindowId) {
        self.restore.waiting.retain(|waiting| waiting.of.window != awaited);
    }

    /// Gives a new window the place that one with its name had when that was closed.
    pub(crate) fn place_by_name(&self, new: &mut NewWindow) {
        let Some(place) = self.place_of_name(new.id) else { return };
        let layout = self.desktop.layout();
        new.output = Some(place.output).filter(|id| layout.output(*id).is_some()).or(new.output);
        let is_there = |id: WorkspaceId| new.output.is_some_and(|on| layout.workspaces(on).any(|w| w.id == id));
        new.workspace = Some(place.workspace).filter(|id| is_there(*id));
        let on = new.workspace.or_else(|| layout.active_workspace(new.output?));
        // Among tiles a place of its own would have it float.
        let is_free = on.is_some_and(|on| layout.is_free(on)) || place.floats == Some(true);
        let Rect { x, y, width, height } = place.rect;
        new.place = is_free.then(|| Point::new(x, y));
        if new.size == Size::default() {
            // The file can say any size, and the app is to draw it.
            let room = new.output.and_then(|id| layout.output(id)).map(|output| output.rect.size()).unwrap_or_default();
            new.size = Size::new(width.clamp(0., room.width), height.clamp(0., room.height));
        }
        (new.sized, new.floats) = (true, place.floats);
        new.state = WindowState { minimized: false, ..place.state };
    }

    fn place_of_name(&self, id: WindowId) -> Option<Place> {
        let Restore { offered, objects, sessions, .. } = &self.restore;
        let named = self.xdg.surface(id).and_then(|surface| objects.of(surface)).filter(|named| named.restores);
        // An app may give up the object of a name before the first picture, which changes nothing about the window.
        let tag = offered.get(&id).or_else(|| Some(&named?.tag))?;
        let session = sessions.iter().find(|session| session.id == tag.session)?;
        let place = (*session.names.get(&tag.name)?)?;
        // One that was told it is new stays that, also when the place is free by its first picture.
        let is_free = place.held_by.is_none() && named.is_some_and(|named| !named.is_told);
        (is_free || place.held_by == Some(id)).then_some(place)
    }

    /// Whether the place that is kept for a name is that of this window.
    fn has_place(&self, id: WindowId, tag: &Tag) -> bool {
        let session = self.restore.sessions.iter().find(|session| session.id == tag.session);
        let place = session.and_then(|session| session.names.get(&tag.name)?.as_ref());
        place.is_some_and(|place| place.held_by == Some(id))
    }

    /// Before the first configure of a window that is in a session of its app.
    pub(crate) fn tell_restored(&mut self, id: WindowId, is_back: bool) {
        let is_offered = !is_back && self.place_of_name(id).is_some();
        let Some(surface) = self.xdg.surface(id) else { return };
        if (is_back || is_offered)
            && let Some(named) = self.restore.objects.of(surface)
        {
            let tag = named.tag.clone();
            let names = self.restore.session(&tag.session).map(|session| &mut session.names);
            if let Some(place) = names.and_then(|names| names.get_mut(&tag.name)?.as_mut()) {
                place.held_by = Some(id);
            }
            if is_offered {
                self.restore.offered.insert(id, tag);
            }
        }
        self.restore.objects.tell(surface, is_back || is_offered);
    }

    /// A window is about to close, if it is there.
    pub(crate) fn window_goes(&mut self, id: WindowId, surface: &WlSurface) {
        let Some(window) = self.desktop.layout().window(id).cloned() else { return };
        // The second time it has no app any more.
        if self.xdg.surface(id).is_some() {
            self.windows_go();
        }
        let named = self.restore.objects.of(surface).filter(|named| named.follows != Follows::Nothing);
        if let Some(tag) = named.map(|named| named.tag.clone()) {
            self.note_place(&tag, &window, true);
        }
    }

    /// Its name in a session is free for another one, and so is its place.
    pub(crate) fn window_is_gone(&mut self, id: WindowId, surface: &WlSurface) {
        self.restore.objects.forget(surface);
        let places = self.restore.sessions.iter_mut().flat_map(|session| session.names.values_mut()).flatten();
        places.filter(|place| place.held_by == Some(id)).for_each(|place| place.held_by = None);
    }

    /// Keeps the session as it is before windows close, unless one has closed just now.
    fn windows_go(&mut self) {
        let now = self.now();
        let is_first = self.restore.before.as_ref().is_none_or(|(since, _)| now >= *since + ENDS);
        if !self.restores() || self.is_ending() || !is_first {
            return;
        }
        self.restore.before = self.session_now().map(|session| (now, session));
        if let Some(timer) = self.restore.save.take() {
            self.cancel(timer);
        }
        self.restore.save = Some(self.after(ENDS, Self::save_session));
    }

    /// Something that is written may be different.
    pub(crate) fn session_changed(&mut self) {
        if self.restores() && self.restore.save.is_none() && !self.is_ending() {
            self.restore.save = Some(self.after(SAVES, Self::save_session));
        }
    }

    fn save_session(&mut self) {
        self.restore.save = None;
        if !self.restores() || self.is_ending() {
            return;
        }
        self.restore.before = None;
        let Some(session) = self.session_now() else { return };
        if let Some(file) = &mut self.restore.file
            && !file.write(session)
        {
            self.session_changed();
        }
    }

    /// Writes the session at its end. When the user did not ask for that, apps may have been stopped before.
    pub(crate) fn keep_session(&mut self, by_user: bool) {
        if !self.restores() || self.is_ending() {
            return;
        }
        let now = self.now();
        let before = self.restore.before.take().filter(|(since, _)| !by_user && now < *since + ENDS);
        let session = before.map(|(_, session)| session).or_else(|| self.session_now());
        if let Some((file, session)) = self.restore.file.as_mut().zip(session) {
            file.write_last(session);
        }
    }

    /// Has each name be that of one window, and no place that of a window which is written itself.
    fn write_each_once(&self, windows: &mut [Known], sessions: &mut [Session]) {
        // The name of one that is still waited for can be that of a new window by now.
        let waits = |known: &Known| self.xdg.surface(known.window).is_none();
        let mut named = BTreeSet::new();
        for awaited in [false, true] {
            for known in windows.iter_mut().filter(|known| waits(known) == awaited) {
                known.tag.take_if(|tag| !named.insert(tag.clone()));
            }
        }
        for Session { id, names } in sessions {
            for (name, place) in names {
                let is_named = named.contains(&Tag { session: id.clone(), name: name.clone() });
                place.take_if(|place| is_named || windows.iter().any(|known| Some(known.window) == place.held_by));
            }
        }
    }

    /// What is written of the session.
    fn session_now(&self) -> Option<Vec<u8>> {
        let known = |id: WindowId| {
            let waiting = || self.restore.waiting.iter().find(|waiting| waiting.of.window == id);
            let Some(surface) = self.xdg.surface(id) else { return Some(waiting()?.of.clone()) };
            let named = self.restore.objects.of(surface);
            // Its session has ended with the place in it, which is what comes back.
            if named.is_some_and(|named| named.follows == Follows::Nothing && self.has_place(id, &named.tag)) {
                return None;
            }
            let tag = named.filter(|named| named.follows != Follows::Nothing).map(|named| named.tag.clone());
            let app = self.xdg.info(id).app_id;
            (tag.is_some() || !app.is_empty()).then_some(Known { window: id, app, tag })
        };
        let desktop = self.desktop.layout().remember(|id| known(id).is_some());
        let mut windows: Vec<_> = desktop.windows().filter_map(known).collect();
        let mut sessions = self.restore.sessions.clone();
        self.write_each_once(&mut windows, &mut sessions);
        let places = sessions.iter().flat_map(|session| session.names.values()).flatten();
        let mut named = desktop.outputs();
        named.extend(places.map(|place| place.output));
        let monitors = self.restore.monitors.iter().filter(|(id, _)| named.contains(id));
        let outputs = monitors.map(|(id, identity)| (*id, identity.clone())).collect();
        let saved = Saved { version: VERSION, windows, outputs, desktop, sessions };
        serde_json::to_vec(&saved).inspect_err(|error| tracing::warn!(%error, "the session cannot be written")).ok()
    }
}

/// The numbers that displays of a session before have now: those they were given already, or `new` ones. For a backend
/// whose own displays are these.
pub fn renumbered(
    there: &[(OutputId, Identity)],
    known: &[(OutputId, Identity)],
    mut new: impl FnMut(OutputId, &Identity) -> Option<OutputId>,
) -> Vec<(OutputId, OutputId)> {
    let identities: Vec<_> = there.iter().map(|(_, identity)| identity.clone()).collect();
    let is_known: BTreeMap<_, _> =
        recognise(known, &identities).into_iter().zip(there).filter_map(|(had, (id, _))| Some((had?, *id))).collect();
    let number = |(had, identity): &(OutputId, Identity)| {
        Some((*had, is_known.get(had).copied().or_else(|| new(*had, identity))?))
    };
    known.iter().filter_map(number).collect()
}

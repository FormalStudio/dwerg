//! The compositor's side of the role protocol. `docs/PROTOCOL.md` says how each role behaves.
//!
//! A drag to a workspace waits for WP 1F, and `wallpaper` and `recolour` for WP 2P.

mod bars;
mod brightness;
mod desktop;
mod dialogs;
mod layout;
mod lock;
mod motion;
mod parts;
mod place;
mod surface;
mod typing;

use std::collections::{BTreeMap, BTreeSet};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{Insets, OutputId, Point, Rect, Size, View, WindowId};
use dwerg_protocol::server::{
    dwerg_desktop_v1::{DwergDesktopV1, WindowAction},
    dwerg_input_method_v1::Modifiers,
    dwerg_shell_v1::{self, DwergShellV1, Error, Role},
    dwerg_surface_v1::{self, Attach, DwergSurfaceV1, Placement, Reason, Visibility},
};
use dwerg_scene::{Color, Content, ContentId, Material, Node, NodeId, ProgressId, RectValue, Snap, Value};
use smithay::{
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource, WEnum, protocol::wl_surface::WlSurface,
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::{
        Dispatch2, GlobalDispatch2,
        compositor::{Cacheable, give_role, with_states},
    },
};

pub(crate) use motion::rests_at;
use place::Spot;

use crate::{
    State, TimerId,
    access::{Access, Kind, Restricted},
    desktop::Layer,
    input::hotkeys::is_shells,
    lock::LockObject,
    output::{Outputs, Reserver},
    state::ClientState,
    surface::{Laid, picture_size, surface_size},
};

impl RoleSurface {
    fn is_input(&self) -> bool {
        self.role == Role::Osd && matches!(self.name.as_str(), "keyboard" | "candidates")
    }

    fn is_question(&self) -> bool {
        self.role == Role::Dialog && matches!(self.name.as_str(), "ask" | "authentication")
    }

    fn above_keyboard(&self) -> bool {
        self.role == Role::Dialog || self.role == Role::Popup && self.placement == Placement::Center
    }

    fn is_moment(&self) -> bool {
        self.role == Role::Osd && self.name == "headphones"
    }

    fn has_results(&self) -> bool {
        self.role == Role::Search && self.parts.iter().any(|p| p.kind == dwerg_surface_v1::Kind::Picture)
    }
}

/// How a panel comes in on a display that was lit without it.
const PANEL_FADE: Style = Style::new(200, Curve::EaseOutQuad);

/// A surface with a role.
struct RoleSurface {
    object: DwergSurfaceV1,
    surface: WlSurface,
    role: Role,
    name: String,
    /// The output it was made for, or none when it goes with the output in use.
    fixed: Option<OutputId>,
    /// The output it is on.
    on: OutputId,
    /// Has the material and the corners, and holds the surface's tree. Made with the first picture.
    node: Option<NodeId>,
    /// Under the search picture, including while its results are going away.
    backdrop: Option<NodeId>,
    /// The size asked for, what was sent, and whether any of that was acknowledged.
    asked: (i32, i32),
    sent: Option<Sent>,
    acknowledged: bool,
    open: bool,
    /// It is somewhere, as nothing is over it.
    shown: bool,
    /// What it was told, which is also hidden while the session is locked or its output is off.
    seen: bool,
    /// An OSD that has opened behind the lock, so it is seen over that.
    over_lock: bool,
    /// Until when it is on its way.
    motion: Option<TimerId>,
    opening: Option<motion::Opening>,
    keyboard: bool,
    radius: Option<f64>,
    anchors: Vec<(DwergSurfaceV1, Rect)>,
    placement: Placement,
    /// Where an open popup is, which stays while it is open.
    spot: Option<Spot>,
    /// The point of the desktop it was asked for at, if not at the pointer.
    at: Option<Point>,
    /// What it was made for.
    wanted: Option<motion::Wanted>,
    parts: Vec<parts::Part>,
    pieces: Vec<parts::Piece>,
    /// The picture that the pieces were cut from.
    laid: Option<Laid>,
    tracks: BTreeMap<u32, parts::Track>,
    targets: Vec<parts::Target>,
    /// The update that has no answer yet, and the first and the last one there were.
    update: Option<Serial>,
    updates: Option<(Serial, Serial)>,
    typing: Option<typing::Typing>,
    commits: u64,
    #[cfg(feature = "test-control")]
    size_requests: u64,
}

/// The configures so far.
struct Sent {
    bounds: (i32, i32),
    first: Serial,
    last: Serial,
}

impl Sent {
    fn has(&self, serial: u32) -> bool {
        let serial = Serial::from(serial);
        serial.is_no_older_than(&self.first) && self.last.is_no_older_than(&serial)
    }
}

/// What takes effect with the next commit, which can be long after that when its buffer is not ready.
#[derive(Default)]
struct Pending {
    open: bool,
    asked: Option<(i32, i32)>,
    radius: Option<f64>,
    parts: List<parts::Part>,
    tracks: Vec<parts::SetTrack>,
    targets: List<parts::Target>,
    ready: Option<Serial>,
}

/// What a surface has several of. More can be added to those of a commit that still waits, so the last ones that were said
/// are kept here, and a commit that changes them takes all of them along.
struct List<T> {
    all: Vec<T>,
    is_changed: bool,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self { all: Vec::new(), is_changed: false }
    }
}

impl<T: Clone> List<T> {
    fn clear(&mut self) {
        (self.all, self.is_changed) = (Vec::new(), true);
    }

    fn push(&mut self, one: T) {
        self.all.push(one);
        self.is_changed = true;
    }

    /// The one that was added last, until it is committed.
    fn last(&mut self) -> Option<&mut T> {
        self.all.last_mut().filter(|_| self.is_changed)
    }

    fn commit(&mut self) -> Self {
        let is_changed = std::mem::take(&mut self.is_changed);
        Self { all: if is_changed { self.all.clone() } else { Vec::new() }, is_changed }
    }

    fn merge_into(self, into: &mut Self) {
        if self.is_changed {
            *into = self;
        }
    }

    fn changed(self) -> Option<Vec<T>> {
        self.is_changed.then_some(self.all)
    }
}

impl Cacheable for Pending {
    fn commit(&mut self, _: &DisplayHandle) -> Self {
        Self {
            open: std::mem::take(&mut self.open),
            asked: self.asked.take(),
            radius: self.radius.take(),
            parts: self.parts.commit(),
            tracks: std::mem::take(&mut self.tracks),
            targets: self.targets.commit(),
            ready: self.ready.take(),
        }
    }

    fn merge_into(self, into: &mut Self, _: &DisplayHandle) {
        into.open |= self.open;
        into.asked = self.asked.or(into.asked);
        into.radius = self.radius.or(into.radius);
        self.parts.merge_into(&mut into.parts);
        into.tracks.extend(self.tracks);
        self.targets.merge_into(&mut into.targets);
        into.ready = self.ready.or(into.ready);
    }
}

fn pending<T>(surface: &WlSurface, change: impl FnOnce(&mut Pending) -> T) -> T {
    with_states(surface, |states| change(states.cached_state.get::<Pending>().pending()))
}

/// Takes back an opening that waits for a picture.
fn opens_no_more(surface: &WlSurface) {
    with_states(surface, |states| states.cached_state.get::<Pending>().current().open = false);
}

/// The last picture of a surface that is always open, after the shell died.
struct Ghost {
    role: Role,
    name: String,
    on: OutputId,
    node: NodeId,
    pictures: Vec<ContentId>,
    tracks: BTreeMap<u32, parts::Track>,
}

/// What the shell has made, and what it follows.
pub struct Shell {
    surfaces: Vec<RoleSurface>,
    keyboard: Option<(OutputId, f64)>,
    lifted: Option<(WindowId, Rect, Rect)>,
    ghosts: Vec<Ghost>,
    desktops: Vec<DwergDesktopV1>,
    brightness: brightness::Brightness,
    layout: layout::Provider,
    /// The windows it knows, which the layout has forgotten by the time it says that one is gone.
    listed: BTreeSet<WindowId>,
    /// Its rows go from right to left, and so do the arrow keys in them.
    pub(crate) is_rtl: bool,
    /// Those that call themselves something else since it was last told, and whether it is too early to tell it again.
    renamed: BTreeSet<WindowId>,
    told_names: bool,
    /// Which of Caps Lock and Num Lock are on.
    lock_keys: Modifiers,
    /// How far each window is pointed at, for the parts that show it.
    hovers: BTreeMap<WindowId, ProgressId>,
    /// The window whose preview is pointed at.
    hovered: Option<WindowId>,
    /// What darkens each output behind a dialog.
    dims: BTreeMap<OutputId, NodeId>,
    wanted: Option<motion::Wanted>,
    /// The window whose menu was opened last, and what could be done with it.
    menu: Option<(WindowId, WindowAction)>,
    keys: typing::Keys,
    /// One has come since the session began.
    known: bool,
    /// The panels of these outputs fade in when they come.
    late: BTreeSet<OutputId>,
    bars: bars::Bars,
}

/// One surface of the shell, for tests.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceInfo {
    /// Its role, by its number in the protocol.
    pub role: u32,
    /// Its name.
    pub name: String,
    /// Where it is.
    pub output: OutputId,
    /// The pixels of its picture, once it has one.
    pub picture: Option<(u32, u32)>,
    /// Where it is on its output at rest, once it has a picture.
    pub rect: Option<Rect>,
    /// Whether it is open.
    pub open: bool,
    /// Commits so far.
    pub commits: u64,
    /// How often the shell has asked for a size.
    #[cfg(feature = "test-control")]
    pub size_requests: u64,
}

impl Shell {
    pub(crate) fn new(display: &DisplayHandle, access: &Access) -> Self {
        let filter = Box::new(access.filter(Restricted::Role));
        display.create_global::<State, DwergShellV1, _>(dwerg_protocol::VERSION, Global(filter));
        Self {
            surfaces: Vec::new(),
            keyboard: None,
            lifted: None,
            ghosts: Vec::new(),
            desktops: Vec::new(),
            brightness: Default::default(),
            layout: Default::default(),
            listed: BTreeSet::new(),
            is_rtl: false,
            renamed: BTreeSet::new(),
            told_names: false,
            lock_keys: Modifiers::empty(),
            hovers: BTreeMap::new(),
            hovered: None,
            dims: BTreeMap::new(),
            wanted: None,
            menu: None,
            keys: typing::Keys::new(),
            known: false,
            late: BTreeSet::new(),
            bars: bars::Bars::default(),
        }
    }

    fn of(&mut self, object: &DwergSurfaceV1) -> Option<&mut RoleSurface> {
        self.surfaces.iter_mut().find(|s| s.object == *object)
    }

    fn index(&self, root: &WlSurface) -> Option<usize> {
        self.surfaces.iter().position(|s| s.surface == *root)
    }
}

/// Roles that go with the output in use when they are made without one.
fn follows(role: Role) -> bool {
    matches!(role, Role::Popup | Role::Banner | Role::Switcher | Role::Dialog | Role::WindowDialog | Role::DragIcon)
}

/// Roles the shell or a key opens and closes.
fn opens(role: Role) -> bool {
    matches!(role, Role::Popup | Role::Banner | Role::Osd | Role::Switcher | Role::Dialog | Role::WindowDialog)
}

/// Whether a surface that does not open and close by itself can be seen.
fn visible(role: Role, view: View) -> bool {
    match role {
        Role::Panel | Role::BarItem | Role::Lock => true,
        Role::Dash | Role::Search | Role::Labels => view != View::Desktop,
        Role::GridPage => view == View::Apps,
        _ => false,
    }
}

/// Whether it is a dialog as large as its display. Something is marked on the display itself there, so it has no material
/// and what is behind it is not darkened.
fn marks(s: &RoleSurface, outputs: &Outputs) -> bool {
    let fills = |of: Rect| f64::from(s.asked.0) >= of.width && f64::from(s.asked.1) >= of.height;
    s.role == Role::Dialog && outputs.rect(s.on).is_some_and(fills)
}

fn material(role: Role) -> Option<Material> {
    let color = match role {
        Role::Labels | Role::DragIcon | Role::GridPage | Role::Search | Role::BarItem | Role::Panel | Role::Lock => {
            return None;
        }
        Role::Dash => Color::from_argb(0xff38_383b),
        Role::Osd => Color::from_argb(0xff2e_2e33),
        _ => Color::from_argb(0xff36_363a),
    };
    Some(Material { color, blur: None, border: None })
}

impl State {
    /// All surfaces of the shell. Those of a client that was ended stay in the list until the display is dispatched again, and
    /// would be taken for the next one's.
    pub fn shell_surfaces(&self) -> Vec<SurfaceInfo> {
        let info = |s: &RoleSurface| {
            let output = self.outputs.rect(s.on).unwrap_or_default();
            let on_output = |rect: Rect| Rect { x: rect.x - output.x, y: rect.y - output.y, ..rect };
            SurfaceInfo {
                role: s.role.into(),
                name: s.name.clone(),
                output: s.on,
                picture: s.node.and_then(|_| picture_size(&s.surface)),
                rect: self.shell_rect(&s.surface).map(on_output),
                open: s.open,
                commits: s.commits,
                #[cfg(feature = "test-control")]
                size_requests: s.size_requests,
            }
        };
        self.shell.surfaces.iter().filter(|s| s.surface.is_alive()).map(info).collect()
    }

    /// The switcher that is open, also while it goes away.
    pub(crate) fn switcher_node(&self) -> Option<NodeId> {
        let seen = |s: &&RoleSurface| s.role == Role::Switcher && (s.open || s.motion.is_some());
        self.shell.surfaces.iter().find(seen)?.node
    }

    pub(crate) fn shell_output(&self, root: &WlSurface) -> Option<OutputId> {
        self.shell.index(root).map(|i| self.shell.surfaces[i].on)
    }

    /// What holds the picture of a surface, once it has one.
    pub(crate) fn shell_node(&self, root: &WlSurface) -> Option<NodeId> {
        self.shell.surfaces[self.shell.index(root)?].node
    }

    /// Where a rectangle of the picture of a surface is.
    pub(crate) fn shell_part(&self, root: &WlSurface, rect: Rect) -> Option<Rect> {
        let (corner, inside) = (self.shell_rect(root)?, self.in_frame(self.shell.index(root)?, rect));
        Some(Rect::new(corner.x + inside.x, corner.y + inside.y, rect.width, rect.height))
    }

    /// The place at a point of the picture of a surface where a drag of the shell can be let go, by its number.
    pub(crate) fn shell_target(&self, root: &WlSurface, at: Point) -> Option<(DwergSurfaceV1, u32)> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        let target = s.targets.iter().rfind(|target| target.rect.contains(at))?;
        Some((s.object.clone(), target.id))
    }

    fn searching(&self, on: OutputId) -> bool {
        self.shell.surfaces.iter().any(|s| s.on == on && s.node.is_some() && s.has_results())
    }

    /// Whether a surface lets the pointer through to what is behind it.
    pub(crate) fn shell_ignores_pointer(&self, root: &WlSurface) -> bool {
        if self.xdg.window(root).is_some_and(|id| self.over_search(id)) {
            return false;
        }
        let s = self.shell.index(root).map(|i| &self.shell.surfaces[i]);
        // The cover extends beyond the search buffer. Nothing underneath it should take that press.
        if self.desktop.view() != View::Desktop
            && (self.xdg.window(root).is_some() || s.is_some_and(|s| matches!(s.role, Role::Labels | Role::GridPage)))
            && let Some(output) = self.output_of(root)
            && self.searching(output)
        {
            return true;
        }
        // A preview in the overview takes a press as a whole.
        let is_seen_only = |role| {
            role == Role::DragIcon
                || role == Role::GridPage && self.desktop.view() != View::Apps
                || role == Role::WindowDialog && self.desktop.view() != View::Desktop
        };
        s.is_some_and(|s| {
            is_seen_only(s.role) || s.role == Role::Osd && !s.is_moment() && !s.is_input() || opens(s.role) && !s.open
        })
    }

    /// The role of a surface, by its number in the protocol, and its name.
    pub(crate) fn shell_name(&self, root: &WlSurface) -> Option<(u32, String)> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        Some((s.role.into(), s.name.clone()))
    }

    /// Whether the shell owes a picture of this surface, so that it may not wait for a callback. None for a surface that
    /// is not the shell's.
    pub(crate) fn shell_waits_for(&self, root: &WlSurface) -> Option<bool> {
        self.shell.index(root).map(|i| self.shell.surfaces[i].update.is_some())
    }

    /// Keeps for a test which picture a surface has now.
    #[cfg(feature = "test-control")]
    pub(super) fn note_picture(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let Some(size) = s.node.and_then(|_| picture_size(&s.surface)) else { return };
        let drawn = (s.name.clone(), size, s.open);
        self.frames.log.iter_mut().for_each(|log| log.drawn.push(drawn.clone()));
    }

    /// Handles the commit of a surface with a role, which has a new picture when it `draws`. False when it has no role.
    pub(crate) fn commit_shell(&mut self, root: &WlSurface, draws: bool) -> bool {
        let Some(i) = self.shell.index(root) else { return false };
        let (picture, is_locked) = (surface_size(root), self.is_locked());
        #[cfg(feature = "test-control")]
        if picture.is_some() && self.shell.surfaces[i].node.is_none() {
            let at = self.now();
            if let Some(log) = &mut self.frames.log {
                log.first_buffers.push((log.commits.len(), at));
            }
        }
        let s = &mut self.shell.surfaces[i];
        s.commits += 1;
        if let Some(log) = &mut self.frames.log {
            log.commits.push((s.role.into(), s.name.clone(), s.on));
        }
        if !s.acknowledged && picture.is_some() {
            let message = "a buffer before the first configure was acknowledged";
            s.object.post_error(dwerg_surface_v1::Error::Unconfigured, message);
            return true;
        }
        if s.sent.is_none() {
            let asked = with_states(root, |states| states.cached_state.get::<Pending>().current().asked.take());
            s.asked = asked.unwrap_or(s.asked);
            self.configure(i);
            return true;
        }
        let mut pending = with_states(root, |states| std::mem::take(states.cached_state.get::<Pending>().current()));
        // Its picture is from before the lock until it has another one, so the answer waits for that.
        let is_locked_away = s.role == Role::Osd && !s.over_lock && s.update.is_some() && is_locked;
        if is_locked_away && !draws && pending.ready == s.update {
            let (open, ready) = (std::mem::take(&mut pending.open), pending.ready.take());
            with_states(root, |states| {
                let mut state = states.cached_state.get::<Pending>();
                (state.current().open, state.current().ready) = (open, ready);
            });
        }
        if let Some(parts) = pending.parts.changed() {
            if parts.iter().any(|part| part.stops.is_empty()) {
                s.object.post_error(dwerg_surface_v1::Error::InvalidPart, "a part without a stop");
                return true;
            }
            if s.parts != parts && !self.change_solids(i, &parts) {
                self.shell.surfaces[i].laid = None;
            }
            self.shell.surfaces[i].parts = parts;
        }
        let s = &mut self.shell.surfaces[i];
        s.radius = pending.radius.or(s.radius);
        if let Some(targets) = pending.targets.changed() {
            s.targets = targets;
        }
        let answers = pending.ready.is_some() && pending.ready == s.update;
        let is_bar = matches!(s.role, Role::Panel | Role::BarItem);
        if answers {
            s.update = None;
            // It would stay on a GPU that cannot have the new one.
            if is_locked_away {
                self.forget_pictures_of(root);
            }
        }
        if let Some(asked) = pending.asked {
            self.shell.surfaces[i].asked = asked;
            self.configure(i);
        }
        let mapped = self.shell.surfaces[i].node.is_some();
        match picture {
            Some(size) => self.map(i, size),
            None if mapped => self.unmap(i),
            None => {}
        }
        if self.shell.surfaces[i].node.is_some() != mapped {
            self.refresh_focus();
        }
        pending.tracks.iter().for_each(|track| self.send_track(i, track));
        if pending.open {
            self.set_open(i, true, Reason::Request);
        }
        self.open_if_ready(i);
        #[cfg(feature = "test-control")]
        self.note_picture(i);
        if answers && is_bar {
            self.bar_answered(i);
        }
        if answers {
            self.click_was_heard(root);
        }
        self.handed_over(root);
        true
    }

    /// The largest picture of a role. The switcher can be for less than an output.
    pub(super) fn room_for(&self, role: Role, output: Size) -> (i32, i32) {
        let room = self.offered_room().filter(|_| role == Role::Switcher);
        place::bounds(role, room.map_or(output, |room| room.size()))
    }

    /// Sends the size to draw, and what it depends on.
    pub(super) fn configure(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let Some(info) = self.outputs.info(s.on) else { return };
        let Some(rect) = self.outputs.rect(s.on) else { return };
        let mut bounds = self.room_for(s.role, rect.size());
        if s.is_input()
            && s.name == "keyboard"
            && let Some(dialog) = self.dialog().filter(|d| d.on == s.on)
        {
            // Keep at least four touch rows. A taller question can scroll its text and choices.
            bounds.1 = bounds.1.min((rect.height as i32 - dialog.asked.1 - 16).max(196));
        } else if s.is_question() {
            let keys = self.outputs.reserved(s.on, Reserver::Keyboard).bottom;
            bounds.1 = bounds.1.min((rect.height - keys - 16.).max(1.) as i32);
        }
        let or = |asked: i32, bound: i32| if asked > 0 { asked.min(bound) } else { bound };
        let size = match marks(s, &self.outputs) {
            true => (rect.width as i32, rect.height as i32),
            false => (or(s.asked.0, bounds.0), or(s.asked.1, bounds.1)),
        };
        let before = s.sent.as_ref();
        if s.role == Role::Panel {
            // One at the bottom has nothing to go around.
            let n = info.notch.filter(|_| !self.bar_is_at_bottom()).unwrap_or_default();
            let scale = info.scale;
            s.object.notch(n.x / scale, n.y / scale, n.width / scale, n.height / scale);
        }
        if before.is_none_or(|sent| sent.bounds != bounds) {
            s.object.bounds(bounds.0, bounds.1);
        }
        let last = SERIAL_COUNTER.next_serial();
        let first = before.map_or(last, |sent| sent.first);
        s.object.configure(last.into(), size.0, size.1);
        self.shell.surfaces[i].sent = Some(Sent { bounds, first, last });
    }

    /// Brings what is in the scene up to a new picture.
    fn map(&mut self, i: usize, size: Size) {
        let s = &self.shell.surfaces[i];
        let (role, on, root) = (s.role, s.on, s.surface.clone());
        let first = s.node.is_none();
        if first {
            let Some(layer) = self.holder(i) else { return };
            let node = Node {
                material: material(role),
                shadows: place::shadow(role).into_iter().map(Into::into).collect(),
                snap: if role == Role::DragIcon { Snap::Off } else { Snap::Edges },
                clip: !matches!(role, Role::BarItem | Role::Labels | Role::DragIcon | Role::Search),
                visible: false,
                ..Node::new(Rect::default(), Content::None)
            };
            let Some(node) = self.scene.insert(layer, node) else { return };
            self.shell.surfaces[i].node = Some(node);
            if role == Role::Search {
                let ground = Content::Color(Color::from_argb(0xff1b_1b1e).into());
                let behind = Node { opacity: 0.0.into(), input: false, ..Node::new(Rect::default(), ground) };
                self.shell.surfaces[i].backdrop = self.scene.insert(node, behind);
            }
            self.show_tree(&root, node);
            self.give_memory_back_soon();
            self.remove_ghosts(i);
            if role == Role::Panel {
                self.raise(Role::BarItem, on);
            }
        } else {
            self.update_tree(&root);
        }
        if role == Role::Dialog {
            let s = &self.shell.surfaces[i];
            let material = material(role).filter(|_| !marks(s, &self.outputs));
            if let Some(node) = s.node.and_then(|node| self.scene.node_mut(node)) {
                node.material = material;
            }
        }
        let (pictures, own) = self.surfaces.laid(&root);
        let own = own.map(|own| pictures[own]);
        let s = &self.shell.surfaces[i];
        let cut = s.laid != own && !(s.parts.is_empty() && s.pieces.is_empty());
        self.place(i, size);
        if cut {
            self.lay_parts(i);
            self.place_hanging(i);
        }
        if matches!(role, Role::Search | Role::GridPage | Role::Labels | Role::Dash) && (cut || first) {
            if self.searching(on) {
                self.raise(Role::Search, on);
                self.raise(Role::Dash, on);
            } else {
                self.raise(Role::Labels, on);
            }
        }
        if role == Role::Panel {
            self.reserve_bar(on);
        }
        if first && role == Role::Panel && self.shell.late.remove(&on) {
            self.fade_panel(on);
        }
        if first && role == Role::Lock {
            self.lock_surface_came(on);
            self.watch_lock();
        }
        if first && !opens(role) && visible(role, self.desktop.view()) {
            self.tell_visibility(i, true);
            self.tell_position(i);
        }
    }

    /// A surface is gone from the scene, and closed when it was open.
    fn unmap(&mut self, i: usize) {
        self.want_again(i);
        self.forget_opening(i);
        let s = &self.shell.surfaces[i];
        let root = s.surface.clone();
        if s.node.is_some_and(|node| self.icon_left(&root, node)) {
            self.shell.surfaces[i].node = None;
        }
        let s = &mut self.shell.surfaces[i];
        let (role, on) = (s.role, s.on);
        let was_open = std::mem::take(&mut s.open);
        let timer = s.motion.take();
        if let Some(timer) = timer {
            self.cancel(timer);
        }
        if was_open {
            self.shell.surfaces[i].object.closed(Reason::Request);
            if self.shell.surfaces[i].name == "game" {
                self.game_closed();
            }
            self.stop_typing(i);
        }
        if was_open || timer.is_some() {
            self.shell.surfaces[i].object.settled(dwerg_surface_v1::State::Closed);
        }
        if role == Role::Dialog {
            if was_open {
                self.still_writes();
            }
            self.dim();
        }
        self.dismiss_popups_of(&root);
        let Some(node) = self.shell.surfaces[i].node.take() else { return };
        self.tell_visibility(i, false);
        self.drop_pieces(i);
        self.shell.surfaces[i].laid = None;
        self.shell.surfaces[i].backdrop = None;
        self.drop_tree(&root);
        self.scene.remove(node);
        if role == Role::Panel {
            self.reserve(on, Reserver::Panel, Insets::default());
            self.cover_with_bar(on, Insets::default());
        }
        if role == Role::Lock {
            self.watch_lock();
        }
    }

    /// Puts the surface where its role belongs on the output it is on.
    fn place(&mut self, i: usize, size: Size) {
        let frame = self.frame_part(i);
        let s = &self.shell.surfaces[i];
        let window = s.window().and_then(|id| self.desktop.layout().window(id));
        let (Some(node), Some(output)) = (s.node, window.map(|window| window.rect).or(self.outputs.rect(s.on))) else {
            return;
        };
        // An attached question's frame identifies its parent and records its unscrolled size.
        let frame = frame.filter(|f| s.caller().is_none() || f.first().height <= size.height);
        let size = frame.as_ref().map_or(size, |frame| frame.first().size());
        let spot = match s.role {
            Role::Osd if s.name == "candidates" => self.text_field().and_then(|field| field.caret).map(|caret| {
                let local = Rect { x: caret.x - output.x, y: caret.y - output.y, ..caret };
                let keyboard = self.outputs.reserved(s.on, Reserver::Keyboard);
                Spot::beside(local, size.height, output.height - keyboard.bottom)
            }),
            Role::BarItem => self.anchor(i).map(Spot::Under),
            Role::Popup | Role::Banner | Role::Switcher => s.spot.or_else(|| self.spot(i)),
            _ => None,
        };
        // Without a bar there can still be a notch.
        let top = self.desktop.layout().output(s.on).map_or(0., |o| o.beside_bar().y - o.rect.y);
        let bottom = self.desktop.layout().output(s.on).map_or(0., |o| o.bar.bottom);
        let info = self.outputs.info(s.on).filter(|_| self.bar_is_at_bottom());
        let low_bar = info.map(|info| f64::from(info.size.1) / info.scale);
        let taken = place::Taken { top, bottom, low_bar };
        let owner = s.caller().filter(|id| self.desktop.layout().is_visible(*id));
        let output = if s.above_keyboard() && !marks(s, &self.outputs) {
            let reserved = self.outputs.reserved(s.on, Reserver::Keyboard).bottom;
            Rect { height: (output.height - reserved).max(0.), ..output }
        } else {
            output
        };
        let spot = if s.role == Role::Popup && s.placement == Placement::Center {
            Some(Spot::Middle(Rect::new(0., 0., output.width, output.height)))
        } else {
            spot
        };
        let rect = match owner.and_then(|id| self.desktop.layout().window(id)).filter(|w| w.rect.meets(output)) {
            Some(window) => {
                let over = window.rect.centered(size).moved_into(output);
                Rect::new((over.x - output.x).round(), (over.y - output.y).round(), size.width, size.height)
            }
            None if s.is_input() && s.name == "keyboard" => Rect::new(
                ((output.width - size.width) / 2.).round(),
                output.height - bottom - size.height,
                size.width,
                size.height,
            ),
            None if s.is_input() => place::rect(Role::Popup, size, output.size(), taken, spot),
            None => place::rect(s.role, size, output.size(), taken, spot),
        };
        let (rect, picture) = match &frame {
            Some(frame) => frame.laid(Point::new(rect.x, rect.y)),
            None => (rect.into(), RectValue::from(Rect::default())),
        };
        let radius = s.radius.unwrap_or_else(|| place::radius(s.role));
        // An item can be drawn before the panel that says where it is.
        let lost = !s.anchors.is_empty() && s.role == Role::BarItem && spot.is_none();
        let show = (!opens(s.role) && s.role != Role::DragIcon)
            .then(|| self.is_there(s.role) && self.shell.bars.shows(s) && !lost);
        let overview = self.with_overview(s.role, rect.at_rest(), output.size());
        let tree = self.surfaces.tree_node(&s.surface);
        let before = self.scene.node(node).map(|node| node.rect.at_rest());
        let moved = before.is_some_and(|before| (before.x, before.y) != (rect.at_rest().x, rect.at_rest().y));
        let changed = before != Some(rect.at_rest());
        let stays = |part: &parts::Part| matches!(part.attach, Attach::NotchLeft | Attach::NotchRight | Attach::Bar);
        let cut = moved && !s.pieces.is_empty() && s.parts.iter().any(stays);
        // A result and the first frame of the cover must be in the same commit, in either direction.
        if let Some(backdrop) = s.backdrop {
            let now = self.moment();
            let shown = s.has_results();
            if let Some(behind) = self.scene.node_mut(backdrop) {
                let corner = rect.at_rest();
                behind.rect = Rect::new(-corner.x, -corner.y, output.width, output.height).into();
                if let Value::Own(motion) = &mut behind.opacity {
                    if self.settings.motion.reduced {
                        motion.jump(shown.into());
                    } else {
                        let curve = if shown { Curve::EaseOutSine } else { Curve::EaseOutQuad };
                        motion.to(now, shown.into(), Style::new(250, curve));
                    }
                }
            }
        }
        if let Some(node) = self.scene.node_mut(node) {
            node.rect = rect;
            node.radius = frame.and_then(|frame| frame.radius()).unwrap_or_else(|| radius.into());
            node.visible = show.unwrap_or(node.visible);
            if let Some((opacity, down, scale)) = overview {
                node.transform.scale = scale;
                (node.opacity, node.transform.y) = (opacity, down);
            }
        }
        if let Some(tree) = tree.and_then(|tree| self.scene.node_mut(tree)) {
            tree.rect = picture;
        }
        // Those parts do not move with their surface.
        if cut {
            self.lay_parts(i);
        }
        if changed {
            self.place_hanging(i);
        }
    }

    pub(crate) fn is_input_panel(&self, root: &WlSurface) -> bool {
        self.shell.index(root).is_some_and(|i| self.shell.surfaces[i].is_input())
    }

    fn keep_field_visible(&mut self, keyboard: Option<(OutputId, f64)>) {
        use dwerg_layout::Command;
        let window = self.desktop.layout().focus().filter(|id| {
            self.keyboard_focus().is_some_and(|focus| self.xdg.window(&self.xdg.base(&focus)) == Some(*id))
        });
        let pan = keyboard.and_then(|(on, height)| {
            let id = window?;
            let layout = self.desktop.layout();
            let rect = layout.window(id).filter(|w| w.state.fullscreen)?.rect;
            if self.window_output(id) != Some(on) {
                return None;
            }
            let caret = self.text_field()?.caret?;
            let lift = self.desktop.pan.filter(|(old, _)| *old == id).map_or(0., |(_, lift)| lift);
            let bottom = rect.y + rect.height - height - layout.output(on)?.bar.bottom;
            let hidden = (caret.y + lift + caret.height + 12. - bottom).ceil();
            (hidden > 0.).then_some((id, hidden.min(height)))
        });
        self.pan_for_keyboard(pan);
        if let Some((id, before, raised)) = self.shell.lifted {
            let untouched = self.desktop.layout().window(id).is_some_and(|w| w.rect == raised);
            if keyboard.is_none() || window != Some(id) || !untouched {
                self.shell.lifted = None;
                if untouched {
                    self.apply(Command::SetRect { window: id, rect: before });
                }
            }
        }
        let (Some((on, _)), Some(window)) = (keyboard, window) else { return };
        let layout = self.desktop.layout();
        if layout.is_placed(window) || layout.is_held(window) || self.window_output(window) != Some(on) {
            return;
        }
        let Some(output) = layout.output(on) else { return };
        let Some(rect) = layout.window(window).map(|w| w.rect) else { return };
        let Some(caret) = self.text_field().and_then(|f| f.caret) else { return };
        let area = output.work_area();
        let hidden = (caret.y + caret.height + 12. - area.y - area.height).ceil();
        if hidden > 0. && rect.meets(caret) {
            let raised = Rect { y: rect.y - hidden, ..rect };
            let original = self.shell.lifted.map_or(rect, |(_, original, _)| original);
            self.shell.lifted = Some((window, original, raised));
            self.apply(Command::SetRect { window, rect: raised });
        }
    }

    pub(crate) fn place_input_panel(&mut self) {
        let keyboard = self
            .shell
            .surfaces
            .iter()
            .find(|s| s.open && s.is_input() && s.name == "keyboard")
            .and_then(|s| Some((s.on, self.scene.node(s.node?)?.rect.at_rest().height)));
        if keyboard != self.shell.keyboard {
            if let Some((on, _)) = self.shell.keyboard.take() {
                self.reserve(on, Reserver::Keyboard, Insets::default());
            }
            if let Some((on, bottom)) = keyboard {
                self.reserve(on, Reserver::Keyboard, Insets { bottom, ..Insets::default() });
            }
            self.shell.keyboard = keyboard;
            for i in 0..self.shell.surfaces.len() {
                let s = &self.shell.surfaces[i];
                if s.open && s.above_keyboard() {
                    if s.is_question() {
                        self.configure(i);
                    }
                    self.place_again(i);
                }
            }
        }
        if keyboard.is_some() || self.shell.lifted.is_some() || self.desktop.pan.is_some() {
            self.keep_field_visible(keyboard);
        }
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if !s.open || !s.is_input() {
                continue;
            }
            let candidates = s.name == "candidates";
            if self.is_locked()
                || candidates && (self.is_private() || self.text_field().and_then(|f| f.caret).is_none())
            {
                self.set_open(i, false, Reason::Desktop);
            } else if candidates && let Some(id) = s.node {
                let on = s.on;
                let before = self.scene.node(id).map(|node| node.rect.at_rest());
                self.place_again(i);
                if self.scene.node(id).map(|node| node.rect.at_rest()) != before {
                    self.forget_below_pointer();
                    self.redraw(on);
                }
            }
        }
    }

    fn place_again(&mut self, i: usize) {
        if let Some(size) = surface_size(&self.shell.surfaces[i].surface) {
            self.place(i, size);
        }
    }

    /// Puts the surfaces of a role over what came after them: the bar's items over the panel, and the labels over the rest
    /// of the overview.
    fn raise(&mut self, role: Role, on: OutputId) {
        let above = self.shell.surfaces.iter().filter(|s| s.role == role && s.on == on);
        for node in above.filter_map(|s| s.node) {
            self.scene.restack(node, None);
        }
    }

    /// Places what belongs to a rectangle of the panel or of an item in it again, after that has moved: the items of a
    /// panel, and the popups of both.
    fn place_hanging(&mut self, i: usize) {
        let (role, on) = (self.shell.surfaces[i].role, self.shell.surfaces[i].on);
        if !matches!(role, Role::Panel | Role::BarItem) {
            return;
        }
        for j in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[j];
            let hangs = s.anchors.iter().any(|(object, _)| *object == self.shell.surfaces[i].object);
            if s.on == on && hangs && (s.role == Role::Popup || role == Role::Panel && s.role == Role::BarItem) {
                self.follow_anchor(j);
            }
            // Those come out from behind the panel, at its lower edge.
            let s = &self.shell.surfaces[j];
            if role == Role::Panel && s.on == on && s.pieces.iter().any(parts::Piece::is_under_notch) {
                self.lay_parts(j);
            }
        }
    }

    /// Puts a surface to where its anchor is now.
    fn follow_anchor(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        if s.open && s.placement == Placement::Anchor {
            self.shell.surfaces[i].spot = self.spot(i);
        }
        self.place_again(i);
    }

    fn tell_visibility(&mut self, i: usize, shown: bool) {
        self.shell.surfaces[i].shown = shown;
        self.tell_seen(i);
    }

    fn tell_seen(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let seen =
            s.shown && self.shell.bars.draws(s) && (self.is_over_lock(s) || !self.is_locked()) && !self.is_off(s.on);
        let s = &mut self.shell.surfaces[i];
        if std::mem::replace(&mut s.seen, seen) != seen {
            s.object.visibility(if seen { Visibility::Shown } else { Visibility::Hidden });
        }
    }

    /// The session was locked or unlocked, or an output went on or off.
    pub(crate) fn sight_changed(&mut self) {
        (0..self.shell.surfaces.len()).for_each(|i| self.tell_seen(i));
    }

    /// Says where a surface came to rest.
    fn tell_position(&self, i: usize) {
        let s = &self.shell.surfaces[i];
        if let Some(at) = self.shell_rect(&s.surface) {
            s.object.position(at.x.round() as i32, at.y.round() as i32);
        }
    }

    /// The popups that are open and the surfaces that are not follow the output in use.
    pub(crate) fn output_in_use_changed(&mut self) {
        (0..self.shell.surfaces.len()).for_each(|i| self.follow(i));
    }

    fn follow(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let rests = s.fixed.is_none() && !s.open && s.motion.is_none();
        let to = match s.role {
            Role::Switcher => self.output_of_switcher(i),
            Role::WindowDialog => self.output_of_dialog(i),
            _ => self.output_in_use(),
        };
        if let Some(output) = to.filter(|output| rests && s.on != *output) {
            self.move_to(i, output);
        }
    }

    fn move_to(&mut self, i: usize, output: OutputId) {
        let s = &mut self.shell.surfaces[i];
        let from = std::mem::replace(&mut s.on, output);
        let (root, node, configured) = (s.surface.clone(), s.node, s.sent.is_some());
        if let Some(new) = self.outputs.output(output) {
            new.enter(&root);
        }
        let left = self.tree_enters(&root);
        if let (Some(node), Some(layer)) = (node, self.holder(i)) {
            self.scene.reparent(node, layer);
        }
        if configured {
            self.configure(i);
        }
        if let Some(old) = self.outputs.output(from) {
            old.leave(&root);
        }
        self.tree_leaves(&root, left.as_ref());
        self.popups_on_output(&root);
        self.place_again(i);
        if !self.shell.surfaces[i].parts.is_empty() {
            self.lay_parts(i);
        }
    }

    /// Whether something of a surface that does not open and close by itself is in the picture, or on its way there.
    fn is_there(&self, role: Role) -> bool {
        visible(role, self.desktop.view()) || place::layer(role) == Layer::Overview && self.desktop.has_overview()
    }

    /// Opacity, vertical offset and scale, all driven by the same reversible overview progress.
    fn with_overview(&self, role: Role, rect: Rect, output: Size) -> Option<(Value, Value, Value)> {
        let along = |values: [f64; 3]| {
            let stops = values.into_iter().enumerate().map(|(view, value)| (view as f64, Motion::at(value)));
            Value::Shared { progress: self.desktop.overview(), stops: stops.collect() }
        };
        let below = output.height - rect.y;
        match role {
            Role::Dash => Some((along([0., 1., 1.]), along([below, 0., 0.]), 1.0.into())),
            Role::Search => Some((along([0., 1., 1.]), 0.0.into(), 1.0.into())),
            Role::Labels => Some((along([0., 1., 0.]), 0.0.into(), 1.0.into())),
            // The page already reserves the dash at rest. Expand inside that
            // footprint so no row travels through the dock, even on reversal.
            Role::GridPage => Some((along([0., 0., 1.]), 0.0.into(), along([0.94, 0.94, 1.]))),
            _ => None,
        }
    }

    fn overview_surfaces(&self) -> Vec<usize> {
        let of_overview = |i: &usize| place::layer(self.shell.surfaces[*i].role) == Layer::Overview;
        (0..self.shell.surfaces.len()).filter(of_overview).collect()
    }

    /// Shows what belongs to the overview while anything of that is in the picture, and hides it afterwards.
    pub(crate) fn place_overview(&mut self) {
        self.overview_surfaces().into_iter().for_each(|i| self.place_again(i));
        if self.desktop.has_overview() {
            self.lay_labels();
        }
    }

    /// The overview goes another way from now on. The shell makes its one commit for it.
    pub(crate) fn overview_begins(&mut self) {
        self.tell_overview();
        self.close_popups(None, Reason::Desktop);
        for i in self.overview_surfaces() {
            let s = &mut self.shell.surfaces[i];
            let shown = visible(s.role, self.desktop.view());
            // Or the dash would have the keys of the next search.
            s.keyboard &= shown;
            if shown && s.node.is_some() {
                self.tell_visibility(i, true);
            }
        }
    }

    /// The overview is where it was going.
    pub(crate) fn overview_rests(&mut self) {
        self.tell_overview_settled();
        for i in self.overview_surfaces() {
            let s = &self.shell.surfaces[i];
            let shown = visible(s.role, self.desktop.view()) && s.node.is_some();
            self.tell_visibility(i, shown);
            if shown {
                self.tell_position(i);
            }
        }
    }

    /// The shell's surface that has the keyboard.
    pub(crate) fn shell_focus(&self) -> Option<WlSurface> {
        let view = self.desktop.view();
        let focus = self.desktop.layout().focus();
        let takes = |s: &&RoleSurface| {
            s.node.is_some()
                && (s.open || visible(s.role, view) && self.shell.bars.shows(s))
                && match s.role {
                    Role::Lock | Role::Dialog | Role::Search => true,
                    Role::Popup => s.typing.is_none() && s.name != "game",
                    Role::WindowDialog => focus.is_some() && s.window() == focus,
                    _ => s.keyboard,
                }
        };
        let of = |role: Role| self.shell.surfaces.iter().filter(takes).find(|s| s.role == role);
        if self.is_locked() {
            let used = self.output_of_lock();
            let there = self.shell.surfaces.iter().filter(takes).find(|s| s.role == Role::Lock && Some(s.on) == used);
            return there.or_else(|| of(Role::Lock)).map(|s| s.surface.clone());
        }
        // Search always wants the keyboard, so a dash behind it would never get what it asks for.
        let order = [
            Role::Dialog,
            Role::Popup,
            Role::Dash,
            Role::Search,
            Role::Banner,
            Role::Osd,
            Role::Panel,
            Role::WindowDialog,
        ];
        let first = order.into_iter().find_map(of)?;
        if first.role == Role::Search
            && let Some(viewer) = self.preview_focus()
        {
            return Some(viewer);
        }
        Some(first.surface.clone())
    }

    /// A press outside of an open popup or of the switcher closes it. True when it did, and then the press goes no
    /// further. One on the bar leaves a popup to the shell, which closes it or opens another one in its place.
    pub(crate) fn shell_pressed(&mut self, root: Option<&WlSurface>) -> bool {
        let on = root.and_then(|root| self.shell.index(root));
        let on_bar = on.is_some_and(|i| matches!(self.shell.surfaces[i].role, Role::Panel | Role::BarItem));
        let mut closed = false;
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            let closes = s.role == Role::Popup && !on_bar || s.role == Role::Switcher;
            if closes && s.open && on != Some(i) {
                self.set_open(i, false, Reason::Pointer);
                closed = true;
            }
        }
        // It may be about to open.
        let on_switcher = on.is_some_and(|i| self.shell.surfaces[i].role == Role::Switcher);
        closed | (!on_switcher && self.end_held(Reason::Pointer))
    }

    /// A popup remains visible during the closing motion, after it has given up input.
    pub(crate) fn popup_visible(&self, name: &str) -> bool {
        self.shell.surfaces.iter().any(|s| s.role == Role::Popup && s.name == name && (s.open || s.motion.is_some()))
    }

    /// The popup of the shell that is open.
    pub(crate) fn shell_popup(&self) -> Option<&WlSurface> {
        self.shell.surfaces.iter().find(|s| s.role == Role::Popup && s.open).map(|s| &s.surface)
    }

    /// The dialog that is open.
    fn dialog(&self) -> Option<&RoleSurface> {
        let mut all = self.shell.surfaces.iter();
        all.find(|s| s.role == Role::Dialog && s.node.is_some() && s.open)
    }

    pub(crate) fn private_dialog_field(&self) -> bool {
        self.dialog().is_some_and(RoleSurface::is_question)
    }

    /// Whether all input is for the lock, also before there is anything of it, or for a dialog.
    pub(crate) fn is_modal(&self) -> bool {
        self.is_locked() || self.dialog().is_some()
    }

    /// Whether what has the keyboard asks the user on behalf of the desktop. A program that types there would answer for the
    /// user, and an input method would hear the answer. All of the shell's does, a new role as well, apart from the search
    /// entry: keys choose and press in the others. That one has a field in use says nothing, as GPUI says it of each.
    pub(crate) fn asks_for_desktop(&self, focus: Option<&WlSurface>) -> bool {
        self.is_modal() || focus.is_some_and(|focus| is_shells(focus) && !self.is_search(focus))
    }

    /// Whether a surface is the search entry of the overview.
    pub(crate) fn is_search(&self, surface: &WlSurface) -> bool {
        self.shell.surfaces.iter().any(|s| s.role == Role::Search && s.surface == *surface)
    }

    /// Whether the lock or a dialog leaves input to a surface with a role, a window or a layer surface.
    pub(crate) fn modal_lets(&self, base: &WlSurface) -> bool {
        if self.is_locked() {
            return self.shell.surfaces.iter().any(|s| s.role == Role::Lock && s.surface == *base);
        }
        let Some(dialog) = self.dialog() else { return true };
        // It is for a field of the dialog, or it would not be there.
        if self.is_method_popup(base) || self.is_input_panel(base) {
            return true;
        }
        // One screenshot picker has a dialog on every display. Other dialogs stay exclusive.
        dialog.surface == *base
            || dialog.name == "screenshot"
                && dialog.surface.id().same_client_as(&base.id())
                && self
                    .shell
                    .surfaces
                    .iter()
                    .any(|s| s.role == Role::Dialog && s.name == dialog.name && s.open && s.surface == *base)
    }

    /// What is open by itself closes when the session is locked. A dialog stays for afterwards. What an OSD says can be
    /// about the session, so nothing is left of it, and only what is drawn by a shell that knows of the lock is seen over it.
    pub(crate) fn close_for_lock(&mut self) {
        self.close_popups(None, Reason::Desktop);
        self.shell_pressed(None);
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].role == Role::Osd {
                opens_no_more(&self.shell.surfaces[i].surface);
                self.set_open(i, false, Reason::Desktop);
                self.ask(i);
            }
        }
    }

    /// What is open over it goes on as over the session, and the next lock is not for that.
    pub(crate) fn opened_from_lock(&mut self) {
        self.shell.surfaces.iter_mut().for_each(|s| s.over_lock = false);
    }

    fn is_over_lock(&self, s: &RoleSurface) -> bool {
        s.role == Role::Lock || s.over_lock
    }

    /// The OSDs of an output that are seen over the lock, for as long as there is something of them.
    pub(crate) fn osds_over_lock(&self, output: OutputId) -> impl Iterator<Item = NodeId> {
        let seen = move |s: &&RoleSurface| s.on == output && s.over_lock && (s.open || s.motion.is_some());
        self.shell.surfaces.iter().filter(seen).filter_map(|s| s.node)
    }

    /// Asks the lock's process for a sign of life, which is the answer to a configure. False when it has nothing to answer
    /// with yet.
    pub(crate) fn ask_lock(&mut self) -> bool {
        let shown = |s: &RoleSurface| s.role == Role::Lock && s.node.is_some();
        let all: Vec<_> = (0..self.shell.surfaces.len()).filter(|i| shown(&self.shell.surfaces[*i])).collect();
        all.iter().for_each(|i| self.configure(*i));
        !all.is_empty()
    }

    pub(crate) fn has_lock_picture(&self, output: OutputId) -> bool {
        self.shell.surfaces.iter().any(|s| s.role == Role::Lock && s.node.is_some() && s.on == output)
    }

    /// Whether every display that can be seen has a picture of the lock's process.
    pub(crate) fn lock_is_whole(&self) -> bool {
        self.outputs.ids().into_iter().all(|output| self.is_off(output) || self.has_lock_picture(output))
    }

    /// The lock is over, and its surfaces are nothing any more, whatever their process still does with them.
    pub(crate) fn finish_lock_surfaces(&mut self) {
        while let Some(i) = self.shell.surfaces.iter().position(|s| s.role == Role::Lock) {
            self.unmap(i);
            self.shell.surfaces.remove(i).object.finished();
        }
    }

    /// Where a surface of the shell is on the desktop, at rest.
    pub(crate) fn shell_rect(&self, root: &WlSurface) -> Option<Rect> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        let (output, rect) = (self.outputs.rect(s.on)?, self.scene.node(s.node?)?.rect.at_rest());
        let window = s.window().and_then(|id| self.desktop.layout().window(id));
        let output = window.map_or(output, |window| window.rect);
        Some(Rect::new(output.x + rect.x, output.y + rect.y, rect.width, rect.height))
    }

    /// Where the corner of the picture of a popup is on its output, at rest. One that is cut into parts has no such corner.
    pub(crate) fn shell_popup_corner(&self, root: &WlSurface) -> Option<Point> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        if s.role != Role::Popup || !s.pieces.is_empty() {
            return None;
        }
        let at = |node| self.scene.node(node).map(|node| node.rect.at_rest());
        let (frame, picture) = (at(s.node?)?, at(self.surfaces.tree_node(root)?)?);
        Some(Point::new(frame.x + picture.x, frame.y + picture.y))
    }

    /// The node that holds the menus of a surface of the shell, and where in it the point is that their places count from
    /// for one that hangs from `rect`. They are not laid into the surface's own node, which cuts off what is outside of its
    /// corners.
    pub(crate) fn shell_popup_layer(&self, root: &WlSurface, rect: Rect) -> Option<(NodeId, Point)> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        let (frame, by) = (self.scene.node(s.node?)?.rect.at_rest(), self.shell_shift(root, rect));
        // A new picture can reorder the labels, results and dash while their menu is open.
        let layer = match place::layer(s.role) {
            Layer::Overview => Layer::Popup,
            layer => layer,
        };
        Some((self.desktop.layer(s.on, layer)?, Point::new(frame.x + by.x, frame.y + by.y)))
    }

    /// How far a rectangle of a surface's picture is from where it would be without parts.
    pub(crate) fn shell_shift(&self, root: &WlSurface, rect: Rect) -> Point {
        let Some(i) = self.shell.index(root) else { return Point::default() };
        let at = self.in_frame(i, rect);
        Point::new(at.x - rect.x, at.y - rect.y)
    }

    /// Whether there is a shell, or one is on its way.
    pub(crate) fn has_shell(&self) -> bool {
        self.shell.known || !self.shell_process.is_none()
    }

    /// Whether an output has a surface of this role with a picture that is as wide as the output.
    pub(crate) fn shell_has(&self, role: Role, output: OutputId) -> bool {
        let Some(width) = self.outputs.rect(output).map(|rect| rect.width) else { return false };
        let wide = |s: &RoleSurface| surface_size(&s.surface).is_some_and(|size| size.width == width);
        self.shell.surfaces.iter().any(|s| s.role == role && s.on == output && s.node.is_some() && wide(s))
            || self.shell.ghosts.iter().any(|ghost| ghost.role == role && ghost.on == output)
    }

    /// An output was lit without its panel, which fades in as soon as it is there.
    pub(crate) fn panel_comes_late(&mut self, output: OutputId) {
        if self.shell_has(Role::Panel, output) {
            self.fade_panel(output);
        } else {
            self.shell.late.insert(output);
        }
    }

    fn fade_panel(&mut self, output: OutputId) {
        let mut opacity = Motion::at(0.);
        opacity.to(self.now(), 1., PANEL_FADE);
        let layer = self.desktop.layer(output, Layer::Panel);
        if let Some(node) = layer.and_then(|layer| self.scene.node_mut(layer)) {
            node.opacity = Value::Own(opacity);
        }
        self.redraw(output);
    }

    /// An output has another size or scale, and everything on it is to be drawn for that.
    pub(crate) fn surfaces_resized(&mut self, output: OutputId) {
        let trees: Vec<_> = self.surfaces.trees().map(|(root, _)| root.clone()).collect();
        trees.iter().filter(|root| self.output_of(root) == Some(output)).for_each(|root| self.scale_for(root));
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].on == output {
                self.scale_for(&self.shell.surfaces[i].surface.clone());
                self.configure(i);
                self.place_again(i);
            }
        }
    }

    /// An output is gone, and what the shell has on it.
    pub(crate) fn finish_surfaces(&mut self, output: OutputId) {
        let gone: Vec<_> = self.shell.ghosts.extract_if(.., |ghost| ghost.on == output).collect();
        gone.into_iter().for_each(|ghost| self.remove_ghost(ghost));
        self.shell.dims.remove(&output);
        self.shell.late.remove(&output);
        self.desktop.forget_output(&mut self.scene, output);
        let next = self.outputs.ids().first().copied();
        let mut finished = Vec::new();
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].on != output {
                continue;
            }
            match (self.shell.surfaces[i].fixed, next) {
                (None, Some(next)) => {
                    self.set_open(i, false, Reason::Desktop);
                    // What is left of its motion would be seen on the next one.
                    if let Some(timer) = self.shell.surfaces[i].motion.take() {
                        self.cancel(timer);
                        self.settle(&self.shell.surfaces[i].object.clone());
                    }
                    if self.shell.surfaces[i].on == output {
                        self.move_to(i, next);
                    }
                }
                _ => finished.push(self.shell.surfaces[i].object.clone()),
            }
        }
        // The same display can be back before the shell has read this, and gets new ones then.
        for object in finished {
            self.remove_surface(&object);
            object.finished();
        }
        self.refresh_focus();
    }

    fn remove_surface(&mut self, object: &DwergSurfaceV1) {
        let Some(i) = self.shell.surfaces.iter().position(|s| s.object == *object) else { return };
        self.unmap(i);
        let s = self.shell.surfaces.remove(i);
        self.drop_tracks(s.tracks);
        self.refresh_focus();
        self.redraw_all();
    }

    /// The `wl_surface` of a role is gone before the role. When the shell has died, the panel stays as it was.
    pub(crate) fn shell_surface_lost(&mut self, root: &WlSurface) {
        let Some(i) = self.shell.index(root) else { return };
        let s = &self.shell.surfaces[i];
        if s.role != Role::Panel || s.object.client().is_some() {
            self.unmap(i);
        }
        self.drop_signs(i);
        let s = self.shell.surfaces.remove(i);
        match s.node {
            Some(node) => {
                self.dismiss_popups_of(root);
                let (role, name, on, tracks) = (s.role, s.name, s.on, s.tracks);
                let pictures = self.leave_tree(root);
                self.shell.ghosts.push(Ghost { role, name, on, node, pictures, tracks });
            }
            None => self.drop_tracks(s.tracks),
        }
        self.refresh_focus();
        self.redraw_all();
    }

    fn remove_ghosts(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let same = |g: &mut Ghost| g.role == s.role && g.name == s.name && g.on == s.on;
        let gone: Vec<_> = self.shell.ghosts.extract_if(.., same).collect();
        gone.into_iter().for_each(|ghost| self.remove_ghost(ghost));
    }

    fn remove_ghost(&mut self, ghost: Ghost) {
        self.scene.remove(ghost.node);
        ghost.pictures.into_iter().for_each(|id| self.remove_picture(id));
        self.drop_tracks(ghost.tracks);
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl GlobalDispatch2<DwergShellV1, State> for Global {
    fn bind(
        &self,
        state: &mut State,
        _: &DisplayHandle,
        client: &Client,
        resource: New<DwergShellV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let kind = client.get_data::<ClientState>().map(|data| &data.kind);
        let locks = kind == Some(&Kind::Lock);
        if kind == Some(&Kind::Shell) {
            state.stop_waiting_for_the_shell();
            state.shell.known = true;
        }
        init.init(resource, Bound { locks });
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

/// The global, bound by the shell or by the lock.
struct Bound {
    locks: bool,
}

impl Dispatch2<DwergShellV1, State> for Bound {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        shell: &DwergShellV1,
        request: dwerg_shell_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        match request {
            dwerg_shell_v1::Request::GetSurface { id, surface, role, name, output } => {
                let object = init.init(id, surface::Object);
                let role = match role {
                    WEnum::Value(role) if (role == Role::Lock) == self.locks => role,
                    _ => return shell.post_error(Error::InvalidRole, "not a role of this process"),
                };
                let fixed = output.as_ref().and_then(|output| state.outputs.from_resource(output));
                if output.is_none() && !follows(role) {
                    return shell.post_error(Error::NeedsOutput, format!("{role:?} needs an output"));
                }
                if surface_size(&surface).is_some() || give_role(&surface, "dwerg_surface_v1").is_err() {
                    return shell.post_error(Error::AlreadyHasRole, "the wl_surface is in use");
                }
                let same = |s: &RoleSurface| s.role == role && s.name == name && s.fixed == fixed;
                if role != Role::DragIcon && state.shell.surfaces.iter().any(same) {
                    return shell.post_error(Error::NameTaken, format!("{role:?} {name:?} is there already"));
                }
                // The output of the request may have gone a moment ago, or the lock.
                let covers = state.is_locked() || state.brings_clock();
                let known = (output.is_none() || fixed.is_some()) && (!self.locks || covers);
                // Before the first display is lit there is none in use.
                let coming = || state.outputs.with_coming().first().copied();
                let Some(on) = fixed.or_else(|| state.output_in_use()).or_else(coming).filter(|_| known) else {
                    return object.finished();
                };
                if let Some(on) = state.outputs.output(on) {
                    on.enter(&surface);
                }
                state.shell.surfaces.push(RoleSurface {
                    object,
                    surface: surface.clone(),
                    role,
                    name,
                    fixed,
                    on,
                    node: None,
                    backdrop: None,
                    asked: (0, 0),
                    sent: None,
                    acknowledged: false,
                    open: false,
                    shown: false,
                    seen: false,
                    over_lock: false,
                    motion: None,
                    opening: None,
                    keyboard: false,
                    radius: None,
                    anchors: Vec::new(),
                    placement: Placement::Anchor,
                    spot: None,
                    at: None,
                    wanted: None,
                    parts: Vec::new(),
                    pieces: Vec::new(),
                    laid: None,
                    tracks: BTreeMap::new(),
                    targets: Vec::new(),
                    update: None,
                    updates: None,
                    typing: None,
                    commits: 0,
                    #[cfg(feature = "test-control")]
                    size_requests: 0,
                });
                state.scale_for(&surface);
                let i = state.shell.surfaces.len() - 1;
                if role == Role::Osd && state.is_locked() {
                    state.ask(i);
                }
                state.open_if_wanted(i);
            }
            dwerg_shell_v1::Request::GetDesktop { id } => {
                let desktop = init.init(id, desktop::Object);
                if self.locks {
                    return shell.post_error(Error::InvalidRole, "the lock process gets no windows");
                }
                state.boost_capability_changed();
                state.send_model(&desktop);
                state.shell.desktops.push(desktop);
            }
            dwerg_shell_v1::Request::GetLock { id } => {
                let object = init.init(id, LockObject);
                if !self.locks {
                    return shell.post_error(Error::InvalidRole, "only the lock process can unlock");
                }
                state.add_lock_object(object);
            }
            _ => {}
        }
    }
}

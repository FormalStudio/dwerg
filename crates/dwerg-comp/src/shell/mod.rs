//! The compositor's side of the role protocol. `docs/PROTOCOL.md` says how each role behaves.
//!
//! This is the stub WP 1D starts on. It takes every request and answers what the shell waits for, but opens and closes
//! without a motion, draws a surface's whole picture and keeps its parts unused, cancels a drag at once, opens the
//! switcher and the OSD without waiting for their commit, and types nothing into apps. WP 1C does all of that. It sends
//! no `wallpaper` and holds no picture for `recolour`, which is WP 2P.

mod desktop;
mod place;
mod surface;

use std::collections::BTreeSet;

use dwerg_layout::{Insets, OutputId, Rect, Size, View, WindowId};
use dwerg_protocol::server::{
    dwerg_desktop_v1::DwergDesktopV1,
    dwerg_lock_v1::{self, DwergLockV1},
    dwerg_shell_v1::{self, DwergShellV1, Error, Role},
    dwerg_surface_v1::{self, DwergSurfaceV1, Reason, Visibility},
};
use dwerg_scene::{Color, Content, ContentId, Material, Node, NodeId, Scene};
use smithay::{
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource, WEnum, protocol::wl_surface::WlSurface,
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::{Dispatch2, GlobalDispatch2, compositor::give_role},
};

pub use surface::{Part, Stop};

use crate::{
    State,
    access::{Access, Kind, Restricted},
    output::Reserver,
    state::ClientState,
    surface::{picture_size, surface_size},
};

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
    /// The size asked for, what was sent, and whether any of that was acknowledged.
    asked: (i32, i32),
    sent: Option<Sent>,
    acknowledged: bool,
    open: bool,
    keyboard: bool,
    radius: Option<f64>,
    anchors: Vec<(DwergSurfaceV1, Rect)>,
    pending: Pending,
    parts: Vec<Part>,
    /// The update that has no answer yet.
    update: Option<u32>,
    has_input_method: bool,
    commits: u64,
}

/// The configures so far.
struct Sent {
    size: (i32, i32),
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

/// What takes effect with the next commit.
#[derive(Default)]
struct Pending {
    open: bool,
    resize: bool,
    radius: Option<f64>,
    parts: Option<Vec<Part>>,
    ready: Option<u32>,
}

/// The last picture of a surface that is always open, after the shell died.
struct Ghost {
    role: Role,
    name: String,
    on: OutputId,
    node: NodeId,
    pictures: Vec<ContentId>,
}

/// What the shell has made, and what it follows.
pub struct Shell {
    surfaces: Vec<RoleSurface>,
    ghosts: Vec<Ghost>,
    desktops: Vec<DwergDesktopV1>,
    /// The windows it knows, which the layout has forgotten by the time it says that one is gone.
    listed: BTreeSet<WindowId>,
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
}

impl Shell {
    pub(crate) fn new(display: &DisplayHandle, access: &Access) -> Self {
        let filter = Box::new(access.filter(Restricted::Role));
        display.create_global::<State, DwergShellV1, _>(dwerg_protocol::VERSION, Global(filter));
        Self { surfaces: Vec::new(), ghosts: Vec::new(), desktops: Vec::new(), listed: BTreeSet::new() }
    }

    fn info(&self, scene: &Scene) -> Vec<SurfaceInfo> {
        let info = |s: &RoleSurface| SurfaceInfo {
            role: s.role.into(),
            name: s.name.clone(),
            output: s.on,
            picture: s.node.and_then(|_| picture_size(&s.surface)),
            rect: s.node.and_then(|node| scene.node(node)).map(|node| node.rect.at_rest()),
            open: s.open,
            commits: s.commits,
        };
        self.surfaces.iter().map(info).collect()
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
    matches!(role, Role::Popup | Role::Banner | Role::Switcher | Role::Dialog | Role::DragIcon)
}

/// Roles the shell or a key opens and closes.
fn opens(role: Role) -> bool {
    matches!(role, Role::Popup | Role::Banner | Role::Osd | Role::Switcher | Role::Dialog)
}

/// Whether a surface can be seen.
fn visible(role: Role, open: bool, view: View) -> bool {
    match role {
        Role::Panel | Role::BarItem | Role::Lock => true,
        Role::Dash | Role::Search | Role::Labels => view != View::Desktop,
        Role::GridPage => view == View::Apps,
        _ => open,
    }
}

fn material(role: Role) -> Option<Material> {
    let color = match role {
        Role::Labels | Role::DragIcon | Role::GridPage | Role::Search => return None,
        Role::Panel | Role::BarItem | Role::Lock => Color { a: 1., ..Color::default() },
        _ => Color::from_argb(0xff36_363a),
    };
    Some(Material { color, blur: None, border: None })
}

impl State {
    /// All surfaces of the shell.
    pub fn shell_surfaces(&self) -> Vec<SurfaceInfo> {
        self.shell.info(&self.scene)
    }

    pub(crate) fn shell_output(&self, root: &WlSurface) -> Option<OutputId> {
        self.shell.index(root).map(|i| self.shell.surfaces[i].on)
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

    /// Handles the commit of a surface with a role. False when it has none.
    pub(crate) fn commit_shell(&mut self, root: &WlSurface) -> bool {
        let Some(i) = self.shell.index(root) else { return false };
        let picture = surface_size(root);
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
            self.configure(i, true);
            return true;
        }
        let pending = std::mem::take(&mut s.pending);
        if let Some(parts) = pending.parts {
            if parts.iter().any(|part| part.stops.is_empty()) {
                s.object.post_error(dwerg_surface_v1::Error::InvalidPart, "a part without a stop");
                return true;
            }
            s.parts = parts;
        }
        s.radius = pending.radius.or(s.radius);
        if pending.ready.is_some() && pending.ready == s.update {
            s.update = None;
        }
        if pending.resize {
            self.configure(i, false);
        }
        match picture {
            Some(size) => self.map(i, size),
            None => self.unmap(i),
        }
        if pending.open {
            self.set_open(i, true, Reason::Request);
        }
        true
    }

    /// Sends the size to draw, and what it depends on. Without `force` only when something is different.
    fn configure(&mut self, i: usize, force: bool) {
        let s = &self.shell.surfaces[i];
        let Some(info) = self.outputs.info(s.on) else { return };
        let Some(rect) = self.outputs.rect(s.on) else { return };
        let bounds = place::bounds(s.role, rect.size());
        let or = |asked: i32, bound: i32| if asked > 0 { asked.min(bound) } else { bound };
        let size = (or(s.asked.0, bounds.0), or(s.asked.1, bounds.1));
        let before = s.sent.as_ref();
        if !force && before.is_some_and(|sent| (sent.size, sent.bounds) == (size, bounds)) {
            return;
        }
        if s.role == Role::Panel {
            let n = info.notch.unwrap_or_default();
            let scale = info.scale;
            s.object.notch(n.x / scale, n.y / scale, n.width / scale, n.height / scale);
        }
        if before.is_none_or(|sent| sent.bounds != bounds) {
            s.object.bounds(bounds.0, bounds.1);
        }
        let last = SERIAL_COUNTER.next_serial();
        let first = before.map_or(last, |sent| sent.first);
        s.object.configure(last.into(), size.0, size.1);
        self.shell.surfaces[i].sent = Some(Sent { size, bounds, first, last });
    }

    fn map(&mut self, i: usize, size: Size) {
        let s = &self.shell.surfaces[i];
        let (role, on, root) = (s.role, s.on, s.surface.clone());
        let first = s.node.is_none();
        if first {
            let Some(layer) = self.desktop.layer(on, place::layer(role)) else { return };
            let node = Node {
                material: material(role),
                clip: true,
                visible: false,
                ..Node::new(Rect::default(), Content::None)
            };
            let Some(node) = self.scene.insert(layer, node) else { return };
            self.shell.surfaces[i].node = Some(node);
            self.show_tree(&root, node);
            self.remove_ghosts(i);
        }
        self.place(i, size);
        if role == Role::Panel {
            self.reserve(on, Reserver::Panel, Insets { top: size.height, ..Insets::default() });
        }
        if first && self.shell.surfaces[i].node.is_some() {
            self.tell_visibility(i, visible(role, self.shell.surfaces[i].open, self.desktop.view()));
        }
    }

    fn unmap(&mut self, i: usize) {
        let s = &mut self.shell.surfaces[i];
        let Some(node) = s.node.take() else { return };
        let (root, role, on) = (s.surface.clone(), s.role, s.on);
        self.drop_tree(&root);
        self.scene.remove(node);
        if role == Role::Panel {
            self.reserve(on, Reserver::Panel, Insets::default());
        }
    }

    /// Puts the surface where its role belongs on the output it is on.
    fn place(&mut self, i: usize, size: Size) {
        let s = &self.shell.surfaces[i];
        let (Some(node), Some(output)) = (s.node, self.outputs.rect(s.on)) else { return };
        let parent = |object: &DwergSurfaceV1| {
            let parent = self.shell.surfaces.iter().find(|p| p.object == *object && p.on == s.on)?;
            Some(self.scene.node(parent.node?)?.rect.at_rest())
        };
        let anchor = s.anchors.iter().find_map(|(object, r)| {
            let p = parent(object)?;
            Some(Rect::new(p.x + r.x, p.y + r.y, r.width, r.height))
        });
        let reserved = self.desktop.layout().output(s.on).map_or(0., |o| o.reserved.top);
        let rect = place::rect(s.role, size, output.size(), reserved, anchor);
        let radius = s.radius.unwrap_or_else(|| place::radius(s.role));
        let show = visible(s.role, s.open, self.desktop.view());
        if let Some(node) = self.scene.node_mut(node) {
            node.rect = rect.into();
            node.radius = radius.into();
            node.visible = show;
        }
    }

    fn place_again(&mut self, i: usize) {
        if let Some(size) = surface_size(&self.shell.surfaces[i].surface) {
            self.place(i, size);
        }
    }

    fn tell_visibility(&self, i: usize, shown: bool) {
        let s = &self.shell.surfaces[i];
        s.object.visibility(if shown { Visibility::Shown } else { Visibility::Hidden });
        let at = s.node.and_then(|node| self.scene.node(node)).map(|node| node.rect.at_rest());
        if let (true, Some(at), Some(output)) = (shown, at, self.outputs.rect(s.on)) {
            s.object.position((output.x + at.x).round() as i32, (output.y + at.y).round() as i32);
        }
    }

    fn set_open(&mut self, i: usize, open: bool, reason: Reason) {
        let s = &mut self.shell.surfaces[i];
        if s.open == open || !opens(s.role) || s.node.is_none() {
            return;
        }
        s.open = open;
        let role = s.role;
        if open && role == Role::Popup {
            for other in (0..self.shell.surfaces.len()).filter(|other| *other != i) {
                if self.shell.surfaces[other].role == Role::Popup {
                    self.set_open(other, false, Reason::Replaced);
                }
            }
        }
        self.place_again(i);
        self.tell_visibility(i, open);
        let object = &self.shell.surfaces[i].object;
        if open {
            object.opened(reason);
            object.settled(dwerg_surface_v1::State::Open);
        } else {
            object.closed(reason);
            object.settled(dwerg_surface_v1::State::Closed);
            self.follow(i);
        }
        self.refresh_focus();
        self.refresh_pointer();
        self.redraw_all();
    }

    /// Opens or closes the popup or dialog of a name on the output in use, as its key does.
    pub fn toggle_surface(&mut self, name: &str, reason: dwerg_surface_v1::Reason) {
        let Some(output) = self.output_in_use() else { return };
        // One that goes with the output in use stays where it was opened, and its key closes it from everywhere.
        let there = |s: &RoleSurface| s.fixed.is_none_or(|fixed| fixed == output);
        let found = self.shell.surfaces.iter().position(|s| opens(s.role) && s.name == name && there(s));
        match found {
            Some(i) => self.set_open(i, !self.shell.surfaces[i].open, reason),
            None => self.shell.desktops.iter().for_each(|d| d.wanted(name.into(), output.raw())),
        }
    }

    /// The popups that are open and the surfaces that are not follow the output in use.
    pub(crate) fn output_in_use_changed(&mut self) {
        (0..self.shell.surfaces.len()).for_each(|i| self.follow(i));
    }

    fn follow(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        if let Some(output) = self.output_in_use().filter(|output| s.fixed.is_none() && !s.open && s.on != *output) {
            self.move_to(i, output);
        }
    }

    fn move_to(&mut self, i: usize, output: OutputId) {
        let s = &mut self.shell.surfaces[i];
        let from = std::mem::replace(&mut s.on, output);
        let (root, node, role, configured) = (s.surface.clone(), s.node, s.role, s.sent.is_some());
        if let Some(old) = self.outputs.output(from) {
            old.leave(&root);
        }
        if let Some(new) = self.outputs.output(output) {
            new.enter(&root);
        }
        self.scale_for(&root);
        if let (Some(node), Some(layer)) = (node, self.desktop.layer(output, place::layer(role))) {
            self.scene.reparent(node, layer);
        }
        if configured {
            self.configure(i, true);
        }
        self.place_again(i);
    }

    pub(crate) fn overview_changed(&mut self) {
        self.tell_overview();
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if s.open && s.role == Role::Popup {
                self.set_open(i, false, Reason::Desktop);
            } else if matches!(s.role, Role::Dash | Role::Search | Role::Labels | Role::GridPage) {
                self.place_again(i);
                let s = &self.shell.surfaces[i];
                self.tell_visibility(i, s.node.is_some() && visible(s.role, s.open, self.desktop.view()));
            }
        }
    }

    /// The shell's surface that has the keyboard.
    pub(crate) fn shell_focus(&self) -> Option<WlSurface> {
        let view = self.desktop.view();
        let takes = |s: &&RoleSurface| {
            s.node.is_some()
                && visible(s.role, s.open, view)
                && match s.role {
                    Role::Lock | Role::Dialog | Role::Search => true,
                    Role::Popup => !s.has_input_method,
                    _ => s.keyboard,
                }
        };
        let of = |role: Role| self.shell.surfaces.iter().filter(takes).find(|s| s.role == role);
        let order = [Role::Lock, Role::Dialog, Role::Popup, Role::Search, Role::Dash, Role::Banner, Role::Panel];
        order.into_iter().find_map(of).map(|s| s.surface.clone())
    }

    /// A press outside of an open popup closes it. True when it did, and then the press goes no further. One on the bar
    /// leaves it to the shell, which closes the popup or opens another one in its place.
    pub(crate) fn shell_pressed(&mut self, root: Option<&WlSurface>) -> bool {
        let on = root.and_then(|root| self.shell.index(root));
        if on.is_some_and(|i| matches!(self.shell.surfaces[i].role, Role::Panel | Role::BarItem)) {
            return false;
        }
        let mut closed = false;
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if s.role == Role::Popup && s.open && on != Some(i) {
                self.set_open(i, false, Reason::Pointer);
                closed = true;
            }
        }
        closed
    }

    /// The popup of the shell that is open.
    pub(crate) fn shell_popup(&self) -> Option<&WlSurface> {
        self.shell.surfaces.iter().find(|s| s.role == Role::Popup && s.open).map(|s| &s.surface)
    }

    /// The surface that takes all input while it is there: the lock, else a dialog.
    pub(crate) fn shell_modal(&self) -> Option<&WlSurface> {
        let of = |role| {
            let mut all = self.shell.surfaces.iter();
            all.find(|s| s.role == role && s.node.is_some() && (s.open || role == Role::Lock)).map(|s| &s.surface)
        };
        of(Role::Lock).or_else(|| of(Role::Dialog))
    }

    /// Whether a surface lets the pointer through to what is behind it.
    pub(crate) fn shell_ignores_pointer(&self, root: &WlSurface) -> bool {
        self.shell.index(root).is_some_and(|i| self.shell.surfaces[i].role == Role::Osd)
    }

    /// Where a surface of the shell is on the desktop, at rest.
    pub(crate) fn shell_rect(&self, root: &WlSurface) -> Option<Rect> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        let (output, rect) = (self.outputs.rect(s.on)?, self.scene.node(s.node?)?.rect.at_rest());
        Some(Rect::new(output.x + rect.x, output.y + rect.y, rect.width, rect.height))
    }

    /// The node that holds the menus of a surface of the shell, and the corner of that surface in it. They are not laid
    /// into the surface's own node, which cuts off what is outside of its corners.
    pub(crate) fn shell_popup_layer(&self, root: &WlSurface) -> Option<(NodeId, dwerg_layout::Point)> {
        let s = &self.shell.surfaces[self.shell.index(root)?];
        let rect = self.scene.node(s.node?)?.rect.at_rest();
        Some((self.desktop.layer(s.on, place::layer(s.role))?, dwerg_layout::Point::new(rect.x, rect.y)))
    }

    /// An output is gone, and what the shell has on it.
    pub(crate) fn finish_surfaces(&mut self, output: OutputId) {
        self.shell.ghosts.retain(|ghost| ghost.on != output);
        let next = self.outputs.ids().first().copied();
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].on != output {
                continue;
            }
            match (self.shell.surfaces[i].fixed, next) {
                (None, Some(next)) => {
                    self.set_open(i, false, Reason::Desktop);
                    self.move_to(i, next);
                }
                _ => {
                    self.unmap(i);
                    self.shell.surfaces[i].object.finished();
                }
            }
        }
    }

    fn remove_surface(&mut self, object: &DwergSurfaceV1) {
        let Some(i) = self.shell.surfaces.iter().position(|s| s.object == *object) else { return };
        self.unmap(i);
        self.shell.surfaces.remove(i);
        self.refresh_focus();
        self.redraw_all();
    }

    /// The `wl_surface` of a role is gone without a word, as when the shell dies. The panel stays as it was.
    pub(crate) fn shell_surface_lost(&mut self, root: &WlSurface) {
        let Some(i) = self.shell.index(root) else { return };
        if self.shell.surfaces[i].role != Role::Panel {
            self.unmap(i);
        }
        let s = self.shell.surfaces.remove(i);
        if let Some(node) = s.node {
            let pictures = self.leave_tree(root);
            self.shell.ghosts.push(Ghost { role: s.role, name: s.name, on: s.on, node, pictures });
        }
        self.refresh_focus();
        self.redraw_all();
    }

    fn remove_ghosts(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let same = |g: &mut Ghost| g.role == s.role && g.name == s.name && g.on == s.on;
        for ghost in self.shell.ghosts.extract_if(.., same).collect::<Vec<_>>() {
            self.scene.remove(ghost.node);
            ghost.pictures.into_iter().for_each(|id| self.remove_picture(id));
        }
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl GlobalDispatch2<DwergShellV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        client: &Client,
        resource: New<DwergShellV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let locks = client.get_data::<ClientState>().is_some_and(|data| data.kind == Kind::Lock);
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
                // The output of the request may have gone a moment ago.
                let known = output.is_none() || fixed.is_some();
                let Some(on) = fixed.or_else(|| state.output_in_use()).filter(|_| known) else {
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
                    asked: (0, 0),
                    sent: None,
                    acknowledged: false,
                    open: false,
                    keyboard: false,
                    radius: None,
                    anchors: Vec::new(),
                    pending: Pending::default(),
                    parts: Vec::new(),
                    update: None,
                    has_input_method: false,
                    commits: 0,
                });
                state.scale_for(&surface);
            }
            dwerg_shell_v1::Request::GetDesktop { id } => {
                let desktop = init.init(id, desktop::Object);
                if self.locks {
                    return shell.post_error(Error::InvalidRole, "the lock process gets no windows");
                }
                state.send_model(&desktop);
                state.shell.desktops.push(desktop);
            }
            dwerg_shell_v1::Request::GetLock { id } => {
                init.init(id, LockObject);
                if !self.locks {
                    shell.post_error(Error::InvalidRole, "only the lock process can unlock");
                }
            }
            _ => {}
        }
    }
}

/// What ends the lock. There is no lock before WP 2K, so nothing to end.
struct LockObject;

impl Dispatch2<DwergLockV1, State> for LockObject {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &DwergLockV1,
        _: dwerg_lock_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}

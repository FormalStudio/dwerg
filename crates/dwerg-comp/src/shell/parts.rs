//! Parts: pieces of a surface's picture, each placed by the compositor between the stops the shell declared, by a number
//! that moves without a commit.

use std::collections::{BTreeMap, BTreeSet};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{OutputId, Point, Rect, Size, WindowId};
use dwerg_protocol::server::{
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{self, Attach, Driver, Kind},
};
use dwerg_scene::{
    Color, ColorValue, Content, ContentId, Corners, Node, NodeId, ProgressId, RectValue, Replacement, Value,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::{RoleSurface, motion::rests_at, place};
use crate::{State, TimerId, bar::SLIDES, desktop::Layer, frames::Cut, surface::Laid};

/// Where a drag can be let go, in the picture of a surface.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    pub id: u32,
    pub rect: Rect,
}

/// A piece of a surface that the compositor places.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// What it shows.
    pub kind: Kind,
    /// The point its rectangles count from.
    pub attach: Attach,
    /// The window it belongs to, or 0.
    pub target: u32,
    /// The number that takes it from stop to stop.
    pub driver: Driver,
    /// Which of the shell's own numbers, for [`Driver::Track`].
    pub track: u32,
    /// How much of the picture it shows.
    pub size: (f64, f64),
    /// By rising position, and never empty once it is committed.
    pub stops: Vec<Stop>,
}

/// How a part looks when its driver is at a number.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    /// The number.
    pub at: u32,
    /// Where in the picture the piece begins.
    pub source: (f64, f64),
    /// Where it is drawn.
    pub rect: Rect,
    /// Of its corners.
    pub radius: f64,
    /// How far in from the left and the right edge it goes from nothing to all.
    pub fade: (f64, f64),
    /// 0 to 1.
    pub opacity: f64,
    /// For [`Kind::Solid`].
    pub color: Color,
}

/// A number that parts follow and the shell does not set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Number {
    /// 0 closed, 1 window previews, 2 app grid.
    Overview,
    /// The index of the workspace that an output shows.
    Workspace(OutputId),
    /// 1 while a window's preview is pointed at.
    Hover(WindowId),
}

/// One of the shell's own numbers.
pub(super) struct Track {
    progress: ProgressId,
    arrives: Option<TimerId>,
}

/// A track that is sent somewhere with the next commit.
pub(super) struct SetTrack {
    pub track: u32,
    pub value: f64,
    pub duration: u32,
    pub curve: Curve,
}

/// The nodes of a part.
pub(super) struct Piece {
    /// What it was made from. The surface may have other parts already while these are still there.
    part: Part,
    node: NodeId,
    /// What it is laid into when that is not the surface: a place at a window, or behind the bar.
    holder: Option<NodeId>,
    /// The pictures of the window that a preview shows, and their nodes.
    window: Vec<(Laid, NodeId)>,
    /// The corners that are cut off them.
    cut: Cut,
    /// The title bar over them.
    bar: Vec<(Rect, Content)>,
}

impl Piece {
    /// Whether it is laid out from the lower edge of the panel.
    pub fn is_under_notch(&self) -> bool {
        self.part.attach == Attach::NotchBottom
    }
}

/// The stops of a part with the progress between them.
struct Along<'a> {
    progress: ProgressId,
    stops: &'a [Stop],
}

impl Along<'_> {
    fn value(&self, of: impl Fn(&Stop) -> f64) -> Value {
        match self.stops {
            [] => 0.0.into(),
            [only] => of(only).into(),
            stops => {
                let stops = stops.iter().map(|stop| (f64::from(stop.at), Motion::at(of(stop)))).collect();
                Value::Shared { progress: self.progress, stops }
            }
        }
    }

    fn rect(&self, of: impl Fn(&Stop) -> Rect) -> RectValue {
        RectValue {
            x: self.value(|stop| of(stop).x),
            y: self.value(|stop| of(stop).y),
            width: self.value(|stop| of(stop).width),
            height: self.value(|stop| of(stop).height),
        }
    }

    fn color(&self) -> ColorValue {
        ColorValue {
            r: self.value(|stop| stop.color.r.into()),
            g: self.value(|stop| stop.color.g.into()),
            b: self.value(|stop| stop.color.b.into()),
            a: self.value(|stop| stop.color.a.into()),
        }
    }

    /// What shows this, with the stops moved by so much.
    fn node(&self, by: Point, content: Content) -> Node {
        Node {
            radius: Corners::<f64>::from(0.).map(|_| self.value(|stop| stop.radius)),
            fade: (self.value(|stop| stop.fade.0), self.value(|stop| stop.fade.1)),
            opacity: self.value(|stop| stop.opacity),
            ..Node::new(self.rect(|stop| moved(stop.rect, by)), content)
        }
    }
}

fn moved(rect: Rect, by: Point) -> Rect {
    Rect::new(rect.x + by.x, rect.y + by.y, rect.width, rect.height)
}

/// Where a picture of this size goes in a rectangle so that all of it is seen, and how much smaller it is there.
fn centred(size: Size, rect: Rect) -> (Point, f64) {
    let scale = (rect.width / size.width.max(1.)).min(rect.height / size.height.max(1.));
    let across = (rect.width - size.width * scale) / 2.;
    (Point::new(across, (rect.height - size.height * scale) / 2.), scale)
}

impl State {
    /// What a part follows.
    fn number(&mut self, number: Number) -> ProgressId {
        let window = match number {
            Number::Overview => return self.desktop.overview(),
            Number::Workspace(output) => return self.desktop.switch(output).unwrap_or(self.desktop.overview()),
            Number::Hover(window) => window,
        };
        if let Some(progress) = self.shell.hovers.get(&window) {
            return *progress;
        }
        let hovered = self.shell.hovered == Some(window);
        let progress = self.scene.add_progress(Motion::at(hovered.into()));
        self.shell.hovers.insert(window, progress);
        progress
    }

    /// Forgets the number of a window that is gone.
    pub(super) fn drop_hover(&mut self, window: WindowId) {
        if let Some(progress) = self.shell.hovers.remove(&window) {
            self.scene.remove_progress(progress);
        }
    }

    /// Another window's preview is pointed at, or none.
    pub(crate) fn hover(&mut self, window: Option<WindowId>) {
        let before = std::mem::replace(&mut self.shell.hovered, window);
        if before == window {
            return;
        }
        let (now, style) = (self.now(), Style::new(200, Curve::EaseOutQuad));
        for window in before.into_iter().chain(window) {
            let to = (self.shell.hovered == Some(window)).into();
            let progress = self.shell.hovers.get(&window);
            if let Some(progress) = progress.and_then(|progress| self.scene.progress_mut(*progress)) {
                progress.to(now, to, style);
            }
        }
        self.hover_preview(window);
        self.redraw_all();
    }

    /// The progress a part follows.
    fn driver(&mut self, i: usize, part: &Part) -> ProgressId {
        match (part.driver, WindowId::new(part.target)) {
            (Driver::Overview, _) => self.number(Number::Overview),
            (Driver::Workspace, _) => self.number(Number::Workspace(self.shell.surfaces[i].on)),
            (Driver::Hover, Some(window)) if self.desktop.layout().window(window).is_some() => {
                self.number(Number::Hover(window))
            }
            _ => self.track(i, part.track),
        }
    }

    fn track(&mut self, i: usize, track: u32) -> ProgressId {
        if let Some(track) = self.shell.surfaces[i].tracks.get(&track) {
            return track.progress;
        }
        let progress = self.scene.add_progress(Motion::at(0.));
        self.shell.surfaces[i].tracks.insert(track, Track { progress, arrives: None });
        progress
    }

    /// Sends a track to its new value, and has the shell told when it is there.
    pub(super) fn send_track(&mut self, i: usize, to: &SetTrack) {
        let progress = self.track(i, to.track);
        let now = self.now();
        let Some(motion) = self.scene.progress_mut(progress) else { return };
        motion.to(now, to.value, Style::new(to.duration, to.curve));
        if to.duration == 0 {
            motion.jump(to.value);
        }
        let there = rests_at(now, |time| motion.is_settled(time));
        let object = self.shell.surfaces[i].object.clone();
        let track = to.track;
        let arrives = (to.duration > 0).then(|| {
            self.at(there, move |state| {
                if let Some(s) = state.shell.of(&object) {
                    s.tracks.entry(track).and_modify(|track| track.arrives = None);
                    s.object.arrived(track);
                }
            })
        });
        let known = self.shell.surfaces[i].tracks.get_mut(&track);
        if let Some(before) = known.and_then(|known| std::mem::replace(&mut known.arrives, arrives)) {
            self.cancel(before);
        }
    }

    /// Forgets the tracks of a surface that is gone.
    pub(super) fn drop_tracks(&mut self, tracks: BTreeMap<u32, Track>) {
        for track in tracks.into_values() {
            self.scene.remove_progress(track.progress);
            if let Some(arrives) = track.arrives {
                self.cancel(arrives);
            }
        }
    }

    /// Changes parts that are only colours where they are, so that no other is drawn again. False when they are others.
    pub(super) fn change_solids(&mut self, i: usize, parts: &[Part]) -> bool {
        let pieces: Vec<_> =
            self.shell.surfaces[i].pieces.iter().map(|piece| (piece.part.clone(), piece.node)).collect();
        let same = |(old, new): (&(Part, NodeId), &Part)| {
            let is_solid = new.kind == Kind::Solid && new.attach == Attach::Surface;
            is_solid && Part { stops: Vec::new(), ..old.0.clone() } == Part { stops: Vec::new(), ..new.clone() }
        };
        if parts.is_empty() || pieces.len() != parts.len() || !pieces.iter().zip(parts).all(same) {
            return false;
        }
        for (at, ((old, node), new)) in pieces.into_iter().zip(parts).enumerate() {
            if old == *new {
                continue;
            }
            let along = Along { progress: self.driver(i, new), stops: &new.stops };
            if let Some(node) = self.scene.node_mut(node) {
                *node = along.node(Point::default(), Content::Color(along.color()));
            }
            self.shell.surfaces[i].pieces[at].part = new.clone();
        }
        true
    }

    /// Lays a surface into its frame, whole or in the parts it has now.
    pub(super) fn lay_parts(&mut self, i: usize) {
        let sign = self.shell.surfaces[i].pieces.iter().find(|piece| piece.part.attach == Attach::Bar);
        let sign = sign.and_then(|sign| self.scene.node(sign.holder?)).map(|sign| sign.opacity.clone());
        self.drop_pieces(i);
        let s = &self.shell.surfaces[i];
        let (root, on, role, parts) = (s.surface.clone(), s.on, s.role, s.parts.clone());
        let (Some(frame), Some(tree)) = (s.node, self.surfaces.tree_node(&root)) else { return };
        let (pictures, own) = self.surfaces.laid(&root);
        let Some(own) = own.map(|own| pictures[own]) else { return };
        let mut pieces = Vec::new();
        for part in parts.iter().filter(|part| part.kind != Kind::Frame) {
            let progress = self.driver(i, part);
            let along = Along { progress, stops: &part.stops };
            let at = self.scene.node(frame).map(|node| node.rect.at_rest()).unwrap_or_default();
            let bar = self.bar(on);
            let mut by = Point::default();
            let (holder, into) = match part.attach {
                Attach::NotchLeft => {
                    by = Point::new(bar.notch.x - at.x, bar.notch.y - at.y);
                    (None, None)
                }
                Attach::NotchRight => {
                    by = Point::new(bar.notch.x + bar.notch.width - at.x, bar.notch.y - at.y);
                    (None, None)
                }
                Attach::NotchBottom => {
                    let place = Rect::new(bar.notch.x + bar.notch.width / 2., bar.height, 0., 0.);
                    let layer = self.desktop.layer(on, place::layer(role));
                    let holder = layer.and_then(|layer| self.scene.insert(layer, Node::new(place, Content::None)));
                    if let (Some(holder), Some(panel)) = (holder, bar.node) {
                        self.scene.restack(holder, Some(panel));
                    }
                    (holder, holder)
                }
                Attach::Bar => {
                    let layer = self.desktop.layer(on, place::layer(role));
                    let faint = sign.clone().unwrap_or_else(|| f64::from(self.bar_is_gone(on)).into());
                    let place = Node { opacity: faint, ..Node::new(Rect::new(at.x, at.y, 0., 0.), Content::None) };
                    let holder = layer.and_then(|layer| self.scene.insert(layer, place));
                    (holder, holder)
                }
                Attach::WindowBottom | Attach::WindowCorner => {
                    let place = WindowId::new(part.target).and_then(|window| self.at_window(window, on, part.attach));
                    // One whose window is not on this output is not shown.
                    let Some((workspace, point)) = place else { continue };
                    let holder = self.scene.insert(frame, workspace);
                    let point = Node::new(point, Content::None);
                    (holder, holder.and_then(|holder| self.scene.insert(holder, point)))
                }
                _ => (None, None),
            };
            let zoom = (own.source.width / own.rect.width, own.source.height / own.rect.height);
            let source = |stop: &Stop| {
                let (x, y) = (own.source.x + stop.source.0 * zoom.0, own.source.y + stop.source.1 * zoom.1);
                Rect::new(x, y, part.size.0 * zoom.0, part.size.1 * zoom.1)
            };
            let content = match part.kind {
                Kind::Solid => Content::Color(along.color()),
                Kind::Preview => Content::None,
                _ => Content::Picture { id: own.content, source: along.rect(source) },
            };
            let node = Node { input: part.kind == Kind::Picture, ..along.node(by, content) };
            let Some(node) = self.scene.insert(into.unwrap_or(tree), node) else { continue };
            let target = WindowId::new(part.target).filter(|_| part.kind == Kind::Preview);
            let window = target.map(|window| self.lay_window(window, node, on, &along)).unwrap_or_default();
            let cut = target.map(|window| self.cut_of(window)).unwrap_or_default();
            let bar = target.map(|window| self.bar_pieces(window)).unwrap_or_default();
            pieces.push(Piece { part: part.clone(), node, holder, window, cut, bar });
        }
        // Without a part to show, the picture is shown whole.
        let cut = parts.iter().any(|part| part.kind != Kind::Frame);
        let nodes = cut.then(|| pieces.iter().map(|piece| piece.node).collect());
        let s = &mut self.shell.surfaces[i];
        (s.pieces, s.laid) = (pieces, Some(own));
        self.show_pieces(&root, nodes);
        self.tell_previews();
        if matches!(role, Role::Panel | Role::BarItem) {
            self.keep_signs(on);
            self.panel_changed(on);
        }
    }

    /// Has what stays of a bar that hides stand still while the bar moves, and come as that goes.
    pub(crate) fn keep_signs(&mut self, on: OutputId) {
        let (now, gone, still) = (self.now(), self.bar_is_gone(on), self.settings.motion.reduced);
        let bar = self.desktop.layer(on, Layer::Panel).and_then(|layer| self.scene.node(layer));
        let down = match bar.map(|bar| &bar.transform.y) {
            Some(Value::Own(down)) => *down,
            _ => Motion::at(0.),
        };
        let panels = self.shell.surfaces.iter().filter(|s| s.role == Role::Panel && s.on == on);
        let signs = panels.flat_map(|s| &s.pieces).filter(|piece| piece.part.attach == Attach::Bar);
        for sign in signs.filter_map(|piece| piece.holder) {
            let Some(sign) = self.scene.node_mut(sign) else { continue };
            sign.transform.y = Value::Own(down.mirrored());
            if let Value::Own(opacity) = &mut sign.opacity {
                if still {
                    opacity.jump(gone.into());
                } else {
                    opacity.to(now, gone.into(), SLIDES);
                }
            }
        }
    }

    /// The shell has died, and nobody says any more whether what stays of its hidden bar is true.
    pub(super) fn drop_signs(&mut self, i: usize) {
        for holder in self.shell.surfaces[i].pieces.iter().filter_map(|piece| piece.holder) {
            self.scene.remove(holder);
        }
    }

    /// The ink travels inside the bar, whose fill already moves with the layer.
    pub(crate) fn panel_ink(&self, on: OutputId) -> Vec<NodeId> {
        let mut ink = Vec::new();
        for surface in self.shell.surfaces.iter().filter(|s| s.on == on) {
            if surface.role == Role::Panel {
                for piece in &surface.pieces {
                    let line = piece.part.kind == Kind::Solid
                        && piece.part.stops.first().is_some_and(|stop| stop.radius == 0.);
                    if !line {
                        ink.push(piece.node);
                    }
                }
            } else if surface.role == Role::BarItem {
                ink.extend(surface.node);
            }
        }
        ink
    }

    /// Takes the parts away, and lays the subsurfaces back into the surface.
    pub(super) fn drop_pieces(&mut self, i: usize) {
        let pieces = std::mem::take(&mut self.shell.surfaces[i].pieces);
        let root = self.shell.surfaces[i].surface.clone();
        if let Some(tree) = self.surfaces.tree_node(&root) {
            for child in self.surfaces.laid(&root).0 {
                self.scene.reparent(child.node, tree);
            }
        }
        for piece in pieces {
            self.scene.remove(piece.holder.unwrap_or(piece.node));
        }
        self.tell_previews();
    }

    /// Puts the subsurfaces of a surface with parts into the part that their middle is in, where they follow it. One that
    /// no part covers is not shown.
    pub(crate) fn lay_children(&mut self, root: &WlSurface) {
        let Some(i) = self.shell.index(root) else { return };
        if self.shell.surfaces[i].parts.iter().all(|part| part.kind == Kind::Frame) {
            return;
        }
        let (pictures, own) = self.surfaces.laid(root);
        for (_, child) in pictures.into_iter().enumerate().filter(|(i, _)| Some(*i) != own) {
            let middle = Point::new(child.rect.x + child.rect.width / 2., child.rect.y + child.rect.height / 2.);
            let into = self.piece_at(i, middle).map(|piece| (piece.part.clone(), piece.node));
            let rect = into.map(|(part, piece)| {
                let along = Along { progress: self.driver(i, &part), stops: &part.stops };
                self.scene.reparent(child.node, piece);
                along.rect(|stop| moved(child.rect, Point::new(-stop.source.0, -stop.source.1)))
            });
            if let Some(node) = self.scene.node_mut(child.node) {
                node.visible = rect.is_some();
                node.rect = rect.unwrap_or(child.rect.into());
            }
        }
    }

    /// The part that shows a point of the picture.
    fn piece_at(&self, i: usize, point: Point) -> Option<&Piece> {
        self.shell.surfaces[i].pieces.iter().find(|piece| piece.part.covers(point))
    }

    /// Previews are copies of window pictures, outside the window's own scene subtree.
    pub(crate) fn private_parts(&self, private: &BTreeSet<WindowId>, changes: &mut BTreeMap<NodeId, Replacement>) {
        let hidden = |window: WindowId| private.contains(&window) || self.desktop.layout().window(window).is_none();
        for surface in &self.shell.surfaces {
            // The picker, the screenshot banner and the notification list can contain a frozen local picture.
            // Switcher titles share a single bitmap. Hide it together with its private previews.
            let switcher = surface.name == "switcher"
                && (!private.is_empty()
                    || surface.pieces.iter().any(|piece| {
                        piece.part.kind == Kind::Preview && WindowId::new(piece.part.target).is_some_and(hidden)
                    }));
            if (surface.role == Role::Banner
                || switcher
                || surface.is_input()
                || matches!(
                    surface.name.as_str(),
                    "screenshot" | "clipboard" | "calendar" | "sharing" | "authentication" | "ask" | "run"
                ))
                && let Some(node) = surface.node
                && self.scene.node(node).is_some_and(|node| node.visible)
            {
                changes.insert(node, Replacement::Omit);
            }
            for piece in &surface.pieces {
                if (piece.part.kind != Kind::Preview && surface.role != Role::Labels)
                    || !WindowId::new(piece.part.target).is_some_and(hidden)
                {
                    continue;
                }
                if piece.part.kind == Kind::Preview {
                    changes.insert(piece.node, Replacement::Cover(self.private_cover()));
                } else {
                    changes.insert(piece.node, Replacement::Omit);
                }
            }
        }
    }

    /// The surfaces that show what plays: those over the bar, and the panel that opens from there. The title that comes out
    /// from under the notch is laid out beside its surface and not in it.
    pub(crate) fn now_playing_nodes(&self) -> impl Iterator<Item = NodeId> {
        let plays =
            |s: &&RoleSurface| matches!(s.role, Role::BarItem | Role::Popup) && s.name.starts_with("now-playing");
        let nodes = self.shell.surfaces.iter().filter(plays);
        let nodes = nodes.flat_map(|s| s.node.into_iter().chain(s.pieces.iter().filter_map(|piece| piece.holder)));
        nodes.filter(|node| self.scene.node(*node).is_some_and(|node| node.visible))
    }

    /// The button of what plays is in the picture of the bar, which shows it lit. These are the pieces that have it, each
    /// with where the button begins and ends in the piece, in parts of its width.
    pub(crate) fn now_playing_button(&self, on: OutputId) -> Vec<(NodeId, [f64; 2])> {
        let on_bar = |s: &&RoleSurface| s.on == on;
        let item = |name: &str| {
            let item = self.shell.surfaces.iter().filter(on_bar).find(|s| s.role == Role::BarItem && s.name == name)?;
            Some((item, item.anchors.first()?.1))
        };
        // The cover and the bars stand at the ends of its room. Both stay where they were after the last song, and then the
        // bars have no parts.
        let (Some((_, cover)), Some((bars, end))) = (item("now-playing-cover"), item("now-playing-spectrum")) else {
            return Vec::new();
        };
        if bars.parts.is_empty() {
            return Vec::new();
        }
        // What the shell has around that room in its button, `BESIDE` and `MARGIN` there.
        let around = 9. * self.settings.fonts.text_scale() * self.settings.accessibility.text() + 3.;
        let from = cover.x.min(end.x) - around;
        let to = (cover.x + cover.width).max(end.x + end.width) + around;
        let panels = self.shell.surfaces.iter().filter(on_bar).filter(|s| s.role == Role::Panel);
        let pieces = panels.flat_map(|s| &s.pieces).filter(|piece| piece.part.kind == Kind::Picture);
        let within = |piece: &Piece| {
            let (first, wide) = (piece.part.stops.first()?.source.0, piece.part.size.0);
            let share = [from, to].map(|x| ((x - first) / wide).clamp(0., 1.));
            (share[0] < share[1]).then_some((piece.node, share))
        };
        pieces.filter_map(within).collect()
    }

    /// The pictures of a window, as large as the rectangle of a part allows, with the corners that it has on the desktop.
    fn lay_window(&mut self, window: WindowId, into: NodeId, on: OutputId, along: &Along<'_>) -> Vec<(Laid, NodeId)> {
        let Some(root) = self.xdg.surface(window).cloned() else { return Vec::new() };
        let Some(whole) = self.window_geometry(window) else { return Vec::new() };
        let (pictures, cut) = (self.surfaces.laid(&root).0, self.cut_of(window));
        let pixels = self.outputs.info(on).map_or(1., |info| info.scale);
        // What is left out at each edge. That is in whole pixels here as well, or a part of one would be seen.
        let inset = |scale: f64| cut.beyond.map(|by| (-by * scale * pixels - 1e-6).ceil().max(0.) / pixels);
        let shape = along.rect(|stop| {
            let (corner, scale) = centred(whole.size(), stop.rect);
            let [left, top, right, bottom] = inset(scale);
            let (width, height) = (whole.width * scale - left - right, whole.height * scale - top - bottom);
            Rect::new(corner.x + left, corner.y + top, width.max(0.), height.max(0.))
        });
        let radius = cut.corners.map(|radius| along.value(|stop| radius * centred(whole.size(), stop.rect).1));
        let [top_left, top_right, bottom_right, bottom_left] = radius;
        let shape = Node {
            clip: cut != Cut::default(),
            radius: Corners { top_left, top_right, bottom_right, bottom_left },
            ..Node::new(shape, Content::None)
        };
        let Some(into) = self.scene.insert(into, shape) else { return Vec::new() };
        let bar = self.bar_pieces(window);
        let mut lay = |rect: Rect, content: Content| {
            let rect = along.rect(|stop| {
                let scale = centred(whole.size(), stop.rect).1;
                let [left, top, ..] = inset(scale);
                Rect::new(rect.x * scale - left, rect.y * scale - top, rect.width * scale, rect.height * scale)
            });
            self.scene.insert(into, Node::new(rect, content))
        };
        let own = |laid: Laid| {
            let rect = Rect { x: laid.rect.x - whole.x, y: laid.rect.y - whole.y, ..laid.rect };
            Some((laid, lay(rect, Content::Picture { id: laid.content, source: laid.source.into() })?))
        };
        let laid = pictures.into_iter().filter_map(own).collect();
        for (rect, content) in bar {
            lay(rect, content);
        }
        laid
    }

    /// Lays the previews of a window again when it has other pictures, another size or other corners than they show.
    pub(crate) fn lay_previews(&mut self, root: &WlSurface) {
        let Some(window) = self.xdg.window(root) else { return };
        let (now, cut, bar) = (self.surfaces.laid(root).0, self.cut_of(window), self.bar_pieces(window));
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            let shows = |piece: &&Piece| piece.part.kind == Kind::Preview && piece.part.target == window.raw();
            let is_old = |piece: &Piece| {
                piece.cut != cut || piece.bar != bar || piece.window.iter().map(|(laid, _)| laid).ne(&now)
            };
            if s.pieces.iter().filter(shows).any(is_old) {
                self.lay_parts(i);
            }
        }
    }

    /// Notes which nodes show a window a second time, since a window that is seen in a preview goes on drawing.
    fn tell_previews(&mut self) {
        let mut seen: Vec<(ContentId, NodeId)> = Vec::new();
        for piece in self.shell.surfaces.iter().flat_map(|s| &s.pieces) {
            seen.extend(piece.window.iter().map(|(laid, node)| (laid.content, *node)));
        }
        let windows: Vec<_> = self.desktop.layout().windows().map(|window| window.id).collect();
        for root in windows.into_iter().filter_map(|id| self.xdg.surface(id).cloned()) {
            let (pictures, own) = self.surfaces.laid(&root);
            let own = own.map(|own| pictures[own].content);
            let nodes = seen.iter().filter(|(content, _)| Some(*content) == own).map(|(_, node)| *node).collect();
            self.surfaces.set_previews(&root, nodes);
        }
    }

    /// Lays the labels again, after the windows they belong to have moved.
    pub(crate) fn lay_labels(&mut self) {
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if s.role == Role::Labels && s.node.is_some() {
                self.lay_parts(i);
            }
        }
    }

    /// A point of a window's preview on an output, which follows its motion, in a node that follows its workspace.
    fn at_window(&self, window: WindowId, on: OutputId, attach: Attach) -> Option<(Node, RectValue)> {
        // One in the hand wears none.
        if self.window_output(window) != Some(on) || self.desktop.is_lifted(window) {
            return None;
        }
        let (across, down) = if attach == Attach::WindowBottom { (0.5, 1.) } else { (1., 0.) };
        self.desktop.beside_window(window, across, down, self.moment())
    }

    /// Where a rectangle of a surface's picture is in the surface's frame, at rest.
    pub(super) fn in_frame(&self, i: usize, rect: Rect) -> Rect {
        let tree = self.surfaces.tree_node(&self.shell.surfaces[i].surface).and_then(|tree| self.scene.node(tree));
        let corner = tree.map(|tree| tree.rect.at_rest()).unwrap_or_default();
        let rest = moved(rect, Point::new(corner.x, corner.y));
        let middle = Point::new(rect.x + rect.width / 2., rect.y + rect.height / 2.);
        let Some(Piece { part, node, .. }) = self.piece_at(i, middle) else { return rest };
        let progress = match self.scene.node(*node).map(|node| &node.rect.x) {
            Some(Value::Shared { progress, .. }) => self.scene.progress(*progress).map_or(0., |motion| motion.target()),
            _ => 0.,
        };
        let stop = part.stops.iter().rfind(|stop| f64::from(stop.at) <= progress).or(part.stops.first());
        let Some(stop) = stop else { return rest };
        moved(rest, Point::new(stop.rect.x - stop.source.0, stop.rect.y - stop.source.1))
    }

    /// The part that says how large the frame is, when there is one.
    pub(super) fn frame_part(&mut self, i: usize) -> Option<Frame> {
        let part = self.shell.surfaces[i].parts.iter().find(|part| part.kind == Kind::Frame).cloned()?;
        Some(Frame { progress: self.driver(i, &part), stops: part.stops })
    }

    /// The window whose label shows a point of a surface.
    pub(crate) fn labelled(&self, root: &WlSurface, point: Point) -> Option<WindowId> {
        let i = self.shell.index(root).filter(|i| self.shell.surfaces[*i].role == Role::Labels)?;
        self.piece_at(i, point).and_then(|piece| WindowId::new(piece.part.target))
    }

    /// The top bar of an output and the part of it that the display does not show.
    fn bar(&self, on: OutputId) -> Bar {
        let width = self.outputs.rect(on).unwrap_or_default().width;
        let panel = self.shell.surfaces.iter().find(|s| s.role == Role::Panel && s.on == on && self.has_bar(on));
        let node = panel.and_then(|panel| panel.node);
        let height = node.and_then(|node| self.scene.node(node)).map_or(0., |node| node.rect.at_rest().height);
        let notch = self.desktop.layout().output(on).and_then(|output| output.notch);
        Bar { node, height, notch: notch.unwrap_or(Rect::new(width / 2., 0., 0., height)) }
    }
}

/// The rectangle of a surface that grows.
pub(super) struct Frame {
    progress: ProgressId,
    stops: Vec<Stop>,
}

impl Frame {
    /// At the first stop.
    pub fn first(&self) -> Rect {
        self.stops.first().map(|stop| stop.rect).unwrap_or_default()
    }

    /// The rectangle of the surface's node when the first stop's corner is at a point, and of the picture in it, which
    /// stays where it is while the frame moves.
    pub fn laid(&self, at: Point) -> (RectValue, RectValue) {
        let along = Along { progress: self.progress, stops: &self.stops };
        let by = Point::new(at.x - self.first().x, at.y - self.first().y);
        let picture = |stop: &Stop| Rect::new(-stop.rect.x, -stop.rect.y, 0., 0.);
        (along.rect(|stop| moved(stop.rect, by)), along.rect(picture))
    }

    /// Its corners, when a stop says something about them.
    pub fn radius(&self) -> Option<Corners<Value>> {
        let along = Along { progress: self.progress, stops: &self.stops };
        let said = self.stops.iter().any(|stop| stop.radius > 0.);
        said.then(|| Corners::<f64>::from(0.).map(|_| along.value(|stop| stop.radius)))
    }
}

struct Bar {
    node: Option<NodeId>,
    height: f64,
    notch: Rect,
}

impl Part {
    /// Whether it shows a point of the picture at one of its stops.
    fn covers(&self, point: Point) -> bool {
        let at = |stop: &Stop| Rect::new(stop.source.0, stop.source.1, self.size.0, self.size.1).contains(point);
        self.kind == Kind::Picture && self.stops.iter().any(at)
    }
}

/// A curve of the protocol.
pub(super) fn curve(curve: dwerg_surface_v1::Curve) -> Curve {
    match curve {
        dwerg_surface_v1::Curve::EaseOutQuad => Curve::EaseOutQuad,
        dwerg_surface_v1::Curve::EaseOutCubic => Curve::EaseOutCubic,
        dwerg_surface_v1::Curve::EaseOutExpo => Curve::EaseOutExpo,
        dwerg_surface_v1::Curve::EaseOutSine => Curve::EaseOutSine,
        dwerg_surface_v1::Curve::EaseOutBack => Curve::EaseOutBack,
        _ => Curve::Linear,
    }
}

//! Parts: pieces of a surface's picture, each placed by the compositor between the stops the shell declared, by a number
//! that moves without a commit.

use std::collections::BTreeMap;

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{OutputId, Point, Rect, Size, WindowId};
use dwerg_protocol::server::{
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{self, Attach, Driver, Kind},
};
use dwerg_scene::{Color, ColorValue, Content, ContentId, Corners, Node, NodeId, ProgressId, RectValue, Value};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::{motion::rests_at, place};
use crate::{State, TimerId, surface::Laid};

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
pub(crate) enum Number {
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
    /// The progress of a number, which begins with what holds now.
    pub(crate) fn number(&mut self, number: Number) -> ProgressId {
        if let Some(progress) = self.shell.numbers.get(&number) {
            return *progress;
        }
        let progress = self.scene.add_progress(Motion::at(self.number_now(number)));
        self.shell.numbers.insert(number, progress);
        progress
    }

    fn number_now(&self, number: Number) -> f64 {
        match number {
            Number::Overview => f64::from(self.desktop.view() as u8),
            Number::Workspace(output) => {
                let layout = self.desktop.layout();
                let active = layout.active_workspace(output);
                layout.workspaces(output).position(|workspace| Some(workspace.id) == active).unwrap_or(0) as f64
            }
            Number::Hover(window) => (self.shell.hovered == Some(window)).into(),
        }
    }

    /// Takes the numbers to what holds now, at once.
    pub(super) fn take_numbers(&mut self) {
        let numbers: Vec<_> = self.shell.numbers.iter().map(|(number, progress)| (*number, *progress)).collect();
        for (number, progress) in numbers {
            let now = self.number_now(number);
            if let Some(progress) = self.scene.progress_mut(progress).filter(|progress| progress.target() != now) {
                progress.jump(now);
            }
        }
    }

    /// Forgets the number of a window that is gone.
    pub(super) fn drop_hover(&mut self, window: WindowId) {
        if let Some(progress) = self.shell.numbers.remove(&Number::Hover(window)) {
            self.scene.remove_progress(progress);
        }
    }

    /// Holds a number between two places of rest, as a finger does.
    #[cfg(feature = "test-control")]
    pub(crate) fn hold_number(&mut self, number: Number, at: f64) {
        use dwerg_protocol::server::dwerg_desktop_v1::OverviewState;

        let progress = self.number(number);
        if let Some(progress) = self.scene.progress_mut(progress) {
            progress.jump(at);
        }
        if number == Number::Overview {
            let going = if at > 1. { OverviewState::Apps } else { OverviewState::Windows };
            self.shell.desktops.iter().for_each(|desktop| desktop.overview(going));
        }
        self.redraw_all();
    }

    /// Another window's preview is pointed at, or none.
    pub(crate) fn hover(&mut self, window: Option<WindowId>) {
        let before = std::mem::replace(&mut self.shell.hovered, window);
        if before == window {
            return;
        }
        let (now, style) = (self.now(), Style::new(200, Curve::EaseOutQuad));
        for window in before.into_iter().chain(window) {
            let to = self.number_now(Number::Hover(window));
            let progress = self.shell.numbers.get(&Number::Hover(window));
            if let Some(progress) = progress.and_then(|progress| self.scene.progress_mut(*progress)) {
                progress.to(now, to, style);
            }
        }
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

    /// Lays a surface into its frame, whole or in the parts it has now.
    pub(super) fn lay_parts(&mut self, i: usize) {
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
            let holder = match part.attach {
                Attach::NotchLeft => {
                    by = Point::new(bar.notch.x - at.x, bar.notch.y - at.y);
                    None
                }
                Attach::NotchRight => {
                    by = Point::new(bar.notch.x + bar.notch.width - at.x, bar.notch.y - at.y);
                    None
                }
                Attach::NotchBottom => {
                    let place = Rect::new(bar.notch.x + bar.notch.width / 2., bar.height, 0., 0.);
                    let layer = self.desktop.layer(on, place::layer(role));
                    let holder = layer.and_then(|layer| self.scene.insert(layer, Node::new(place, Content::None)));
                    if let (Some(holder), Some(panel)) = (holder, bar.node) {
                        self.scene.restack(holder, Some(panel));
                    }
                    holder
                }
                Attach::WindowBottom | Attach::WindowCorner => {
                    let place = WindowId::new(part.target).and_then(|window| self.at_window(window, on, part.attach));
                    // One whose window is not on this output is not shown.
                    let Some(place) = place else { continue };
                    self.scene.insert(frame, Node::new(place, Content::None))
                }
                _ => None,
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
            let node = Node {
                radius: Corners::<f64>::from(0.).map(|_| along.value(|stop| stop.radius)),
                fade: (along.value(|stop| stop.fade.0), along.value(|stop| stop.fade.1)),
                opacity: along.value(|stop| stop.opacity),
                input: part.kind == Kind::Picture,
                ..Node::new(along.rect(|stop| moved(stop.rect, by)), content)
            };
            let Some(node) = self.scene.insert(holder.unwrap_or(tree), node) else { continue };
            let target = WindowId::new(part.target).filter(|_| part.kind == Kind::Preview);
            let window = target.map(|window| self.lay_window(window, node, &along)).unwrap_or_default();
            pieces.push(Piece { part: part.clone(), node, holder, window });
        }
        // Without a part to show, the picture is shown whole.
        let cut = parts.iter().any(|part| part.kind != Kind::Frame);
        let nodes = cut.then(|| pieces.iter().map(|piece| piece.node).collect());
        let s = &mut self.shell.surfaces[i];
        (s.pieces, s.laid) = (pieces, Some(own));
        self.show_pieces(&root, nodes);
        self.tell_previews();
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

    /// The pictures of a window, as large as the rectangle of a part allows.
    fn lay_window(&mut self, window: WindowId, into: NodeId, along: &Along<'_>) -> Vec<(Laid, NodeId)> {
        let Some(root) = self.xdg.surface(window).cloned() else { return Vec::new() };
        let Some(whole) = crate::surface::geometry(&root) else { return Vec::new() };
        let pictures = self.surfaces.laid(&root).0;
        let lay = |laid: Laid| {
            let rect = along.rect(|stop| {
                let (corner, scale) = centred(whole.size(), stop.rect);
                let (x, y) = (laid.rect.x - whole.x, laid.rect.y - whole.y);
                let (width, height) = (laid.rect.width * scale, laid.rect.height * scale);
                Rect::new(corner.x + x * scale, corner.y + y * scale, width, height)
            });
            let content = Content::Picture { id: laid.content, source: laid.source.into() };
            Some((laid, self.scene.insert(into, Node::new(rect, content))?))
        };
        pictures.into_iter().filter_map(lay).collect()
    }

    /// Lays the previews of a window again when it has other pictures or another size than they show.
    pub(crate) fn lay_previews(&mut self, root: &WlSurface) {
        let Some(window) = self.xdg.window(root) else { return };
        let now = self.surfaces.laid(root).0;
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            let shows = |piece: &&Piece| piece.part.kind == Kind::Preview && piece.part.target == window.raw();
            if s.pieces.iter().filter(shows).any(|piece| piece.window.iter().map(|(laid, _)| laid).ne(&now)) {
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

    /// A point of a window's preview on an output, which follows its motion.
    fn at_window(&self, window: WindowId, on: OutputId, attach: Attach) -> Option<RectValue> {
        if self.window_output(window) != Some(on) {
            return None;
        }
        let rect = &self.scene.node(self.window_node(window)?)?.rect;
        let across = if attach == Attach::WindowBottom { 0.5 } else { 1. };
        let down = if attach == Attach::WindowBottom { 1. } else { 0. };
        Some(RectValue {
            x: sum(&rect.x, &rect.width, across),
            y: sum(&rect.y, &rect.height, down),
            width: 0.0.into(),
            height: 0.0.into(),
        })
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
        let panel = self.shell.surfaces.iter().find(|s| s.role == Role::Panel && s.on == on);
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

/// `a` and a share of `b`, two numbers of one node that move together.
fn sum(a: &Value, b: &Value, share: f64) -> Value {
    let end = |value: &Value| match value {
        Value::Own(motion) => motion.target(),
        Value::Shared { stops, .. } => stops.first().map_or(0., |(_, motion)| motion.target()),
    };
    match (a, b) {
        (Value::Shared { progress, stops }, Value::Shared { stops: more, .. }) if stops.len() == more.len() => {
            let both = stops.iter().zip(more);
            let stops = both.map(|((at, a), (_, b))| (*at, Motion::at(a.target() + share * b.target())));
            Value::Shared { progress: *progress, stops: stops.collect() }
        }
        (Value::Shared { progress, stops }, b) => {
            let stops = stops.iter().map(|(at, a)| (*at, Motion::at(a.target() + share * end(b))));
            Value::Shared { progress: *progress, stops: stops.collect() }
        }
        (a, b) => (end(a) + share * end(b)).into(),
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

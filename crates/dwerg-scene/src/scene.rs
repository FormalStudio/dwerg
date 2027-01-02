use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Mul,
    rc::Rc,
};

use dwerg_anim::{Motion, Time};
use dwerg_layout::{OutputId, Point, Rect};

use crate::{
    Blur, Clip, Color, ColorValue, Content, Corners, Frame, Group, Node, Paint, ProgressId, Quad, RectValue, Shadow,
    ShadowValue, Snap, Value,
    progress::{Progress, Turned},
};

/// A node of the scene. Not used twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

/// What to show instead of a whole subtree, including copies of it.
#[derive(Clone, Copy, Debug)]
pub enum Replacement {
    /// Nothing, even where it would have been.
    Omit,
    /// Its own shape, filled with one colour.
    Cover(Color),
}

/// A second view of the same scene, without changing the nodes or their motions.
#[derive(Clone, Copy, Debug)]
pub enum Audience<'a> {
    /// The local display.
    User,
    /// What may leave the desktop.
    Others(&'a BTreeMap<NodeId, Replacement>),
}

#[derive(Debug)]
struct Entry {
    node: Node,
    parent: Option<NodeId>,
    /// The one in front comes last.
    children: Vec<NodeId>,
}

#[derive(Debug)]
struct Root {
    node: NodeId,
    size: (i32, i32),
    scale: f64,
    background: Color,
}

/// The tree of everything on all outputs. Numbers that name something that is gone are ignored.
#[derive(Debug, Default)]
pub struct Scene {
    nodes: BTreeMap<NodeId, Entry>,
    outputs: BTreeMap<OutputId, Root>,
    progress: BTreeMap<ProgressId, Progress>,
    last: u64,
}

/// What a node inherits from its parents.
#[derive(Clone)]
struct Inherited {
    /// The parent's upper left corner, in device pixels.
    origin: At<Point>,
    scale: At<f64>,
    /// Across and down, beside the scale.
    stretch: (At<f64>, At<f64>),
    opacity: f64,
    light: f64,
    clips: Vec<Clip>,
    /// What cuts off a child that is confined.
    bounds: Clip,
    group: Option<usize>,
    snap: f64,
    /// It is in a [`Content::Same`].
    again: bool,
}

/// Something now, and where its motions end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct At<T> {
    now: T,
    end: T,
}

impl Mul for At<f64> {
    type Output = Self;

    fn mul(self, by: Self) -> Self {
        Self { now: self.now * by.now, end: self.end * by.end }
    }
}

/// The quads of a node that are not its shadows.
const MATERIAL: u8 = 0;
const BORDER: u8 = 1;
const CONTENT: u8 = 2;
const HAIRLINE: u8 = 3;
/// The first of its shadows.
const SHADOW: u8 = 4;

impl Scene {
    /// Without outputs.
    pub fn new() -> Self {
        Self::default()
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// Adds an output, or changes one: its size in device pixels, its scale, and the colour behind everything.
    /// Returns its root node, whose children are what it shows.
    pub fn set_output(&mut self, output: OutputId, size: (i32, i32), scale: f64, background: Color) -> NodeId {
        let known = self.outputs.get(&output).map(|root| root.node);
        let node = known.unwrap_or_else(|| {
            let id = NodeId(self.number());
            let root = Node::new(Rect::default(), Content::None);
            self.nodes.insert(id, Entry { node: root, parent: None, children: Vec::new() });
            id
        });
        self.outputs.insert(output, Root { node, size, scale, background });
        node
    }

    /// Takes an output away with everything on it.
    pub fn remove_output(&mut self, output: OutputId) {
        if let Some(root) = self.outputs.remove(&output) {
            self.remove(root.node);
        }
    }

    /// Adds a node in front of its parent's other children of its level. Without a parent it is nowhere, which returns none.
    pub fn insert(&mut self, parent: NodeId, node: Node) -> Option<NodeId> {
        if !self.nodes.contains_key(&parent) {
            return None;
        }
        let id = NodeId(self.number());
        self.nodes.insert(id, Entry { node, parent: Some(parent), children: Vec::new() });
        self.stack(id, parent, None);
        Some(id)
    }

    /// Takes a node away with its children.
    pub fn remove(&mut self, id: NodeId) {
        self.remove_all(&[id]);
    }

    /// Takes some nodes away with their children. At once, since one at a time would look through all the others for each.
    pub fn remove_all(&mut self, ids: &[NodeId]) {
        let gone: BTreeSet<_> = ids.iter().copied().collect();
        let parents: BTreeSet<_> = gone.iter().filter_map(|id| self.nodes.get(id)?.parent).collect();
        for parent in parents {
            if let Some(parent) = self.nodes.get_mut(&parent) {
                parent.children.retain(|child| !gone.contains(child));
            }
        }
        let mut left: Vec<_> = gone.into_iter().collect();
        while let Some(entry) = left.pop().map(|id| self.nodes.remove(&id)) {
            left.extend(entry.into_iter().flat_map(|entry| entry.children));
        }
    }

    /// How many nodes and how many progresses there are.
    pub fn size(&self) -> (usize, usize) {
        (self.nodes.len(), self.progress.len())
    }

    /// Reads a node.
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id).map(|entry| &entry.node)
    }

    /// The children of a node, the one in front last.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.nodes.get(&id).map_or(&[], |entry| &entry.children)
    }

    /// Changes a node.
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(&id).map(|entry| &mut entry.node)
    }

    /// Moves a node with its children to another parent, in front of what is there. A parent that is gone changes nothing.
    pub fn reparent(&mut self, id: NodeId, parent: NodeId) {
        if !self.nodes.contains_key(&parent) {
            return;
        }
        let Some(entry) = self.nodes.get_mut(&id) else { return };
        let before = entry.parent.replace(parent);
        if let Some(before) = before.and_then(|p| self.nodes.get_mut(&p)) {
            before.children.retain(|c| *c != id);
        }
        self.stack(id, parent, None);
    }

    /// Puts a node right behind a sibling, or in front of all of them, as far as its level lets it.
    pub fn restack(&mut self, id: NodeId, behind: Option<NodeId>) {
        let Some(parent) = self.nodes.get(&id).and_then(|entry| entry.parent) else { return };
        if let Some(parent) = self.nodes.get_mut(&parent) {
            parent.children.retain(|c| *c != id);
        }
        self.stack(id, parent, behind);
    }

    /// Puts some children of a node in front of its others, in this order, as far as their levels let them. At once, since
    /// one at a time would look through all the others for each.
    pub fn restack_all(&mut self, parent: NodeId, order: &[NodeId]) {
        let hangs = |id: &NodeId| self.nodes.get(id).is_some_and(|entry| entry.parent == Some(parent));
        let front: BTreeSet<_> = order.iter().copied().filter(hangs).collect();
        let Some(entry) = self.nodes.get(&parent) else { return };
        let behind = entry.children.iter().filter(|child| !front.contains(child));
        let mut children: Vec<_> = behind.chain(order.iter().filter(|id| front.contains(id))).copied().collect();
        children.sort_by_key(|id| self.nodes.get(id).map(|entry| entry.node.level));
        if let Some(entry) = self.nodes.get_mut(&parent) {
            entry.children = children;
        }
    }

    /// Puts a node that is in no list of children into its parent's.
    fn stack(&mut self, id: NodeId, parent: NodeId, behind: Option<NodeId>) {
        let level = |id: &NodeId| self.nodes.get(id).map(|entry| entry.node.level);
        let Some(children) = self.nodes.get(&parent).map(|entry| &entry.children) else { return };
        let own = level(&id);
        let first = children.partition_point(|c| level(c) < own);
        let last = children.partition_point(|c| level(c) <= own).max(first);
        let wanted = behind.and_then(|sibling| children.iter().position(|c| *c == sibling)).unwrap_or(last);
        let at = wanted.clamp(first, last);
        if let Some(parent) = self.nodes.get_mut(&parent) {
            parent.children.insert(at, id);
        }
    }

    /// Adds a progress for [`Value::Shared`].
    pub fn add_progress(&mut self, motion: Motion) -> ProgressId {
        let id = ProgressId(self.number());
        self.progress.insert(id, Progress::new(motion));
        id
    }

    /// Reads a progress.
    pub fn progress(&self, id: ProgressId) -> Option<&Motion> {
        self.progress.get(&id).map(|progress| &progress.motion)
    }

    /// Moves a progress, and with it everything that follows it.
    pub fn progress_mut(&mut self, id: ProgressId) -> Option<&mut Motion> {
        self.progress.get_mut(&id).map(|progress| &mut progress.motion)
    }

    /// Says that a progress is about to go elsewhere, or that a finger takes it when there is no `to`. What follows it
    /// goes on from where it is with the speed it has. When whole numbers are on the way, it goes past the stops there
    /// straight to its place at `to`, instead of turning a corner at each. Until [`end_turn`](Self::end_turn).
    pub fn turn(&mut self, id: ProgressId, now: Time, to: Option<f64>) {
        if let Some(progress) = self.progress.get_mut(&id) {
            progress.turn(now, to);
        }
    }

    /// A progress is where it was going, or is put somewhere else.
    pub fn end_turn(&mut self, id: ProgressId) {
        if let Some(progress) = self.progress.get_mut(&id) {
            progress.end_turn();
        }
    }

    /// Takes a progress away. What followed it is as at 0.
    pub fn remove_progress(&mut self, id: ProgressId) {
        self.progress.remove(&id);
    }

    /// What an output shows at a moment, or none when there is no such output.
    pub fn sample(&self, output: OutputId, time: Time) -> Option<Frame> {
        self.sample_for(output, time, Audience::User)
    }

    /// The output for this audience, with replacements in stacking order before any blending.
    pub fn sample_for(&self, output: OutputId, time: Time, audience: Audience<'_>) -> Option<Frame> {
        let root = self.outputs.get(&output)?;
        let whole = Rect::new(0., 0., root.size.0.into(), root.size.1.into());
        let frame = Frame::empty(output, time, root.size, root.scale, root.background);
        Some(self.sample_at(frame, &[root.node], whole, audience))
    }

    /// The same of some of the nodes on it, the one in front last, with nothing but a colour behind them. They are where
    /// they would be as children of the output's own node.
    pub fn sample_from(&self, output: OutputId, time: Time, nodes: &[NodeId], background: Color) -> Option<Frame> {
        let root = self.outputs.get(&output)?;
        let whole = Rect::new(0., 0., root.size.0.into(), root.size.1.into());
        Some(self.sample_at(
            Frame::empty(output, time, root.size, root.scale, background),
            nodes,
            whole,
            Audience::User,
        ))
    }

    /// What an output shows, or some of the nodes on it with a colour behind them as in [`sample_from`](Self::sample_from),
    /// for another display: as large as fits there, in the middle, with black beside it.
    pub fn sample_onto(
        &self,
        output: OutputId,
        time: Time,
        nodes: Option<(&[NodeId], Color)>,
        (onto, size): (OutputId, (i32, i32)),
        audience: Audience<'_>,
    ) -> Option<Frame> {
        let root = self.outputs.get(&output)?;
        let own = [root.node];
        let (nodes, background) = nodes.unwrap_or((&own, root.background));
        let (fit, place) = fitted(root.size, size);
        let black = Color { r: 0., g: 0., b: 0., a: 1. };
        let mut frame = self.sample_at(Frame::empty(onto, time, size, root.scale * fit, black), nodes, place, audience);
        frame.quads.push(Quad {
            node: root.node,
            part: CONTENT,
            group: None,
            rect: place,
            zoom: 1.,
            radius: 0.0.into(),
            fade: (0., 0.),
            opacity: 1.,
            shade: 0.,
            clips: Vec::new(),
            region: None,
            paint: Paint::Color(background),
        });
        Some(frame)
    }

    /// Where [`sample_onto`](Self::sample_onto) has an output on a display of this size, in device pixels.
    pub fn place_onto(&self, output: OutputId, size: (i32, i32)) -> Option<Rect> {
        Some(fitted(self.outputs.get(&output)?.size, size).1)
    }

    /// Fills a frame of any size with these nodes, which are where they would be as children of an output's own node.
    pub fn sample_into(&self, frame: Frame, nodes: &[NodeId]) -> Frame {
        let whole = Rect::new(0., 0., frame.size.0.into(), frame.size.1.into());
        self.sample_at(frame, nodes, whole, Audience::User)
    }

    /// Fills a frame with these nodes, at a place in it that nothing of them leaves.
    fn sample_at(&self, mut frame: Frame, nodes: &[NodeId], place: Rect, audience: Audience<'_>) -> Frame {
        let (time, scale) = (frame.time, frame.scale);
        let turned = self.progress.iter().filter_map(|(id, progress)| Some((*id, Rc::new(progress.turned(time)?))));
        let mut sampler = Sampler {
            scene: self,
            audience,
            time,
            output: scale,
            turned: turned.collect(),
            moving: false,
            quads: Vec::new(),
            groups: Vec::new(),
        };
        let edge = Clip { rect: place, radius: 0.0.into() };
        let from = Inherited {
            origin: At { now: Point::new(place.x, place.y), end: Point::new(place.x, place.y) },
            scale: At { now: scale, end: scale },
            stretch: (At { now: 1., end: 1. }, At { now: 1., end: 1. }),
            opacity: 1.,
            light: 1.,
            clips: Vec::new(),
            bounds: edge,
            group: None,
            snap: 1.,
            again: false,
        };
        nodes.iter().for_each(|node| sampler.visit(*node, &from, None));
        let Sampler { moving, mut quads, groups, .. } = sampler;
        quads.retain(|quad| quad.is_on(frame.size));
        quads.reverse();
        let all = Rect::new(0., 0., frame.size.0.into(), frame.size.1.into());
        if place != all {
            // Whatever is whole in there needs no clip, and the pointer no more than a plane.
            quads.iter_mut().filter(|quad| !quad.is_within(place)).for_each(|quad| quad.clips.insert(0, edge));
            quads.retain(|quad| quad.is_on(frame.size));
        }
        (frame.quads, frame.groups, frame.moving) = (quads, groups, moving);
        frame
    }

    /// The frontmost node with `input` at a point of an output, in logical pixels, and the point of its picture that
    /// is drawn there. For a node without a picture, the point in its rectangle. `takes` is asked for each such node
    /// with that point, and when it says no the search goes on behind it. A shadow is found as far as its node's `reach`,
    /// at a point outside the rectangle.
    pub fn hit(
        &self,
        output: OutputId,
        time: Time,
        point: Point,
        takes: impl Fn(NodeId, Point) -> bool,
    ) -> Option<(NodeId, Point)> {
        self.hit_in(&self.sample(output, time)?, point, takes)
    }

    /// The same in a frame that was sampled of this scene.
    pub fn hit_in(
        &self,
        frame: &Frame,
        point: Point,
        takes: impl Fn(NodeId, Point) -> bool,
    ) -> Option<(NodeId, Point)> {
        let at = Point::new(point.x * frame.scale, point.y * frame.scale);
        frame.quads.iter().find_map(|quad| {
            let node = self.node(quad.node)?;
            let inside = match quad.paint {
                Paint::Hairline(..) => false,
                Paint::Shadow(_) => {
                    let (reach, rect) = (node.reach * frame.scale, quad.rect);
                    let (wide, high) = (rect.width + 2. * reach, rect.height + 2. * reach);
                    !rect.contains(at) && Rect::new(rect.x - reach, rect.y - reach, wide, high).contains(at)
                }
                _ => node.input && quad.rect.contains(at) && !is_cut_off(quad.rect, &quad.radius, at),
            };
            let inside = inside && quad.clips.iter().all(|clip| clip.rect.contains(at));
            let source = match quad.paint {
                Paint::Picture { source, .. } => source,
                _ => Rect::new(0., 0., quad.rect.width / frame.scale, quad.rect.height / frame.scale),
            };
            let x = source.x + (at.x - quad.rect.x) / quad.rect.width * source.width;
            let y = source.y + (at.y - quad.rect.y) / quad.rect.height * source.height;
            let own = Point::new(x, y);
            (inside && takes(quad.node, own)).then_some((quad.node, own))
        })
    }
}

/// Whether a point in a rectangle is outside its round corners.
fn is_cut_off(rect: Rect, radius: &Corners<f64>, at: Point) -> bool {
    let (left, top) = (at.x - rect.x, at.y - rect.y);
    let (right, bottom) = (rect.width - left, rect.height - top);
    let corners = [
        (left, top, radius.top_left),
        (right, top, radius.top_right),
        (right, bottom, radius.bottom_right),
        (left, bottom, radius.bottom_left),
    ];
    corners.into_iter().any(|(x, y, radius)| x < radius && y < radius && (radius - x).hypot(radius - y) > radius)
}

struct Sampler<'a> {
    scene: &'a Scene,
    audience: Audience<'a>,
    time: Time,
    /// The scale of the output.
    output: f64,
    /// The progresses that are not simply at their value.
    turned: BTreeMap<ProgressId, Rc<Turned>>,
    moving: bool,
    /// The one in front comes last.
    quads: Vec<Quad>,
    groups: Vec<Group>,
}

impl Sampler<'_> {
    fn motion(&mut self, motion: &Motion) -> At<f64> {
        self.moving |= !motion.is_settled(self.time);
        At { now: motion.sample(self.time).value, end: motion.target() }
    }

    fn at(&mut self, value: &Value) -> At<f64> {
        match value {
            Value::Own(motion) => self.motion(motion),
            Value::Shared { progress, stops } => self.between(*progress, stops, Self::motion),
            Value::Nested { progress, inner, stops } => {
                self.between(*progress, stops, |sampler, stops| sampler.between(*inner, stops, Self::motion))
            }
        }
    }

    fn between<T>(
        &mut self,
        progress: ProgressId,
        stops: &[(f64, T)],
        of: impl Fn(&mut Self, &T) -> At<f64>,
    ) -> At<f64> {
        let at = self.scene.progress(progress).map_or(0., |motion| self.motion(motion).now);
        let Some((from, to)) = around(stops, at) else { return At::default() };
        let Some(turned) = self.turned.get(&progress).cloned() else { return self.part_way(from, to, &of) };
        self.moving |= turned.moving;
        let end = if let Some((to, _)) = to.filter(|(_, share)| *share >= 0.5) { of(self, to) } else { of(self, from) };
        let mut now = 0.;
        for (part, place) in &turned.places {
            if let Some((from, to)) = around(stops, *place) {
                now += part * self.part_way(from, to, &of).now;
            }
        }
        At { now, ..end }
    }

    fn part_way<T>(&mut self, from: &T, to: Option<(&T, f64)>, of: &impl Fn(&mut Self, &T) -> At<f64>) -> At<f64> {
        let from = of(self, from);
        to.map_or(from, |(to, share)| {
            let to = of(self, to);
            At { now: from.now + (to.now - from.now) * share, end: if share < 0.5 { from.end } else { to.end } }
        })
    }

    fn value(&mut self, value: &Value) -> f64 {
        self.at(value).now
    }

    /// How near a value is to its end, from 0 to 1. Halfway between two stops of a progress, where a finger can hold it,
    /// there is none. It changes with the progress, so nothing jumps when the finger lets go.
    fn near(&self, value: &Value) -> f64 {
        match value {
            Value::Own(_) => 1.,
            Value::Shared { progress, stops } => self.nearest(*progress, stops).map_or(1., |(_, near)| near),
            Value::Nested { progress, inner, stops } => self
                .nearest(*progress, stops)
                .map_or(1., |(stops, near)| near * self.nearest(*inner, stops).map_or(1., |(_, near)| near)),
        }
    }

    fn nearest<'a, T>(&self, progress: ProgressId, stops: &'a [(f64, T)]) -> Option<(&'a T, f64)> {
        let at = self.scene.progress(progress).map_or(0., |motion| motion.sample(self.time).value);
        let (from, to) = around(stops, at)?;
        let (stop, near) = match to {
            None => (from, 1.),
            Some((to, share)) => (if share < 0.5 { from } else { to }, (2. * share - 1.).abs()),
        };
        Some((stop, self.turned.get(&progress).map_or(near, |turned| turned.near)))
    }

    fn rect(&mut self, rect: &RectValue) -> Rect {
        let width = self.value(&rect.width).max(0.);
        let height = self.value(&rect.height).max(0.);
        Rect::new(self.value(&rect.x), self.value(&rect.y), width, height)
    }

    fn color(&mut self, color: &ColorValue) -> Color {
        let mut part = |value: &Value| self.value(value) as f32;
        Color { r: part(&color.r), g: part(&color.g), b: part(&color.b), a: part(&color.a) }
    }

    fn shadow(&mut self, shadow: &ShadowValue, scale: f64) -> Shadow {
        let blur = self.value(&shadow.blur).max(0.) * scale;
        let spread = self.value(&shadow.spread) * scale;
        // Without blur it is a line outside the edge.
        let spread = if blur == 0. && spread > 0. { line(spread) } else { spread };
        Shadow { offset: self.value(&shadow.offset) * scale, blur, spread, color: self.color(&shadow.color) }
    }

    /// One axis of a node: where it starts in its parent and how long it is, in device pixels.
    ///
    /// The edge a motion ends at is moved to a whole pixel, and the way there with it, so nothing jumps at its end.
    fn axis(&mut self, axis: &Axis<'_>, scale: At<f64>, zoom: At<f64>, snap: (Snap, f64)) -> At<(f64, f64)> {
        let length = self.at(axis.length);
        let length = At { now: length.now.max(0.), end: length.end.max(0.) };
        let (start, move_by) = (self.at(axis.start), self.at(axis.move_by));
        let place = |start: f64, by: f64, length: f64, zoom: f64, scale: f64| {
            ((start + by + length * axis.origin * (1. - zoom)) * scale, length * zoom * scale)
        };
        let now = place(start.now, move_by.now, length.now, zoom.now, scale.now);
        let end = place(start.end, move_by.end, length.end, zoom.end, scale.end);
        let (kind, snap) = snap;
        let snap = [axis.start, axis.length, axis.move_by].iter().fold(snap, |snap, value| snap.min(self.near(value)));
        if snap == 0. {
            return At { now, end };
        }
        let (first, last, length) = (end.0.round(), (end.0 + end.1).round(), end.1.round());
        let rest = match kind {
            Snap::Off | Snap::Edges | Snap::Whole => (first, last - first),
            Snap::SizeFrom { .. } if axis.from_end => (last - length, length),
            Snap::Size | Snap::SizeFrom { .. } => (first, length),
        };
        // What rests is on the pixel exactly, not beside it by what adding and taking away leaves.
        let now = if now == end && snap == 1. {
            rest
        } else if kind == Snap::Whole {
            // Counted from where they rest, so that neighbours take each step together.
            let (left, right) = ((now.0 - end.0).round(), (now.0 + now.1 - end.0 - end.1).round());
            let whole = (rest.0 + left, (rest.1 + right - left).max(0.));
            (now.0 + (whole.0 - now.0) * snap, now.1 + (whole.1 - now.1) * snap)
        } else {
            (now.0 + (rest.0 - end.0) * snap, (now.1 + (rest.1 - end.1) * snap).max(0.))
        };
        At { now, end: rest }
    }

    /// `corner` is where it is in its parent, unless that is where it says.
    fn visit(&mut self, id: NodeId, parent: &Inherited, corner: Option<&Value>) {
        let scene = self.scene;
        let Some(entry) = scene.nodes.get(&id).filter(|entry| entry.node.visible) else { return };
        let node = &entry.node;
        let transform = &node.transform;
        let own = self.value(&node.opacity).clamp(0., 1.);
        let mut group = parent.group;
        let mut opacity = parent.opacity * own;
        if node.group && group.is_none() && opacity < 1. {
            group = Some(self.groups.len());
            self.groups.push(Group { node: id, opacity: opacity as f32 });
            opacity = 1.;
        }
        let light = parent.light * (1. - self.value(&node.shade).clamp(0., 1.));
        let zoom = self.at(&transform.scale);
        let near = [&transform.scale, &transform.stretch.0, &transform.stretch.1].map(|value| self.near(value));
        let snap = if node.snap == Snap::Off { 0. } else { near.into_iter().fold(parent.snap, f64::min) };
        let own = (self.at(&transform.stretch.0), self.at(&transform.stretch.1));
        let mut stretch = (parent.stretch.0 * own.0, parent.stretch.1 * own.1);
        let (right, bottom) =
            if let Snap::SizeFrom { right, bottom } = node.snap { (right, bottom) } else { (false, false) };
        let mut axis = |start, length, origin, move_by, from_end, before: At<f64>, own: At<f64>| {
            let axis = Axis { start, length, origin, move_by, from_end };
            self.axis(&axis, parent.scale * before, zoom * own, (node.snap, snap))
        };
        let (left, top) = (corner.unwrap_or(&node.rect.x), corner.unwrap_or(&node.rect.y));
        let x = axis(left, &node.rect.width, transform.origin.x, &transform.x, right, parent.stretch.0, own.0);
        let y = axis(top, &node.rect.height, transform.origin.y, &transform.y, bottom, parent.stretch.1, own.1);
        let origin = At {
            now: Point::new(parent.origin.now.x + x.now.0, parent.origin.now.y + y.now.0),
            end: Point::new(parent.origin.end.x + x.end.0, parent.origin.end.y + y.end.0),
        };
        let scale = parent.scale * zoom;
        if node.snap == Snap::Whole {
            // What is in it is stretched to the edges it has on the way, and not to a part of a pixel beside them.
            let fitting = |stretch: &mut At<f64>, side: At<(f64, f64)>, length: At<f64>| {
                let (now, end) = (length.now * scale.now, length.end * scale.end);
                if stretch.now != stretch.end && now > 0. && end > 0. {
                    *stretch = At { now: side.now.1 / now, end: side.end.1 / end };
                }
            };
            fitting(&mut stretch.0, x, self.at(&node.rect.width));
            fitting(&mut stretch.1, y, self.at(&node.rect.height));
        }
        let rect = Rect::new(origin.now.x, origin.now.y, x.now.1, y.now.1);
        let radius = fitting(node.radius.map(|radius| self.value(radius).max(0.) * scale.now), rect);
        let fade = (self.value(&node.fade.0) * scale.now, self.value(&node.fade.1) * scale.now);
        let size = scale.now / self.output;
        let mut before = parent.clips.clone();
        before.extend(node.confined.then_some(parent.bounds));
        let quad = |part, paint| Quad {
            node: id,
            part,
            group,
            rect,
            zoom: size,
            radius,
            fade,
            opacity: opacity as f32,
            shade: (1. - light) as f32,
            clips: before.clone(),
            region: None,
            paint,
        };
        let shown = opacity > 0. && self.groups.last().is_none_or(|g| group.is_none() || g.opacity > 0.);
        let shown = shown && rect.width > 0. && rect.height > 0.;
        if let Audience::Others(changes) = self.audience
            && let Some(instead) = changes.get(&id)
        {
            if shown && let Replacement::Cover(color) = instead {
                self.quads.push(quad(CONTENT, Paint::Color(*color)));
            }
            return;
        }
        if shown {
            for (i, shadow) in (SHADOW..=u8::MAX).zip(&node.shadows).rev() {
                let shadow = self.shadow(shadow, scale.now);
                self.quads.push(quad(i, Paint::Shadow(shadow)));
            }
            if let Some(material) = &node.material {
                let blurred = self.value(&node.blurred).clamp(0., 1.) as f32;
                let paint = match material.blur.filter(|blur| blurred > 0. && blur.radius > 0.) {
                    Some(blur) => Paint::Material { color: material.color, blur: scaled(blur, scale.now), blurred },
                    None => Paint::Color(material.color),
                };
                match &node.region {
                    None => self.quads.push(quad(MATERIAL, paint)),
                    Some(region) => {
                        let (across, down) = (scale.now * stretch.0.now, scale.now * stretch.1.now);
                        let place = |part: &Rect| {
                            let (x, y) = (rect.x + part.x * across, rect.y + part.y * down);
                            Rect::new(x, y, part.width * across, part.height * down)
                        };
                        let region: Vec<_> = region.iter().map(place).collect();
                        // No larger than it has to be, since all of it is blurred.
                        if let Some(around) = region.iter().copied().reduce(hull) {
                            let mut quad = quad(MATERIAL, paint);
                            quad.clips.push(Clip { rect, radius });
                            (quad.rect, quad.radius, quad.region) = (around, 0.0.into(), Some(region));
                            self.quads.push(quad);
                        }
                    }
                }
                if let Some((color, width)) = material.border {
                    self.quads.push(quad(BORDER, Paint::Hairline(color, line(width * scale.now))));
                }
            }
            let paint = match &node.content {
                Content::None | Content::Same(_) => None,
                Content::Color(color) => Some(Paint::Color(self.color(color))),
                Content::Picture { id, source } => Some(Paint::Picture { id: *id, source: self.rect(source) }),
                Content::Wallpaper { id, source, blur, blurred } => Some(Paint::Wallpaper {
                    id: *id,
                    source: *source,
                    // Not the node's scale, or a zoom would need another copy in each frame.
                    blur: scaled(*blur, self.output),
                    blurred: self.value(blurred).clamp(0., 1.) as f32,
                }),
            };
            self.quads.extend(paint.map(|paint| quad(CONTENT, paint)));
        }
        let [left, top, right, bottom] = node.beyond.map(|by| by * scale.now);
        let ends = Rect::new(rect.x - left, rect.y - top, rect.width + left + right, rect.height + top + bottom);
        let (mut clips, bounds) = (before.clone(), Clip { rect: ends, radius });
        if node.clip {
            clips.push(bounds);
        }
        let mut inherited =
            Inherited { origin, scale, stretch, opacity, light, clips, bounds, group, snap, again: parent.again };
        for child in &entry.children {
            self.visit(*child, &inherited, None);
        }
        if let Content::Same(other) = node.content
            && !std::mem::replace(&mut inherited.again, true)
        {
            self.visit(other, &inherited, Some(&0.0.into()));
        }
        if let Some((color, width)) = node.hairline.filter(|_| shown) {
            self.quads.push(quad(HAIRLINE, Paint::Hairline(color, line(width * scale.now))));
        }
    }
}

/// How much larger an output is on a display of another size, which it fits into, and where.
fn fitted(own: (i32, i32), size: (i32, i32)) -> (f64, Rect) {
    let [width, height, to_width, to_height] = [own.0, own.1, size.0, size.1].map(f64::from);
    let fit = (to_width / width).min(to_height / height);
    let [across, down] = [width * fit, height * fit].map(f64::round);
    (fit, Rect::new(((to_width - across) / 2.).floor(), ((to_height - down) / 2.).floor(), across, down))
}

/// The rectangle around two.
fn hull(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
    Rect::new(x, y, right - x, bottom - y)
}

struct Axis<'a> {
    start: &'a Value,
    length: &'a Value,
    /// Of the transform, from 0 to 1.
    origin: f64,
    move_by: &'a Value,
    /// Whether the edge at its end is the one that [`Snap::SizeFrom`] keeps.
    from_end: bool,
}

/// The value of the stop a progress is at or has passed, or of the first one. Between two of them also that of the next
/// one, and how much of the way there it has gone.
fn around<T>(stops: &[(f64, T)], at: f64) -> Option<(&T, Option<(&T, f64)>)> {
    let next = stops.partition_point(|(position, _)| *position <= at);
    let from = stops.get(next.saturating_sub(1))?;
    let to = stops.get(next).filter(|_| next > 0 && at > from.0);
    Some((&from.1, to.map(|to| (&to.1, (at - from.0) / (to.0 - from.0)))))
}

pub(crate) fn scaled(blur: Blur, scale: f64) -> Blur {
    Blur { radius: blur.radius * scale, ..blur }
}

/// The width of a line in device pixels, as GTK draws a border: whole pixels, rounded down, but never none.
fn line(width: f64) -> f64 {
    // 3 times a third is a little less than 1.
    if width >= 1. - 1e-9 { (width + 1e-9).floor() } else { width }
}

/// Radii that fit into the rectangle, all made smaller by the same factor, as CSS has it.
fn fitting(radius: Corners<f64>, rect: Rect) -> Corners<f64> {
    let Corners { top_left, top_right, bottom_right, bottom_left } = radius;
    let sides = [
        (rect.width, top_left + top_right),
        (rect.width, bottom_left + bottom_right),
        (rect.height, top_left + bottom_left),
        (rect.height, top_right + bottom_right),
    ];
    let share = sides.iter().filter(|(_, sum)| *sum > 0.).map(|(side, sum)| side / sum).fold(1., f64::min);
    radius.map(|radius| radius * share)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentId, Level, Transform};
    use dwerg_anim::{Curve, Spring, Style};
    use std::time::Duration;

    fn scene() -> (Scene, OutputId, NodeId) {
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, (200, 100), 2., Color::default());
        (scene, output, root)
    }

    #[test]
    fn a_shared_progress_takes_every_follower_along() {
        let (mut scene, output, root) = scene();
        let progress = scene.add_progress(Motion::at(0.5));
        let stops = [(0., Rect::new(0., 0., 10., 10.)), (1., Rect::new(20., 0., 30., 10.))];
        let content = Content::Color(Color::from_argb(0xffff0000).into());
        scene.insert(root, Node::new(RectValue::shared(progress, &stops), content));
        let rect = |scene: &Scene| scene.sample(output, Time::ZERO).unwrap().quads[0].rect;
        assert_eq!(rect(&scene), Rect::new(20., 0., 40., 20.));
        scene.progress_mut(progress).unwrap().jump(3.);
        assert_eq!(rect(&scene), Rect::new(40., 0., 60., 20.));
    }

    #[test]
    fn nodes_of_two_parents_go_at_once_with_their_children_and_the_others_keep_their_order() {
        let (mut scene, _, root) = scene();
        let add = |scene: &mut Scene, parent| {
            scene.insert(parent, Node::new(Rect::default(), Content::Color(Color::default().into()))).unwrap()
        };
        let [first, second, third] = [(); 3].map(|()| add(&mut scene, root));
        let [inner, other] = [(); 2].map(|()| add(&mut scene, first));
        let deep = add(&mut scene, inner);
        let below = add(&mut scene, second);
        // One is below another that goes too, and one is gone already.
        scene.remove_all(&[inner, second, below, second]);
        scene.remove_all(&[inner]);
        assert_eq!((scene.children(root), scene.children(first)), (&[first, third][..], &[other][..]));
        assert!([inner, second, deep, below].iter().all(|gone| scene.node(*gone).is_none()));
    }

    #[test]
    fn what_goes_onto_another_display_fits_and_nothing_leaves_its_place() {
        let (mut scene, output, root) = scene();
        let red = || Content::Color(Color::from_argb(0xffff_0000).into());
        // One is whole on it, one hangs over its edge, and one is below it.
        let whole = scene.insert(root, Node::new(Rect::new(10., 10., 20., 20.), red())).unwrap();
        let over = scene.insert(root, Node::new(Rect::new(90., 10., 20., 20.), red())).unwrap();
        scene.insert(root, Node::new(Rect::new(0., 50., 20., 20.), red()));
        let onto = OutputId::new(2).unwrap();
        // 200 by 100 pixels at a scale of 2 go onto 100 by 100.
        let frame = scene.sample_onto(output, Time::ZERO, None, (onto, (100, 100)), Audience::User).unwrap();
        assert_eq!((frame.output, frame.size, frame.scale), (onto, (100, 100), 1.));
        let place = Rect::new(0., 25., 100., 50.);
        let quads: Vec<_> = frame.quads.iter().map(|quad| (quad.node, quad.rect, quad.clips.len())).collect();
        let expected =
            [(over, Rect::new(90., 35., 20., 20.), 1), (whole, Rect::new(10., 35., 20., 20.), 0), (root, place, 0)];
        assert_eq!(quads, expected);
        assert_eq!(frame.quads[0].clips[0].rect, place);
        // One of the same size is the same picture.
        let own = scene.sample(output, Time::ZERO).unwrap();
        let mut same = scene.sample_onto(output, Time::ZERO, None, (output, own.size), Audience::User).unwrap();
        same.quads.pop();
        assert_eq!((same.quads, same.scale), (own.quads, own.scale));
    }

    /// Something whose place goes by 30 with each step of a switch on the desktop and by 10 in the overview. The first
    /// progress is that of the overview.
    fn nested() -> (Scene, OutputId, NodeId, [ProgressId; 2]) {
        let (mut scene, output, root) = scene();
        let [progress, inner] = [0., 0.].map(|at| scene.add_progress(Motion::at(at)));
        let row = |step: f64| vec![(0., Motion::at(50.3)), (1., Motion::at(50.3 - step))];
        let mut node = Node::new(Rect::new(0., 0., 10., 10.), Content::Color(Color::from_argb(0xffff_0000).into()));
        node.rect.x = Value::Nested { progress, inner, stops: vec![(0., row(30.)), (1., row(10.))] };
        let node = scene.insert(root, node).unwrap();
        (scene, output, node, [progress, inner])
    }

    fn ms(ms: u64) -> Time {
        Time::ZERO + Duration::from_millis(ms)
    }

    #[test]
    fn neighbours_that_move_meet_on_a_pixel_at_every_moment_however_often_they_turn() {
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, (3000, 100), 1.5, Color::default());
        // Three beside each other, whose edges are between pixels at this scale and stay on the output.
        let edges = [401., 734., 1102., 1435.];
        let content = || Content::Color(Color::from_argb(0xffff_0000).into());
        let nodes = [0, 1, 2].map(|i| {
            let rect = Rect::new(edges[i], 0., edges[i + 1] - edges[i], 100.);
            scene.insert(root, Node { snap: Snap::Whole, ..Node::new(rect, content()) }).unwrap()
        });
        let mut now = ms(0);
        for (turn, to) in [-333., 401., -57., 0.].into_iter().enumerate() {
            for node in nodes {
                let Value::Own(by) = &mut scene.node_mut(node).unwrap().transform.x else { unreachable!() };
                by.pull(now, to, Spring::MOVE);
            }
            let rest = nodes.map(|node| rect_of(&scene, output, node, now + Duration::from_secs(9)).width);
            for step in 1..=20 {
                let at = now + Duration::from_micros(3_170 * step + 7 * turn as u64);
                let [a, b, c] = nodes.map(|node| rect_of(&scene, output, node, at));
                assert_eq!((a.x + a.width, b.x + b.width), (b.x, c.x), "{to} {step}");
                assert_eq!([a, b, c].map(|rect| rect.x.fract()), [0.; 3]);
                // No picture is drawn in another size than at rest.
                assert_eq!([a, b, c].map(|rect| rect.width), rest);
            }
            now = now + Duration::from_micros(3_170 * 20 + 7 * turn as u64);
        }
    }

    #[test]
    fn one_that_is_confined_ends_at_its_parent_and_one_beside_it_does_not() {
        let (mut scene, output, root) = scene();
        let parent = scene.insert(root, Node::new(Rect::new(10., 10., 20., 20.), Content::None)).unwrap();
        let red = || Content::Color(Color::from_argb(0xffff_0000).into());
        let inside = Node { confined: true, ..Node::new(Rect::new(-5., 0., 10., 10.), red()) };
        let inside = scene.insert(parent, inside).unwrap();
        let child = scene.insert(inside, Node::new(Rect::new(0., 0., 5., 5.), red())).unwrap();
        let beside = scene.insert(parent, Node::new(Rect::new(-5., 0., 10., 10.), red())).unwrap();
        let clips = |scene: &Scene, node| {
            let frame = scene.sample(output, Time::ZERO).unwrap();
            frame.quads.iter().find(|quad| quad.node == node).map(|quad| quad.clips.clone())
        };
        let ends = Clip { rect: Rect::new(20., 20., 40., 40.), radius: 0.0.into() };
        assert_eq!((clips(&scene, inside), clips(&scene, beside)), (Some(vec![ends]), Some(vec![])));
        assert_eq!(clips(&scene, child), None, "all of it is outside");
    }

    #[test]
    fn what_goes_beyond_a_node_is_cut_off_where_it_ends_there() {
        let (mut scene, output, root) = scene();
        let red = || Content::Color(Color::from_argb(0xffff_0000).into());
        let parent = Node { clip: true, beyond: [0., 0.5, 1., 0.], ..Node::new(Rect::new(10., 10., 20., 20.), red()) };
        let parent = scene.insert(root, parent).unwrap();
        let child = scene.insert(parent, Node::new(Rect::new(0., -5., 30., 30.), red())).unwrap();
        let ends = Clip { rect: Rect::new(20., 19., 42., 41.), radius: 0.0.into() };
        let frame = scene.sample(output, Time::ZERO).unwrap();
        assert_eq!(frame.quads.iter().find(|quad| quad.node == child).unwrap().clips, [ends]);
        assert_eq!(rect_of(&scene, output, parent, Time::ZERO), Rect::new(20., 20., 40., 40.), "it stays where it is");
    }

    #[test]
    fn a_window_across_two_outputs_is_the_same_on_both_and_takes_input_there() {
        let (mut scene, output, root) = scene();
        let other = OutputId::new(2).unwrap();
        let beside = scene.set_output(other, (100, 100), 1., Color::default());
        let red = || Content::Color(Color::from_argb(0xffff_0000).into());
        let window = scene.insert(root, Node::new(Rect::new(80., 10., 40., 20.), Content::None)).unwrap();
        let part = Node { input: true, ..Node::new(Rect::new(5., 5., 30., 10.), red()) };
        let part = scene.insert(window, part).unwrap();
        let here = Node::new(Rect::new(-20., 10., 40., 20.), Content::Same(window));
        let here = scene.insert(beside, here).unwrap();
        assert_eq!(rect_of(&scene, output, part, Time::ZERO), Rect::new(170., 30., 60., 20.));
        assert_eq!(rect_of(&scene, other, part, Time::ZERO), Rect::new(-15., 15., 30., 10.));
        let hit = scene.hit(other, Time::ZERO, Point::new(10., 20.), |_, _| true);
        assert_eq!(hit, Some((part, Point::new(25., 5.))));
        // One in itself ends.
        scene.node_mut(part).unwrap().content = Content::Same(here);
        assert!(scene.sample(other, Time::ZERO).unwrap().quads.is_empty());
    }

    #[test]
    fn a_place_follows_two_progresses_at_once_and_rests_on_pixels() {
        let (mut scene, output, node, progress) = nested();
        let mut x = |at: [f64; 2]| {
            progress.iter().zip(at).for_each(|(id, at)| scene.progress_mut(*id).unwrap().jump(at));
            rect_of(&scene, output, node, Time::ZERO).x
        };
        assert_eq!([x([0., 0.]), x([1., 0.]), x([0., 1.]), x([1., 1.])], [101., 101., 41., 81.]);
        assert!((x([0.5, 0.5]) - 80.6).abs() < 1e-9);
        // It leaves the whole pixels bit by bit, whichever of the two moves.
        for step in 0..1000 {
            let at = |step: i32| f64::from(step) / 1000.;
            for (a, b) in [
                ([at(step), 1.], [at(step + 1), 1.]),
                ([1., at(step)], [1., at(step + 1)]),
                ([at(step), at(step)], [at(step + 1), at(step + 1)]),
            ] {
                let (a, b) = (x(a), x(b));
                assert!((a - b).abs() < 0.08, "{step}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_place_of_two_progresses_rests_when_both_do() {
        for (first, second) in [(100, 200), (200, 100)] {
            let (mut scene, output, _, progress) = nested();
            for (id, takes) in progress.iter().zip([first, second]) {
                scene.progress_mut(*id).unwrap().to(ms(0), 1., Style::new(takes, Curve::EaseOutQuad));
            }
            let moving = |at| scene.sample(output, ms(at)).unwrap().moving;
            assert!(moving(1) && moving(101) && moving(199) && !moving(200));
        }
    }

    #[test]
    fn a_stop_that_is_not_seen_costs_no_frame() {
        let (mut scene, output, node, [overview, _]) = nested();
        let Value::Nested { stops, .. } = &mut scene.node_mut(node).unwrap().rect.x else { unreachable!() };
        stops[1].1[0].1.to(ms(0), 90., Style::new(100, Curve::EaseOutQuad));
        assert!(!scene.sample(output, ms(50)).unwrap().moving);
        assert_eq!(rect_of(&scene, output, node, ms(50)).x, 101.);
        scene.progress_mut(overview).unwrap().jump(0.01);
        assert!(scene.sample(output, ms(50)).unwrap().moving);
    }

    #[test]
    fn a_place_of_two_progresses_turns_round_without_a_jump() {
        let (mut scene, output, node, progress) = nested();
        let to = |scene: &mut Scene, now, to: f64| {
            for (id, takes) in progress.iter().zip([250, 200]) {
                scene.progress_mut(*id).unwrap().to(now, to, Style::new(takes, Curve::EaseOutQuad));
            }
        };
        to(&mut scene, ms(0), 1.);
        // Places a tenth of a millisecond apart around the turn, from both motions.
        let x = |scene: &Scene, micros: i64| {
            let at = Time::ZERO + Duration::from_micros(80_000_u64.saturating_add_signed(micros));
            rect_of(scene, output, node, at).x
        };
        let before = [-200, -100, 0].map(|at| x(&scene, at));
        to(&mut scene, ms(80), 0.);
        let after = [0, 100, 200].map(|at| x(&scene, at));
        assert!((before[2] - after[0]).abs() < 1e-9, "{before:?} {after:?}");
        let speeds = [before[2] - before[1], after[1] - after[0]];
        assert!((speeds[0] - speeds[1]).abs() < 0.02 * speeds[0].abs(), "{before:?} {after:?}");
        assert!(speeds[0].abs() > 0.001, "{before:?}");
    }

    /// The progress of an overview with three stops, and something that goes to the left on the way to the second and to
    /// the right on the way to the third. It is where it is at a number of microseconds, before and after a turn.
    #[test]
    fn a_way_past_a_stop_and_every_turn_on_it_are_without_a_corner() {
        let (mut scene, output, root) = scene();
        let progress = scene.add_progress(Motion::at(0.));
        let stops = [(0., 40.), (1., 10.), (2., 70.)].map(|(at, x)| (at, Rect::new(x, 0., 10., 10.)));
        let content = Content::Color(Color::default().into());
        let node =
            scene.insert(root, Node { snap: Snap::Off, ..Node::new(RectValue::shared(progress, &stops), content) });
        let node = node.unwrap();
        let style = Style::new(250, Curve::EaseOutSine);
        let send = |scene: &mut Scene, now, to| {
            scene.turn(progress, now, Some(to));
            scene.progress_mut(progress).unwrap().to(now, to, style);
        };
        let mut worst = 0_f64;
        let mut last = [0.; 2];
        for step in 0..12_000_u64 {
            let now = Time::ZERO + Duration::from_micros(step * 100);
            match step {
                0 => send(&mut scene, now, 1.),
                // On to the third before it is at the second, back, and to the first.
                1000 => send(&mut scene, now, 2.),
                2100 => send(&mut scene, now, 1.),
                2300 => send(&mut scene, now, 0.),
                2900 => send(&mut scene, now, 2.),
                _ => {}
            }
            let x = rect_of(&scene, output, node, now).x;
            // It starts at its full speed, by its curve.
            if step > 2 {
                worst = worst.max((x - 2. * last[1] + last[0]).abs());
            }
            last = [last[1], x];
        }
        assert_eq!(last[1], 140.);
        // Its spring does 0.0036 at the most. Along the stops, the corner at the second one is 0.2.
        assert!(worst < 0.005, "{worst}");
    }

    #[test]
    fn a_point_on_a_moved_part_is_the_point_of_its_picture() {
        let (mut scene, output, root) = scene();
        let source = Rect::new(100., 50., 20., 10.);
        let content = Content::Picture { id: ContentId(1), source: source.into() };
        let part = Node { input: true, ..Node::new(Rect::new(30., 10., 40., 20.), content) };
        let id = scene.insert(root, part).unwrap();
        let hit = |scene: &Scene, x, y| scene.hit(output, Time::ZERO, Point::new(x, y), |_, _| true);
        assert_eq!(hit(&scene, 50., 20.), Some((id, Point::new(110., 55.))));
        assert_eq!(hit(&scene, 5., 5.), None);
        scene.node_mut(id).unwrap().radius = 10.0.into();
        assert_eq!([(31., 11.), (69., 29.)].map(|(x, y)| hit(&scene, x, y)), [None; 2], "outside its round corners");
        assert!(hit(&scene, 31., 20.).is_some());
    }

    #[test]
    fn a_shadow_is_found_as_far_around_its_node_as_that_reaches() {
        let (mut scene, output, root) = scene();
        let shadow = Shadow { offset: 0., blur: 30., spread: 0., color: Color::default() };
        let node = Node { shadows: vec![shadow.into()], ..Node::new(Rect::new(40., 40., 20., 20.), Content::None) };
        let id = scene.insert(root, node).unwrap();
        let hit = |scene: &Scene, x| scene.hit(output, Time::ZERO, Point::new(x, 50.), |_, _| true);
        assert_eq!(hit(&scene, 39.), None);
        scene.node_mut(id).unwrap().reach = 10.;
        assert_eq!(hit(&scene, 31.), Some((id, Point::new(-9., 10.))));
        assert_eq!(hit(&scene, 69.), Some((id, Point::new(29., 10.))));
        assert_eq!([29., 50., 71.].map(|x| hit(&scene, x)), [None; 3]);
    }

    #[test]
    fn a_window_is_stretched_with_all_that_is_in_it_and_its_corners_are_not() {
        let (mut scene, output, root) = scene();
        let color = Content::Color(Color::from_argb(0xffff_0000).into());
        let mut window = Node { radius: 4.0.into(), ..Node::new(Rect::new(10., 10., 20., 20.), color.clone()) };
        window.transform =
            Transform { stretch: (1.5.into(), 0.5.into()), origin: Point::default(), ..window.transform };
        let window = scene.insert(root, window).unwrap();
        let part = scene.insert(window, Node { input: true, ..Node::new(Rect::new(4., 4., 8., 8.), color) }).unwrap();
        assert_eq!(rect_of(&scene, output, window, Time::ZERO), Rect::new(20., 20., 60., 20.));
        assert_eq!(rect_of(&scene, output, part, Time::ZERO), Rect::new(32., 24., 24., 8.));
        let quads = scene.sample(output, Time::ZERO).unwrap().quads;
        assert_eq!(quads.iter().find(|quad| quad.node == window).unwrap().radius, 8.0.into());
        assert_eq!(scene.hit(output, Time::ZERO, Point::new(16., 12.), |_, _| true).unwrap().0, part);
    }

    /// Two neighbours of which one grows as the other shrinks, each with an old picture stretched in it.
    #[test]
    fn pictures_that_are_stretched_on_the_way_end_at_the_edges_of_their_windows() {
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, (1000, 500), 1.25, Color::default());
        let goes = |from: f64, to: f64| {
            let mut motion = Motion::at(from);
            motion.pull(Time::ZERO, to, dwerg_anim::Spring::MOVE);
            Value::Own(motion)
        };
        let color = || Content::Color(Color::from_argb(0xffff_0000).into());
        let windows = [(goes(0., 0.), 301., 1., 503. / 301.), (goes(301., 503.), 297., 1., 95. / 297.)].map(
            |(x, width, from, to)| {
                let mut window = Node { snap: Snap::Whole, ..Node::new(Rect::new(0., 0., width, 80.), color()) };
                window.rect.x = x;
                window.transform.origin = Point::default();
                window.transform.stretch.0 = goes(from, to);
                let window = scene.insert(root, window).unwrap();
                (window, scene.insert(window, Node::new(Rect::new(0., 0., width, 80.), color())).unwrap())
            },
        );
        for ms in 0..450 {
            let time = Time::ZERO + Duration::from_millis(ms);
            let [first, second] = windows.map(|(window, picture)| {
                let (window, picture) = (rect_of(&scene, output, window, time), rect_of(&scene, output, picture, time));
                let apart = (window.x - picture.x).abs() + (window.width - picture.width).abs();
                assert!(apart < 1e-6, "at {ms} ms {window:?} {picture:?}");
                assert_eq!((window.x.fract(), window.width.fract()), (0., 0.), "at {ms} ms");
                window
            });
            assert_eq!(first.x + first.width, second.x, "at {ms} ms");
        }
    }

    #[test]
    fn a_point_a_node_refuses_goes_to_the_one_behind() {
        let (mut scene, output, root) = scene();
        let input = |rect| Node { input: true, ..Node::new(rect, Content::Color(Color::default().into())) };
        let behind = scene.insert(root, input(Rect::new(10., 10., 60., 30.))).unwrap();
        let front = scene.insert(root, input(Rect::new(20., 15., 40., 20.))).unwrap();
        let hit = |x, y| scene.hit(output, Time::ZERO, Point::new(x, y), |id, at| id != front || at.x >= 10.);
        assert_eq!(hit(35., 20.), Some((front, Point::new(15., 5.))));
        assert_eq!(hit(25., 20.), Some((behind, Point::new(15., 10.))));
    }

    #[test]
    fn each_corner_keeps_its_own_radius_on_the_way_to_the_screen() {
        let (mut scene, output, root) = scene();
        let radius = Corners { bottom_left: 12.0.into(), bottom_right: 6.0.into(), ..Corners::from(0.) };
        let window = Node { radius, clip: true, ..Node::new(Rect::new(0., 0., 40., 40.), Content::None) };
        let window = scene.insert(root, window).unwrap();
        let content = Content::Color(Color::from_argb(0xffff0000).into());
        scene.insert(window, Node::new(Rect::new(0., 0., 40., 40.), content));
        let clip = scene.sample(output, Time::ZERO).unwrap().quads[0].clips[0];
        assert_eq!(clip.radius, Corners { bottom_left: 24., bottom_right: 12., ..Corners::from(0.) });
    }

    #[test]
    fn removing_a_node_takes_its_children() {
        let (mut scene, output, root) = scene();
        let content = || Content::Color(Color::from_argb(0xff00ff00).into());
        let group = scene.insert(root, Node::new(Rect::new(0., 0., 10., 10.), content())).unwrap();
        scene.insert(group, Node::new(Rect::new(0., 0., 5., 5.), content()));
        assert_eq!(scene.sample(output, Time::ZERO).unwrap().quads.len(), 2);
        scene.remove(group);
        assert!(scene.sample(output, Time::ZERO).unwrap().quads.is_empty());
    }

    /// A window of 101 by 51 at 10.3 on an output of scale 1.5, and a picture of its size in it.
    fn at_rest() -> (Scene, OutputId, NodeId, NodeId) {
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, (300, 200), 1.5, Color::default());
        let content = || Content::Color(Color::from_argb(0xff00_ff00).into());
        let window = scene.insert(root, Node::new(Rect::new(10.3, 20.7, 101., 51.), content())).unwrap();
        let child = scene.insert(window, Node::new(Rect::new(0., 0., 101., 51.), content())).unwrap();
        (scene, output, window, child)
    }

    fn rect_of(scene: &Scene, output: OutputId, node: NodeId, time: Time) -> Rect {
        let frame = scene.sample(output, time).unwrap();
        frame.quads.iter().find(|quad| quad.node == node).unwrap().rect
    }

    #[test]
    fn what_rests_is_on_whole_pixels_with_its_children() {
        let (mut scene, output, window, child) = at_rest();
        let rest = rect_of(&scene, output, window, Time::ZERO);
        assert_eq!(rest, Rect::new(15., 31., 152., 77.));
        assert_eq!(rect_of(&scene, output, child, Time::ZERO).x, 15.);
        // A child keeps its place and size in a window that is somewhere else.
        let size = rect_of(&scene, output, child, Time::ZERO).size();
        for by in 0..30 {
            scene.node_mut(window).unwrap().rect.x = (10. + f64::from(by) / 10.).into();
            let (window, child) =
                (rect_of(&scene, output, window, Time::ZERO), rect_of(&scene, output, child, Time::ZERO));
            assert_eq!((child.x, child.size()), (window.x, size));
        }
        scene.node_mut(window).unwrap().snap = Snap::Off;
        assert!(rect_of(&scene, output, child, Time::ZERO).y.fract() > 0.01);
    }

    /// A picture in a window that is a pixel wider or narrower than it is drawn with a filter, and shimmers in a drag.
    #[test]
    fn a_window_that_touches_nothing_has_one_size_wherever_it_is() {
        let (mut scene, output, window, child) = at_rest();
        scene.node_mut(window).unwrap().snap = Snap::Size;
        let size = rect_of(&scene, output, window, Time::ZERO).size();
        for by in 0..30 {
            let node = scene.node_mut(window).unwrap();
            (node.rect.x, node.rect.y) = ((10. + f64::from(by) / 10.).into(), (20. + f64::from(by) / 7.).into());
            assert_eq!(rect_of(&scene, output, window, Time::ZERO).size(), size, "{by}");
            assert_eq!(rect_of(&scene, output, child, Time::ZERO), rect_of(&scene, output, window, Time::ZERO));
        }
    }

    #[test]
    fn a_window_whose_left_border_is_pulled_keeps_its_right_edge_and_the_size_of_its_picture() {
        for scale in [1., 1.25, 1.5] {
            let mut scene = Scene::new();
            let output = OutputId::new(1).unwrap();
            let root = scene.set_output(output, (1500, 1000), scale, Color::default());
            let snap = Snap::SizeFrom { right: true, bottom: false };
            let content = Content::Color(Color::from_argb(0xff00_ff00).into());
            let window = Node { snap, ..Node::new(Rect::default(), content) };
            let window = scene.insert(root, window).unwrap();
            for left in 0..40 {
                let left = 100. + f64::from(left);
                scene.node_mut(window).unwrap().rect = Rect::new(left, 0., 701. - left, 50.).into();
                let rect = rect_of(&scene, output, window, Time::ZERO);
                assert_eq!(
                    (rect.x + rect.width, rect.width),
                    ((701. * scale).round(), ((701. - left) * scale).round())
                );
            }
        }
    }

    #[test]
    fn a_progress_under_a_finger_is_not_moved_to_whole_pixels() {
        let (mut scene, output, root) = scene();
        let progress = scene.add_progress(Motion::at(0.));
        let stops = [(0., Rect::new(0., 0., 40., 40.)), (1., Rect::new(7., 0., 40., 40.))];
        let content = Content::Color(Color::from_argb(0xffff_0000).into());
        let node = scene.insert(root, Node::new(RectValue::shared(progress, &stops), content)).unwrap();
        scene.progress_mut(progress).unwrap().jump(0.31);
        assert!((rect_of(&scene, output, node, Time::ZERO).x - 4.34).abs() < 1e-9);
        scene.progress_mut(progress).unwrap().jump(1.);
        assert_eq!(rect_of(&scene, output, node, Time::ZERO).x, 14.);
    }

    #[test]
    fn nothing_jumps_when_a_motion_or_a_finger_ends() {
        let (mut scene, output, window, _) = at_rest();
        let Value::Own(x) = &mut scene.node_mut(window).unwrap().rect.x else { unreachable!() };
        x.to(Time::ZERO, 33.37, Style::new(200, Curve::default()));
        let ms = |ms| Time::ZERO + Duration::from_millis(ms);
        let mut before = rect_of(&scene, output, window, ms(1)).x;
        for at in 2..=220 {
            let now = rect_of(&scene, output, window, ms(at)).x;
            assert!((now - before).abs() < 0.8, "at {at} ms from {before} to {now}");
            before = now;
        }
        assert_eq!(before, 50.);
        assert!(scene.sample(output, ms(199)).unwrap().moving && !scene.sample(output, ms(200)).unwrap().moving);

        // Held still between two stops and let go there.
        let progress = scene.add_progress(Motion::at(0.));
        let stops = [(0., Rect::new(10.3, 20.7, 101., 51.)), (1., Rect::new(57.4, 20.7, 90.2, 51.))];
        scene.node_mut(window).unwrap().rect = RectValue::shared(progress, &stops);
        for held in 0..=20 {
            scene.progress_mut(progress).unwrap().jump(f64::from(held) / 20.);
            let mut before = rect_of(&scene, output, window, ms(0));
            scene.progress_mut(progress).unwrap().pull(ms(0), 1.5, Spring::MOVE);
            for at in 1..=500 {
                let now = rect_of(&scene, output, window, ms(at));
                let (left, right) = (now.x - before.x, now.x + now.width - before.x - before.width);
                assert!(left > -0.1 && right > -0.1, "held at {held}, {at} ms: from {before:?} to {now:?}");
                assert!(left < 2. && right < 2., "held at {held}, {at} ms: from {before:?} to {now:?}");
                before = now;
            }
            assert_eq!((before.x, before.x + before.width), (86., 221.));
        }
    }

    #[test]
    fn what_is_nowhere_on_the_output_is_not_in_its_frame() {
        let (mut scene, output, root) = scene();
        let content = || Content::Color(Color::from_argb(0xffff_0000).into());
        // The output is 100 by 50 logical pixels.
        let window = scene.insert(root, Node::new(Rect::new(2500., 10., 40., 20.), content())).unwrap();
        let frame = |scene: &Scene, ms| scene.sample(output, Time::ZERO + Duration::from_millis(ms)).unwrap();
        assert!(frame(&scene, 0).quads.is_empty() && !frame(&scene, 0).moving);

        // A motion of 24 pixels in 100 ms brings it in: 14 of them go by before its edge is on the output.
        let node = scene.node_mut(window).unwrap();
        node.rect.x = 114.0.into();
        let Value::Own(x) = &mut node.rect.x else { unreachable!() };
        x.to(Time::ZERO, 90., Style::new(96, Curve::Linear));
        for ms in 0..=96 {
            let frame = frame(&scene, ms);
            assert_eq!(frame.quads.len(), usize::from(ms > 56), "at {ms} ms");
            assert_eq!(frame.moving, ms < 96, "at {ms} ms");
        }

        // Its shadow reaches 5 + 1.5 times 10 pixels, and 4 more down.
        let shadow = Shadow { offset: 4., blur: 10., spread: 5., color: Color::from_argb(0xff00_0000) };
        scene.node_mut(window).unwrap().shadows = vec![shadow.into()];
        for (x, y, quads) in [
            (119., 10., 1),
            (121., 10., 0),
            (10., 65., 1),
            (10., 67., 0),
            (10., -43., 1),
            (10., -45., 0),
            (-59., 10., 1),
        ] {
            scene.node_mut(window).unwrap().rect = Rect::new(x, y, 40., 20.).into();
            assert_eq!(frame(&scene, 1000).quads.len(), quads, "at {x},{y}");
        }

        // On the output, but not inside what clips it.
        let list = Node { clip: true, ..Node::new(Rect::new(0., 0., 30., 30.), Content::None) };
        let list = scene.insert(root, list).unwrap();
        let row = scene.insert(list, Node::new(Rect::new(0., 40., 30., 10.), content())).unwrap();
        assert!(frame(&scene, 1000).quads.iter().all(|quad| quad.node != row));
        scene.node_mut(row).unwrap().rect.y = 29.5.into();
        assert!(frame(&scene, 1000).quads.iter().any(|quad| quad.node == row));
    }

    #[test]
    fn a_node_stays_in_front_of_the_levels_below_its_own() {
        let (mut scene, output, root) = scene();
        let node =
            |level| Node { level, ..Node::new(Rect::new(0., 0., 9., 9.), Content::Color(Color::default().into())) };
        let above = scene.insert(root, node(Level::Above)).unwrap();
        let first = scene.insert(root, node(Level::Normal)).unwrap();
        let over = scene.insert(root, node(Level::OverFullscreen)).unwrap();
        let second = scene.insert(root, node(Level::Normal)).unwrap();
        let order = |scene: &Scene| -> Vec<NodeId> {
            scene.sample(output, Time::ZERO).unwrap().quads.iter().map(|quad| quad.node).collect()
        };
        assert_eq!(order(&scene), [over, above, second, first]);
        scene.restack(first, None);
        assert_eq!(order(&scene), [over, above, first, second]);
        scene.restack(over, Some(second));
        assert_eq!(order(&scene), [over, above, first, second]);
        scene.node_mut(second).unwrap().level = Level::Above;
        scene.restack(second, Some(above));
        assert_eq!(order(&scene), [over, above, second, first]);
    }

    #[test]
    fn corners_that_do_not_fit_get_smaller_together() {
        let (mut scene, output, root) = scene();
        let radius = Corners { top_left: 30.0.into(), top_right: 10.0.into(), ..Corners::from(0.) };
        let content = Content::Color(Color::from_argb(0xffff_0000).into());
        scene.insert(root, Node { radius, ..Node::new(Rect::new(0., 0., 20., 50.), content) });
        let radius = scene.sample(output, Time::ZERO).unwrap().quads[0].radius;
        assert_eq!(radius, Corners { top_left: 30., top_right: 10., ..Corners::from(0.) });
    }
}

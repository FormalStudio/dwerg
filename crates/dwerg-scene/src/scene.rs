use std::collections::BTreeMap;

use dwerg_anim::{Motion, Time};
use dwerg_layout::{OutputId, Point, Rect};

use crate::{
    Blur, Clip, Color, ColorValue, Content, Corners, Frame, Group, Node, Paint, ProgressId, Quad, RectValue, Shadow,
    ShadowValue, Value,
};

/// A node of the scene. Not used twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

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
    progress: BTreeMap<ProgressId, Motion>,
    last: u64,
}

/// What a node inherits from its parents.
#[derive(Clone)]
struct Inherited {
    /// The parent's upper left corner, in device pixels.
    origin: At<Point>,
    scale: At<f64>,
    opacity: f64,
    light: f64,
    clips: Vec<Clip>,
    group: Option<usize>,
    snap: bool,
}

/// Something now, and where its motions end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct At<T> {
    now: T,
    end: T,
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
        let Some(entry) = self.nodes.remove(&id) else { return };
        if let Some(parent) = entry.parent.and_then(|p| self.nodes.get_mut(&p)) {
            parent.children.retain(|c| *c != id);
        }
        for child in entry.children {
            self.remove(child);
        }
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

    /// Puts a node that is in no list of children into its parent's.
    fn stack(&mut self, id: NodeId, parent: NodeId, behind: Option<NodeId>) {
        let level = |id: &NodeId| self.nodes.get(id).map(|entry| entry.node.level);
        let Some(children) = self.nodes.get(&parent).map(|entry| &entry.children) else { return };
        let first = children.iter().position(|c| level(c) >= level(&id)).unwrap_or(children.len());
        let last = children.iter().position(|c| level(c) > level(&id)).unwrap_or(children.len());
        let wanted = behind.and_then(|sibling| children.iter().position(|c| *c == sibling)).unwrap_or(last);
        let at = wanted.clamp(first, last);
        if let Some(parent) = self.nodes.get_mut(&parent) {
            parent.children.insert(at, id);
        }
    }

    /// Adds a progress for [`Value::Shared`].
    pub fn add_progress(&mut self, motion: Motion) -> ProgressId {
        let id = ProgressId(self.number());
        self.progress.insert(id, motion);
        id
    }

    /// Reads a progress.
    pub fn progress(&self, id: ProgressId) -> Option<&Motion> {
        self.progress.get(&id)
    }

    /// Moves a progress, and with it everything that follows it.
    pub fn progress_mut(&mut self, id: ProgressId) -> Option<&mut Motion> {
        self.progress.get_mut(&id)
    }

    /// Takes a progress away. What followed it is as at 0.
    pub fn remove_progress(&mut self, id: ProgressId) {
        self.progress.remove(&id);
    }

    /// What an output shows at a moment, or none when there is no such output.
    pub fn sample(&self, output: OutputId, time: Time) -> Option<Frame> {
        let root = self.outputs.get(&output)?;
        let mut sampler =
            Sampler { scene: self, time, output: root.scale, moving: false, quads: Vec::new(), groups: Vec::new() };
        let from = Inherited {
            origin: At::default(),
            scale: At { now: root.scale, end: root.scale },
            opacity: 1.,
            light: 1.,
            clips: Vec::new(),
            group: None,
            snap: true,
        };
        sampler.visit(root.node, &from);
        let Sampler { moving, mut quads, groups, .. } = sampler;
        quads.reverse();
        let Root { size, scale, background, .. } = *root;
        Some(Frame { output, time, size, scale, background, quads, groups, moving })
    }

    /// The frontmost node with `input` at a point of an output, in logical pixels, and the point of its picture that
    /// is drawn there. For a node without a picture, the point in its rectangle. `takes` is asked for each such node
    /// with that point, and when it says no the search goes on behind it.
    pub fn hit(
        &self,
        output: OutputId,
        time: Time,
        point: Point,
        takes: impl Fn(NodeId, Point) -> bool,
    ) -> Option<(NodeId, Point)> {
        let frame = self.sample(output, time)?;
        let at = Point::new(point.x * frame.scale, point.y * frame.scale);
        frame.quads.iter().find_map(|quad| {
            if matches!(quad.paint, Paint::Shadow(_) | Paint::Hairline(..)) {
                return None;
            }
            self.node(quad.node).filter(|node| node.input)?;
            let inside = quad.rect.contains(at) && quad.clips.iter().all(|clip| clip.rect.contains(at));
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

struct Sampler<'a> {
    scene: &'a Scene,
    time: Time,
    /// The scale of the output.
    output: f64,
    moving: bool,
    /// The one in front comes last.
    quads: Vec<Quad>,
    groups: Vec<Group>,
}

/// How far a value is allowed to be from a stop of its progress and still be at rest there.
const AT_A_STOP: f64 = 1e-9;

impl Sampler<'_> {
    fn motion(&mut self, motion: &Motion) -> At<f64> {
        self.moving |= !motion.is_settled(self.time);
        At { now: motion.sample(self.time).value, end: motion.target() }
    }

    fn at(&mut self, value: &Value) -> At<f64> {
        let (progress, stops) = match value {
            Value::Own(motion) => return self.motion(motion),
            Value::Shared { progress, stops } => (progress, stops),
        };
        let at = self.scene.progress(*progress).map_or(At::default(), |motion| self.motion(motion));
        At { now: self.between(stops, at.now).now, end: self.between(stops, at.end).end }
    }

    fn between(&mut self, stops: &[(f64, Motion)], at: f64) -> At<f64> {
        let next = stops.iter().position(|(position, _)| *position > at);
        match (next, stops) {
            (_, []) => At::default(),
            (Some(0), [(_, first), ..]) => self.motion(first),
            (None, [.., (_, last)]) => self.motion(last),
            (Some(next), stops) => {
                let ((from, a), (to, b)) = (&stops[next - 1], &stops[next]);
                let (a, b) = (self.motion(a), self.motion(b));
                let share = (at - from) / (to - from);
                At { now: a.now + (b.now - a.now) * share, end: a.end + (b.end - a.end) * share }
            }
        }
    }

    fn value(&mut self, value: &Value) -> f64 {
        self.at(value).now
    }

    /// Whether a progress stands still between two stops, as under a finger. What follows it has no whole pixel to be on.
    fn is_between(&self, value: &Value) -> bool {
        let Value::Shared { progress, stops } = value else { return false };
        let Some(at) = self.scene.progress(*progress).map(Motion::target) else { return false };
        let outside = |stop: Option<&(f64, Motion)>, side: fn(f64, f64) -> bool| stop.is_none_or(|s| side(at, s.0));
        !(outside(stops.first(), |at, first| at <= first)
            || outside(stops.last(), |at, last| at >= last)
            || stops.iter().any(|(stop, _)| (at - stop).abs() < AT_A_STOP))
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
    fn axis(&mut self, axis: &Axis<'_>, scale: At<f64>, zoom: At<f64>, snap: bool) -> At<(f64, f64)> {
        let length = self.at(axis.length);
        let length = At { now: length.now.max(0.), end: length.end.max(0.) };
        let (start, move_by) = (self.at(axis.start), self.at(axis.move_by));
        let place = |start: f64, by: f64, length: f64, zoom: f64, scale: f64| {
            ((start + by + length * axis.origin * (1. - zoom)) * scale, length * zoom * scale)
        };
        let now = place(start.now, move_by.now, length.now, zoom.now, scale.now);
        let end = place(start.end, move_by.end, length.end, zoom.end, scale.end);
        if !snap || [axis.start, axis.length, axis.move_by].iter().any(|value| self.is_between(value)) {
            return At { now, end };
        }
        // Both edges and not the length, so that two that touch still do.
        let whole = end.0.round();
        let rest = (whole, (end.0 + end.1).round() - whole);
        // What rests is on the pixel exactly, not beside it by what adding and taking away leaves.
        let now = if now == end { rest } else { (now.0 + rest.0 - end.0, (now.1 + rest.1 - end.1).max(0.)) };
        At { now, end: rest }
    }

    fn visit(&mut self, id: NodeId, parent: &Inherited) {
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
        let snap = parent.snap && node.snap && !self.is_between(&transform.scale);
        let mut axis = |start, length, origin, move_by| {
            self.axis(&Axis { start, length, origin, move_by }, parent.scale, zoom, snap)
        };
        let x = axis(&node.rect.x, &node.rect.width, transform.origin.x, &transform.x);
        let y = axis(&node.rect.y, &node.rect.height, transform.origin.y, &transform.y);
        let origin = At {
            now: Point::new(parent.origin.now.x + x.now.0, parent.origin.now.y + y.now.0),
            end: Point::new(parent.origin.end.x + x.end.0, parent.origin.end.y + y.end.0),
        };
        let scale = At { now: parent.scale.now * zoom.now, end: parent.scale.end * zoom.end };
        let rect = Rect::new(origin.now.x, origin.now.y, x.now.1, y.now.1);
        let radius = fitting(node.radius.map(|radius| self.value(radius).max(0.) * scale.now), rect);
        let fade = (self.value(&node.fade.0) * scale.now, self.value(&node.fade.1) * scale.now);
        let quad = |part, paint| Quad {
            node: id,
            part,
            group,
            rect,
            radius,
            fade,
            opacity: opacity as f32,
            shade: (1. - light) as f32,
            clips: parent.clips.clone(),
            paint,
        };
        let shown = opacity > 0. && self.groups.last().is_none_or(|g| group.is_none() || g.opacity > 0.);
        let shown = shown && rect.width > 0. && rect.height > 0.;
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
                self.quads.push(quad(MATERIAL, paint));
                if let Some((color, width)) = material.border {
                    self.quads.push(quad(BORDER, Paint::Hairline(color, line(width * scale.now))));
                }
            }
            let paint = match &node.content {
                Content::None => None,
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
        let mut clips = parent.clips.clone();
        if node.clip {
            clips.push(Clip { rect, radius });
        }
        let inherited = Inherited { origin, scale, opacity, light, clips, group, snap: parent.snap && node.snap };
        for child in &entry.children {
            self.visit(*child, &inherited);
        }
        if let Some((color, width)) = node.hairline.filter(|_| shown) {
            self.quads.push(quad(HAIRLINE, Paint::Hairline(color, line(width * scale.now))));
        }
    }
}

struct Axis<'a> {
    start: &'a Value,
    length: &'a Value,
    /// Of the transform, from 0 to 1.
    origin: f64,
    move_by: &'a Value,
}

fn scaled(blur: Blur, scale: f64) -> Blur {
    Blur { radius: blur.radius * scale, ..blur }
}

/// The width of a line in device pixels, as GTK draws a border: whole pixels, rounded down, but never none.
fn line(width: f64) -> f64 {
    if width >= 1. { (width + AT_A_STOP).floor() } else { width }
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
    use crate::{ContentId, Level};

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
    fn a_point_on_a_moved_part_is_the_point_of_its_picture() {
        let (mut scene, output, root) = scene();
        let source = Rect::new(100., 50., 20., 10.);
        let content = Content::Picture { id: ContentId(1), source: source.into() };
        let part = Node { input: true, ..Node::new(Rect::new(30., 10., 40., 20.), content) };
        let id = scene.insert(root, part).unwrap();
        let hit = |x, y| scene.hit(output, Time::ZERO, Point::new(x, y), |_, _| true);
        assert_eq!(hit(50., 20.), Some((id, Point::new(110., 55.))));
        assert_eq!(hit(5., 5.), None);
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
        scene.node_mut(window).unwrap().snap = false;
        assert!(rect_of(&scene, output, child, Time::ZERO).y.fract() > 0.01);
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

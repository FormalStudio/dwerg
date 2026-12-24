use std::collections::BTreeMap;

use dwerg_anim::{Motion, Time};
use dwerg_layout::{OutputId, Point, Rect};

use crate::{Clip, Color, ColorValue, Content, Frame, Node, Paint, ProgressId, Quad, RectValue, Value};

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
    offset: Point,
    scale: f64,
    opacity: f64,
    light: f64,
    clips: Vec<Clip>,
}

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

    /// Adds a node in front of its parent's other children. Without a parent it is nowhere, which returns none.
    pub fn insert(&mut self, parent: NodeId, node: Node) -> Option<NodeId> {
        let id = NodeId(self.number());
        self.nodes.get_mut(&parent)?.children.push(id);
        self.nodes.insert(id, Entry { node, parent: Some(parent), children: Vec::new() });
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
        if let Some(parent) = self.nodes.get_mut(&parent) {
            parent.children.push(id);
        }
    }

    /// Puts a node right behind a sibling, or in front of all of them.
    pub fn restack(&mut self, id: NodeId, behind: Option<NodeId>) {
        let Some(parent) = self.nodes.get(&id).and_then(|e| e.parent).and_then(|p| self.nodes.get_mut(&p)) else {
            return;
        };
        parent.children.retain(|c| *c != id);
        let at = behind.and_then(|sibling| parent.children.iter().position(|c| *c == sibling));
        parent.children.insert(at.unwrap_or(parent.children.len()), id);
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
        let mut sampler = Sampler { scene: self, time, moving: false, quads: Vec::new() };
        let from = Inherited { offset: Point::default(), scale: root.scale, opacity: 1., light: 1., clips: Vec::new() };
        sampler.visit(root.node, &from);
        let Sampler { moving, mut quads, .. } = sampler;
        quads.reverse();
        Some(Frame { output, time, size: root.size, scale: root.scale, background: root.background, quads, moving })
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
    moving: bool,
    /// The one in front comes last.
    quads: Vec<Quad>,
}

impl Sampler<'_> {
    fn motion(&mut self, motion: &Motion) -> f64 {
        self.moving |= !motion.is_settled(self.time);
        motion.sample(self.time).value
    }

    fn value(&mut self, value: &Value) -> f64 {
        let (progress, stops) = match value {
            Value::Own(motion) => return self.motion(motion),
            Value::Shared { progress, stops } => (progress, stops),
        };
        let at = self.scene.progress(*progress).map_or(0., |motion| self.motion(motion));
        let next = stops.iter().position(|(position, _)| *position > at);
        match (next, stops.as_slice()) {
            (_, []) => 0.,
            (Some(0), [(_, first), ..]) => self.motion(first),
            (None, [.., (_, last)]) => self.motion(last),
            (Some(next), stops) => {
                let ((from, a), (to, b)) = (&stops[next - 1], &stops[next]);
                let (a, b) = (self.motion(a), self.motion(b));
                a + (b - a) * (at - from) / (to - from)
            }
        }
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

    fn visit(&mut self, id: NodeId, parent: &Inherited) {
        let scene = self.scene;
        let Some(entry) = scene.nodes.get(&id).filter(|entry| entry.node.visible) else { return };
        let node = &entry.node;
        let opacity = parent.opacity * self.value(&node.opacity);
        let light = parent.light * (1. - self.value(&node.shade));
        let own = self.rect(&node.rect);
        let zoom = self.value(&node.transform.scale);
        let origin = node.transform.origin;
        let x = own.x + self.value(&node.transform.x) + own.width * origin.x * (1. - zoom);
        let y = own.y + self.value(&node.transform.y) + own.height * origin.y * (1. - zoom);
        let scale = parent.scale * zoom;
        let rect = Rect::new(
            parent.offset.x + x * parent.scale,
            parent.offset.y + y * parent.scale,
            own.width * scale,
            own.height * scale,
        );
        let radius = node.radius.map(|radius| self.value(radius) * scale);
        let fade = (self.value(&node.fade.0) * scale, self.value(&node.fade.1) * scale);
        let quad = |paint| Quad {
            node: id,
            rect,
            radius,
            fade,
            opacity: opacity as f32,
            shade: (1. - light) as f32,
            clips: parent.clips.clone(),
            paint,
        };
        if opacity > 0. && rect.width > 0. && rect.height > 0. {
            self.quads.extend(node.material.map(|material| quad(Paint::Material(material))));
            match &node.content {
                Content::None => {}
                Content::Color(color) => {
                    let color = self.color(color);
                    self.quads.push(quad(Paint::Color(color)));
                }
                Content::Picture { id, source } => {
                    let source = self.rect(source);
                    self.quads.push(quad(Paint::Picture { id: *id, source }));
                }
            }
        }
        let mut inherited =
            Inherited { offset: Point::new(rect.x, rect.y), scale, opacity, light, clips: parent.clips.clone() };
        if node.clip {
            inherited.clips.push(Clip { rect, radius });
        }
        for child in &entry.children {
            self.visit(*child, &inherited);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentId, Corners};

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
}

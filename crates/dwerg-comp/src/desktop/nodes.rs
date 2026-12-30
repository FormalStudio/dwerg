//! The layout as nodes: one for each workspace in each layer of windows, the windows in them, and the wallpaper behind.
//!
//! All of it hangs from two progresses, the overview and the switch between the workspaces of an output. When the layout
//! changes in the overview, what has another place goes there from where it is, with the speed it has.

mod lift;

use std::collections::{BTreeMap, BTreeSet};

use dwerg_anim::{Curve, Motion, Release, Sample, Style, Time};
use dwerg_layout::{Change, Desktop, OutputId, Picker, Point, Rect, Size, Tile, View, WindowId, WorkspaceId};
use dwerg_scene::{
    Color, ColorValue, Content, Corners, Node, NodeId, ProgressId, RectValue, Scene, ShadowValue, Snap, Transform,
    Value,
};

use super::{
    DesktopState, Layer,
    number::{Aim, Number},
};
use crate::strip::{Offset, Part, part};

/// The layers a workspace has a node in.
const WINDOW_LAYERS: [Layer; 3] = [Layer::Windows, Layer::Fullscreen, Layer::OverFullscreen];
/// How the switch between workspaces goes when no finger does it.
const SWITCH: Style = Style::new(250, Curve::EaseOutCubic);
/// Of a workspace in the overview, and of the row over the app grid.
const RADIUS: f64 = 30.;
/// A preview that is pointed at grows by this much on each side.
const HOVER: f64 = 5.;
/// Behind the workspaces on the desktop, which is seen between two of them, and in the overview.
const GAP_COLOR: u32 = 0xff2e_2e33;
pub(super) const OVERVIEW_COLOR: u32 = 0xff18_181b;
/// How much of the blurred wallpaper shows over that. White text on it has a contrast of 6 where the wallpaper is white.
const WALLPAPER: f64 = 0.28;
/// The icon that the shell lays over a preview's lower edge hangs out by this much.
const PICKER: Picker = Picker::Inside { edge: 24., hangs: 45., apart: 12. };

/// What is on one output.
#[derive(Debug)]
pub(super) struct Screen {
    pub layers: [NodeId; Layer::ALL.len()],
    /// Behind all workspaces, with the blurred wallpaper in it.
    backdrop: NodeId,
    blurred: NodeId,
    /// The wallpaper while there are no workspaces.
    pub first: NodeId,
    /// In their order. Those that the layout has given up stay in it until they are out of the picture.
    pub spaces: Vec<Space>,
    /// Where in `spaces` the output is.
    pub slide: ProgressId,
    /// The same in the workspaces that the shell knows.
    pub dots: ProgressId,
    known: Vec<WorkspaceId>,
    /// The workspace in front, as it was laid out last.
    front: Option<WorkspaceId>,
    /// Retained through the slide, even if the destination has a different layout.
    vertical: bool,
    /// A finger has the switch.
    pub held: bool,
    /// How far it was from the workspace in front when something on that began to push it.
    pub pushed: f64,
    /// How a finger let go of it, for the next change of the workspace in front.
    pub release: Option<Release>,
    /// The output's size and what is taken from its edges, as it was laid out last.
    shape: Option<(Rect, Rect)>,
    pub rests: Option<crate::TimerId>,
}

/// A workspace.
#[derive(Debug)]
pub(super) struct Space {
    pub id: WorkspaceId,
    /// One in each of [`WINDOW_LAYERS`].
    pub nodes: [NodeId; 3],
    /// What clips the wallpaper, which is in it.
    pub back: NodeId,
    place: Place,
    strip: Offset,
}

/// Where a workspace is on its output.
#[derive(Clone, Debug)]
struct Place {
    x: Number,
    y: Number,
    width: Number,
    height: Number,
    /// Around its middle.
    scale: Number,
}

/// A window's node.
#[derive(Debug)]
pub(super) struct Shown {
    pub node: NodeId,
    /// In that one, with all that is seen of the window. It moves when the window comes or goes.
    pub inside: NodeId,
    pub minimized: bool,
    /// It is minimized and still seen.
    pub goes: bool,
    pub output: OutputId,
    pub workspace: WorkspaceId,
    /// Which of [`WINDOW_LAYERS`].
    pub layer: usize,
    pub part: Part,
    shape: Shape,
    size: Size,
    /// The size of what is in the node, and how much larger than that the window is, across and down.
    picture: Size,
    across: Number,
    down: Number,
    /// How far it still is from its place when it goes there by itself, on its way to nothing.
    by: (Motion, Motion),
    x: Number,
    y: Number,
    scale: Number,
}

/// What gives a window its size: fullscreen, maximized, or its tile.
type Shape = (bool, bool, Option<Tile>);

fn shape_of(layout: &Desktop, id: WindowId) -> Shape {
    let state = layout.window(id).map(|window| window.state).unwrap_or_default();
    (state.fullscreen, state.maximized, layout.tile(id))
}

impl Shown {
    fn is_settled(&self, time: Time) -> bool {
        let numbers = [&self.x, &self.y, &self.scale, &self.across, &self.down];
        numbers.iter().all(|number| number.is_settled(time)) && self.by.0.is_settled(time) && self.by.1.is_settled(time)
    }
}

/// Where the screen has a window on the desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seen {
    pub rect: Rect,
    /// The size of its picture when that is stretched to the rectangle.
    pub picture: Option<Size>,
}

impl Seen {
    /// The size of its picture, and by how much that is stretched across and down.
    fn stretch(&self) -> (Size, (f64, f64)) {
        let picture = self.picture.unwrap_or(self.rect.size());
        (picture, (share(self.rect.width, picture.width), share(self.rect.height, picture.height)))
    }
}

/// How often a length goes into another one.
fn share(of: f64, length: f64) -> f64 {
    if length > 0. { of / length } else { 1. }
}

type Follows = (ProgressId, ProgressId);

impl Place {
    fn write(&self, node: &mut Node, (overview, slide): Follows) {
        let value = |number: &Number| number.value(overview, slide);
        let (x, y, width, height) = (value(&self.x), value(&self.y), value(&self.width), value(&self.height));
        node.rect = RectValue { x, y, width, height };
        node.transform = Transform { scale: value(&self.scale), ..Transform::default() };
    }

    /// The point of the output where something in the workspace is, and how large it is drawn there.
    fn out(&self, view: usize, inside: [Sample; 3], slide: Sample, now: Time) -> Option<[Sample; 3]> {
        let at = |number: &Number| number.at(view, slide, now);
        let scale = at(&self.scale)?;
        let out = |from: Sample, length: Sample, inside: Sample| {
            let half = length.value / 2.;
            let value = from.value + half + scale.value * (inside.value - half);
            Sample { value, speed: from.speed + scale.value * inside.speed + scale.speed * (inside.value - half) }
        };
        let size = Sample {
            value: inside[2].value * scale.value,
            speed: inside[2].speed * scale.value + inside[2].value * scale.speed,
        };
        Some([out(at(&self.x)?, at(&self.width)?, inside[0]), out(at(&self.y)?, at(&self.height)?, inside[1]), size])
    }

    /// The other way round.
    fn within(&self, view: usize, out: [Sample; 3], slide: Sample, now: Time) -> Option<[Sample; 3]> {
        let at = |number: &Number| number.at(view, slide, now);
        let scale = at(&self.scale).filter(|scale| scale.value > 0.)?;
        let within = |from: Sample, length: Sample, out: Sample| {
            let half = length.value / 2.;
            let value = (out.value - from.value - half) / scale.value;
            Sample { value: value + half, speed: (out.speed - from.speed - scale.speed * value) / scale.value }
        };
        let value = out[2].value / scale.value;
        let size = Sample { value, speed: (out[2].speed - scale.speed * value) / scale.value };
        Some([within(at(&self.x)?, at(&self.width)?, out[0]), within(at(&self.y)?, at(&self.height)?, out[1]), size])
    }
}

/// An output in one view.
struct Plan {
    /// Of the workspace in front.
    front: Rect,
    /// Of each workspace as large as it is in front, and where its windows are in it.
    spaces: BTreeMap<WorkspaceId, Rect>,
    windows: BTreeMap<WindowId, Rect>,
    /// From one workspace to the next, or none when all are in the picture whichever is in front.
    step: Option<f64>,
    vertical: bool,
    /// How large one beside that in front is.
    beside: f64,
}

impl Plan {
    fn new(layout: &Desktop, output: OutputId, view: View, active: WorkspaceId, vertical: bool) -> Self {
        let placement = layout.placement_along(output, view, active, PICKER, vertical);
        let place =
            |id: WorkspaceId| placement.workspaces.iter().find(|(other, _)| *other == id).map(|(_, rect)| *rect);
        let front = place(active).unwrap_or_default();
        let other = placement.workspaces.iter().map(|(id, _)| *id).find(|id| *id != active);
        let beside = other.and_then(place).map_or(1., |rect| rect.width / front.width.max(1.));
        let grid = view == View::Apps && layout.primary_output() == Some(output);
        let vertical = vertical && !grid;
        let row: Vec<_> = placement
            .workspaces
            .iter()
            .map(|(_, rect)| if vertical { rect.center().y } else { rect.center().x })
            .collect();
        let step = row
            .windows(2)
            .next()
            .map_or((if vertical { front.height } else { front.width }) * 1.05, |two| two[1] - two[0]);
        let of = |window: WindowId| layout.window(window).map(|window| window.workspace);
        let mut spaces = BTreeMap::new();
        let mut windows = BTreeMap::new();
        for (id, small) in &placement.workspaces {
            spaces.insert(*id, small.centered(front.size()));
        }
        for (window, rect) in placement.windows {
            // A sticky one is in the workspace in front, wherever it belongs.
            let on = if layout.stays(window) { Some(active) } else { of(window) };
            let Some((small, large)) = on.and_then(|on| Some((place(on)?, *spaces.get(&on)?))) else { continue };
            let large = rect.mapped(small, Rect { x: 0., y: 0., ..large });
            windows.insert(window, large);
        }
        Self { front, spaces, windows, step: (!grid).then_some(step), vertical, beside }
    }
}

/// The workspaces to show: those of the layout, and those it has given up behind what they were behind.
fn merged(before: &[WorkspaceId], now: &[WorkspaceId], stays: impl Fn(usize) -> bool) -> Vec<WorkspaceId> {
    let mut all = now.to_vec();
    for (i, id) in before.iter().enumerate().filter(|(i, id)| !now.contains(id) && stays(*i)) {
        let behind = before[..i].iter().rev().find_map(|id| all.iter().position(|other| other == id));
        all.insert(behind.map_or(0, |behind| behind + 1), *id);
    }
    all
}

/// Counts a progress through workspaces in another list of them. It stays at the workspace it is at.
fn recount(motion: &mut Motion, now: Time, before: &[WorkspaceId], after: &[WorkspaceId]) {
    let at = motion.sample(now).value;
    let both = before.iter().enumerate().filter_map(|(i, id)| {
        let new = after.iter().position(|other| other == id)?;
        Some((i as f64, new as f64))
    });
    let nearest = both.min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()));
    if let Some((before, after)) = nearest.filter(|(before, after)| before != after) {
        motion.shift(after - before);
    }
}

fn shadow(overview: ProgressId) -> ShadowValue {
    let alpha = [0., 0.2, 0.2].into_iter().enumerate();
    let a = Value::Shared { progress: overview, stops: alpha.map(|(i, a)| (i as f64, Motion::at(a))).collect() };
    let color = ColorValue { a, ..Color::default().into() };
    ShadowValue { offset: 4.0.into(), blur: 16.0.into(), spread: 4.0.into(), color }
}

/// A colour on the desktop and another in the overview.
fn backdrop(overview: ProgressId) -> ColorValue {
    let [from, to] = [GAP_COLOR, OVERVIEW_COLOR].map(Color::from_argb);
    let part = |of: fn(&Color) -> f32| {
        let stops = vec![(0., Motion::at(of(&from).into())), (1., Motion::at(of(&to).into()))];
        Value::Shared { progress: overview, stops }
    };
    ColorValue { r: part(|c| c.r), g: part(|c| c.g), b: part(|c| c.b), a: 1.0.into() }
}

impl DesktopState {
    /// The nodes of an output that has just come. What the layout has for it follows with the next change.
    pub(super) fn add_layers(&mut self, scene: &mut Scene, output: OutputId, root: NodeId, size: Size, plain: Color) {
        // They go with their output, which may come back under the same number.
        if self.screens.get(&output).is_some_and(|screen| scene.node(screen.layers[0]).is_some()) {
            return;
        }
        let layers = Layer::ALL.map(|_| scene.insert(root, Node::new(Rect::default(), Content::None)));
        if !layers.iter().all(Option::is_some) {
            return;
        }
        let layers = layers.map(|node| node.unwrap_or(root));
        let all = Rect::new(0., 0., size.width, size.height);
        let behind = layers[Layer::Background as usize];
        let color = Content::Color(backdrop(self.overview));
        let (backdrop, first) =
            (scene.insert(behind, Node::new(all, color)), scene.insert(behind, Node::new(all, Content::None)));
        let (Some(backdrop), Some(first)) = (backdrop, first) else { return };
        // Two wallpapers of which one fades in are one picture.
        let blurred = Node { group: true, opacity: 0.0.into(), ..Node::new(all, Content::None) };
        let Some(blurred) = scene.insert(backdrop, blurred) else { return };
        scene.insert(blurred, Node::new(all, Content::Color(plain.into())));
        scene.insert(first, Node { input: true, ..Node::new(all, Content::Color(plain.into())) });
        let [slide, dots] = [(); 2].map(|()| scene.add_progress(Motion::at(0.)));
        let screen = Screen {
            layers,
            backdrop,
            blurred,
            first,
            spaces: Vec::new(),
            slide,
            dots,
            known: Vec::new(),
            front: None,
            vertical: false,
            held: false,
            pushed: 0.,
            release: None,
            shape: None,
            rests: None,
        };
        self.screens.insert(output, screen);
    }

    /// What fills an output fills it in another size.
    pub(super) fn resize_layers(&self, scene: &mut Scene, output: OutputId, size: Size) {
        let Some(screen) = self.screens.get(&output) else { return };
        let holders = [screen.backdrop, screen.blurred, screen.first];
        let inside = [screen.blurred, screen.first].map(|holder| scene.children(holder).to_vec());
        for node in holders.into_iter().chain(inside.into_iter().flatten()) {
            if let Some(node) = scene.node_mut(node) {
                node.rect = Rect::new(0., 0., size.width, size.height).into();
            }
        }
    }

    /// Forgets an output, whose nodes go with it.
    pub(crate) fn forget_output(&mut self, scene: &mut Scene, output: OutputId) {
        if let Some(screen) = self.screens.remove(&output) {
            scene.remove_progress(screen.slide);
            scene.remove_progress(screen.dots);
        }
    }

    /// Brings the nodes up to what changed in the layout.
    pub(super) fn follow(&mut self, scene: &mut Scene, changes: &[Change], now: Time) {
        for change in changes {
            if let Change::WindowRemoved(id) = change
                && let Some(shown) = self.windows.remove(id)
            {
                self.stretched.remove(id);
                scene.remove(shown.node);
            }
        }
        // A window under the pointer moves with each of its events.
        let put = |change: &Change| match change {
            Change::Place(id) => self.jumps || part(&self.layout, *id) == Part::None,
            _ => false,
        };
        if !self.play && changes.iter().all(put) {
            let moved =
                changes.iter().filter_map(|change| if let Change::Place(id) = change { Some(*id) } else { None });
            moved.for_each(|id| self.put_window(scene, id));
            for space in self.screens.values_mut().flat_map(|screen| &mut screen.spaces) {
                space.strip.follow(self.layout.strip(space.id), now, true);
            }
            return;
        }
        self.arrange(scene, now);
    }

    /// Has the nodes follow what the screen has elsewhere than the layout: these windows before, others now.
    pub(super) fn show_again(&mut self, scene: &mut Scene, before: impl Iterator<Item = WindowId>, now: Time) {
        if self.play {
            return self.arrange(scene, now);
        }
        let windows: BTreeSet<_> = before.chain(self.seen.keys().copied()).collect();
        windows.into_iter().for_each(|id| self.put_window(scene, id));
    }

    /// The pull of a window's border has ended. What it has not answered is seen in the size it was asked for.
    pub(crate) fn stretch(&mut self, id: WindowId, picture: Option<Size>) {
        match picture {
            Some(picture) => drop(self.stretched.insert(id, picture)),
            None => drop(self.stretched.remove(&id)),
        }
    }

    /// The size of its picture while a window is stretched.
    pub(crate) fn stretched(&self, id: WindowId) -> Option<Size> {
        self.stretched.get(&id).copied()
    }

    /// A stretched window has another picture, or one of the size it was asked for.
    pub(crate) fn still_stretched(&mut self, scene: &mut Scene, id: WindowId, picture: Option<Size>, now: Time) {
        if self.stretched.get(&id).is_some_and(|before| picture != Some(*before)) {
            self.stretch(id, picture);
            self.fit_picture(scene, id, now);
        }
    }

    /// The picture in a window's node has another size, and the window goes on to where it was going.
    pub(crate) fn fit_picture(&mut self, scene: &mut Scene, id: WindowId, now: Time) {
        let Some((seen, shown)) = self.seen(id).zip(self.windows.get_mut(&id)) else { return };
        let Some(screen) = self.screens.get(&shown.output) else { return };
        let before = std::mem::replace(&mut shown.picture, seen.stretch().0);
        let (across, down) = (share(before.width, shown.picture.width), share(before.height, shown.picture.height));
        shown.across = shown.across.plus(&shown.across, across - 1., now);
        shown.down = shown.down.plus(&shown.down, down - 1., now);
        if let Some(node) = scene.node_mut(shown.node) {
            let value = |number: &Number| number.value(self.overview, screen.slide);
            (node.rect.width, node.rect.height) = (shown.picture.width.into(), shown.picture.height.into());
            node.transform.stretch = (value(&shown.across), value(&shown.down));
        }
    }

    /// Whether something else gives a window its size than the last time it was laid out, or an arrangement no longer does.
    /// One that is minimized goes to the corner instead.
    pub(crate) fn is_reshaped(&self, id: WindowId) -> bool {
        let Some(shown) = self.windows.get(&id).filter(|_| self.layout.is_shown(id)) else { return false };
        shown.shape != shape_of(&self.layout, id) || shown.part != Part::None && part(&self.layout, id) == Part::None
    }

    /// Whether a window is one of an arrangement.
    pub(crate) fn is_laid_out(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|shown| shown.part != Part::None)
    }

    /// Where a window's node is on the desktop of its output, and how large.
    pub(crate) fn frame(&self, scene: &Scene, id: WindowId, now: Time) -> Option<(OutputId, [Sample; 4])> {
        let shown = self.windows.get(&id)?;
        let screen = self.screens.get(&shown.output)?;
        let slide = scene.progress(screen.slide)?.sample(now);
        let at = |number: &Number| number.at(0, slide, now);
        let strip = screen.spaces.iter().find(|space| space.id == shown.workspace)?.strip;
        let away = if shown.part == Part::Strip { strip.at(now) } else { Sample::default() };
        let times = |sample: Sample, by: f64| Sample { value: sample.value * by, speed: sample.speed * by };
        let plus = |a: Sample, b: Sample| Sample { value: a.value + b.value, speed: a.speed + b.speed };
        let x = plus(plus(at(&shown.x)?, away), shown.by.0.sample(now));
        let y = plus(at(&shown.y)?, shown.by.1.sample(now));
        let (width, height) =
            (times(at(&shown.across)?, shown.picture.width), times(at(&shown.down)?, shown.picture.height));
        Some((shown.output, [x, y, width, height]))
    }

    /// Has a window that is not laid out go to its place from this far.
    pub(crate) fn send(&mut self, scene: &mut Scene, id: WindowId, by: (Motion, Motion)) {
        let Some(shown) = self.windows.get_mut(&id).filter(|shown| shown.part == Part::None) else { return };
        shown.by = by;
        if let Some(node) = scene.node_mut(shown.node) {
            (node.transform.x, node.transform.y) = (Value::Own(by.0), Value::Own(by.1));
        }
    }

    /// By how much the picture of a window is stretched at rest, across and down.
    pub(crate) fn stretch_of(&self, id: WindowId) -> (f64, f64) {
        self.seen(id).map_or((1., 1.), |seen| seen.stretch().1)
    }

    /// Whether a window's node is where it was sent.
    pub(crate) fn is_there(&self, id: WindowId, time: Time) -> bool {
        self.windows.get(&id).is_none_or(|shown| shown.is_settled(time))
    }

    /// Where the screen has a window on the desktop.
    pub(super) fn seen(&self, id: WindowId) -> Option<Seen> {
        let picture = self.stretched.get(&id).copied();
        let own = || Some(Seen { rect: self.layout.window(id)?.rect, picture });
        let mut seen = self.seen.get(&id).copied().or_else(own)?;
        if let Some((_, lift)) = self.pan.filter(|(window, _)| *window == id) {
            seen.rect.y -= lift;
        }
        Some(seen)
    }

    /// The windows that are minimized or not other than the last time, whether they are, and whether they were still on
    /// their way.
    pub(crate) fn take_minimized(&mut self) -> Vec<(WindowId, bool, bool)> {
        let mut changed = Vec::new();
        for (id, shown) in &mut self.windows {
            let minimized = !self.layout.is_shown(*id);
            if std::mem::replace(&mut shown.minimized, minimized) != minimized {
                changed.push((*id, minimized, std::mem::take(&mut shown.goes)));
            }
        }
        changed
    }

    /// What moves of a window that is minimized and still seen.
    pub(crate) fn going(&self, id: WindowId) -> Option<NodeId> {
        self.windows.get(&id).filter(|shown| shown.goes).map(|shown| shown.inside)
    }

    /// Whether a window that is minimized is still seen.
    pub(crate) fn show_minimized(&mut self, scene: &mut Scene, id: WindowId, goes: bool) {
        if let Some(shown) = self.windows.get_mut(&id).filter(|shown| shown.minimized) {
            shown.goes = goes;
            if let Some(node) = scene.node_mut(shown.node) {
                node.visible = goes;
            }
        }
    }

    /// Gives a window's node away, with what is in it and the one right over it.
    pub(crate) fn leave(&mut self, scene: &Scene, id: WindowId) -> Option<(NodeId, NodeId, Option<NodeId>)> {
        let shown = self.windows.remove(&id)?;
        let mut spaces = self.screens.get(&shown.output)?.spaces.iter();
        let parent = spaces.find(|space| space.id == shown.workspace)?.nodes[shown.layer];
        let over = scene.children(parent).iter().skip_while(|node| **node != shown.node).nth(1);
        Some((shown.node, shown.inside, over.copied()))
    }

    /// A window that is nowhere but on the desktop has another place there.
    fn put_window(&mut self, scene: &mut Scene, id: WindowId) {
        let Some((seen, shown)) = self.seen(id).zip(self.windows.get_mut(&id)) else { return };
        let Some(on) = self.layout.output(shown.output) else { return };
        if self.layout.stays(id) {
            return self.arrange(scene, Time::ZERO);
        }
        let (x, y) = (seen.rect.x - on.rect.x, seen.rect.y - on.rect.y);
        let (picture, stretch) = seen.stretch();
        (shown.size, shown.picture) = (seen.rect.size(), picture);
        let fixed = |value: f64| Number::new(vec![Aim::Fixed(value)]);
        (shown.x, shown.y, shown.across, shown.down) = (fixed(x), fixed(y), fixed(stretch.0), fixed(stretch.1));
        if let Some(node) = scene.node_mut(shown.node) {
            node.rect = Rect::new(x, y, picture.width, picture.height).into();
            node.transform.stretch = (stretch.0.into(), stretch.1.into());
        }
        self.spread(scene, id);
    }

    /// Lays out everything on every output.
    pub(super) fn arrange(&mut self, scene: &mut Scene, now: Time) {
        let outputs: Vec<_> = self.layout.outputs().map(|output| output.id).collect();
        outputs.into_iter().for_each(|output| self.arrange_output(scene, output, now));
        self.spread_all(scene);
    }

    /// What moves of each window that an output shows on the desktop, and where the window is on it, the furthest first.
    pub(crate) fn in_view(&self, scene: &Scene, output: OutputId) -> Vec<(NodeId, Rect)> {
        let active = self.layout.active_workspace(output);
        let on = self.layout.output(output).map(|output| output.rect).unwrap_or_default();
        let screen = self.screens.get(&output);
        let space = screen.and_then(|screen| screen.spaces.iter().find(|space| Some(space.id) == active));
        let nodes = space.into_iter().flat_map(|space| &space.nodes).flat_map(|layer| scene.children(*layer));
        let window = |node: &NodeId| {
            let (id, shown) = self.windows.iter().find(|(_, shown)| shown.node == *node)?;
            let rect = self.seen(*id).filter(|_| !shown.minimized)?.rect;
            Some((shown.inside, Rect { x: rect.x - on.x, y: rect.y - on.y, ..rect }))
        };
        nodes.filter_map(window).collect()
    }

    /// Whether a switch of an output is on its way, or under a finger.
    fn slides(&self, scene: &Scene, screen: &Screen, now: Time) -> bool {
        screen.held || scene.progress(screen.slide).is_some_and(|slide| !slide.is_settled(now))
    }

    fn arrange_output(&mut self, scene: &mut Scene, output: OutputId, now: Time) {
        let Some(mut screen) = self.screens.remove(&output) else { return };
        if self.layout.output(output).is_some() {
            self.arrange_spaces(scene, output, &mut screen, now);
        }
        self.screens.insert(output, screen);
    }

    fn arrange_spaces(&mut self, scene: &mut Scene, output: OutputId, screen: &mut Screen, now: Time) {
        let (Some(on), Some(active)) = (self.layout.output(output), self.layout.active_workspace(output)) else {
            return;
        };
        let ids: Vec<_> = self.layout.workspaces(output).map(|workspace| workspace.id).collect();
        let before: Vec<_> = screen.spaces.iter().map(|space| space.id).collect();
        let shape = (on.rect, on.beside_bar());
        // Displays that come and go exchange their workspaces, which is no switch from one to the next.
        let exchanged = self.jumps && screen.front != Some(active);
        let new = exchanged || screen.shape.is_none_or(|shape| shape.0.size() != on.rect.size());
        // The source may have already been trimmed from the dynamic workspace list.
        if new || (screen.front == Some(active) && !self.slides(scene, screen, now) && screen.release.is_none()) {
            screen.vertical = self.layout.vertical(active);
        }
        (screen.shape, screen.front) = (Some(shape), Some(active));

        let sample = |scene: &Scene, id| scene.progress(id).map(|motion| motion.sample(now)).unwrap_or_default();
        // Under a finger it has no speed of its own, and all that is on it had the finger's.
        let speed = screen.release.map(|release| release.speed);
        let old_slide = sample(scene, screen.slide);
        let old_slide = Sample { speed: speed.unwrap_or(old_slide.speed), ..old_slide };
        let sliding = self.slides(scene, screen, now);
        let stays = |i: usize| !new && (sliding || (old_slide.value - i as f64).abs() < 1.);
        // The dots and overview keep every number. On the desktop a single pull
        // should reveal the next occupied space, with no blank pages in between.
        let visible: Vec<_> = self
            .layout
            .workspaces(output)
            .filter(|w| {
                self.play
                    || w.id == active
                    || self.layout.occupied(w.id)
                    || before.iter().position(|id| *id == w.id).is_some_and(stays)
            })
            .map(|w| w.id)
            .collect();
        let order = merged(&before, &visible, stays);
        let at = |list: &[WorkspaceId]| list.iter().position(|id| *id == active).unwrap_or(0) as f64;
        let ends = [(screen.slide, &before, &order), (screen.dots, &screen.known, &ids)];
        for (progress, before, after) in ends {
            let Some(motion) = scene.progress_mut(progress) else { continue };
            recount(motion, now, before, after);
            let target = at(after);
            if new {
                motion.jump(target);
            } else if screen.held || self.still && !self.covered {
                continue;
            } else if self.still {
                motion.jump(target);
            } else if let Some(release) = screen.release {
                motion.release(now, Release { target, ..release });
            } else {
                motion.to(now, target, SWITCH);
            }
        }
        let known_before = std::mem::replace(&mut screen.known, ids);
        screen.release = None;
        let slide = sample(scene, screen.slide);
        let sliding = self.slides(scene, screen, now) || slide.value != at(&order);
        let follows = (self.overview, screen.slide);
        let glides = self.play && !self.still && !new;
        let jumps = self.jumps || self.still || new;

        let views: &[View] = if self.play { &[View::Desktop, View::Windows, View::Apps] } else { &[View::Desktop] };
        let plans: Vec<_> =
            views.iter().map(|view| Plan::new(&self.layout, output, *view, active, screen.vertical)).collect();
        let front = at(&order);

        let mut gone = std::mem::take(&mut screen.spaces);
        // The windows need to know where the old ones were.
        let was: BTreeMap<_, _> = gone.iter().map(|space| (space.id, (space.place.clone(), space.strip))).collect();
        for (i, id) in order.iter().enumerate() {
            let known = gone.iter().position(|space| space.id == *id).map(|at| gone.remove(at));
            let place = place(&plans, *id, i as f64, order.len(), was.get(id).map(|(place, _)| place));
            let place = match &known {
                Some(space) if glides => {
                    let old = &space.place;
                    let glide = |old: &Number, new: Number| {
                        let aims = (0..plans.len()).filter_map(|view| new.aim(view).cloned()).collect();
                        Number::glide(aims, |view| old.at(view, old_slide, now), slide, now)
                    };
                    Place {
                        x: glide(&old.x, place.x),
                        y: glide(&old.y, place.y),
                        width: glide(&old.width, place.width),
                        height: glide(&old.height, place.height),
                        scale: glide(&old.scale, place.scale),
                    }
                }
                _ => place,
            };
            // An empty one that the desktop left out was there all along, and comes with the overview.
            let is_new = known.is_none() && !known_before.contains(id);
            let Some(mut space) = known.or_else(|| Space::new(scene, screen, *id, place.clone(), self.overview)) else {
                continue;
            };
            space.place = place;
            space.strip.follow(self.layout.strip(*id), now, jumps);
            if self.still {
                space.strip.jump();
            }
            let visible = self.play || sliding || i as f64 == front;
            for node in space.nodes.into_iter().chain([space.back]) {
                if let Some(node) = scene.node_mut(node) {
                    space.place.write(node, follows);
                    node.visible = visible;
                }
            }
            if let Some(node) = scene.node_mut(space.back) {
                node.rect.x = space.place.x.held_at_ends(i == 0, i + 1 == order.len()).value(follows.0, follows.1);
                node.rect.y = space.place.y.held_at_ends(i == 0, i + 1 == order.len()).value(follows.0, follows.1);
            }
            if let Some(node) = scene.node_mut(space.back)
                && is_new
                && glides
                && let Value::Own(opacity) = &mut node.opacity
            {
                opacity.jump(0.);
                opacity.to(now, 1., Style::new(200, Curve::EaseOutQuad));
            }
            self.lay_back(scene, &space, shape, &plans);
            screen.spaces.push(space);
        }

        let rested = if self.play { self.rested } else { View::Desktop };
        let mut stacks: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        let mut windows: Vec<_> =
            self.layout.workspaces(output).flat_map(|w| w.windows.iter().map(|id| (w.id, *id))).collect();
        windows.sort_by_key(|(_, id)| self.layout.is_held(*id));
        windows.retain(|(_, id)| !self.lifted.contains(id));
        for (on, id) in windows {
            let sticky = self.layout.stays(id);
            let on = if sticky { active } else { on };
            let Some((index, space)) = screen.spaces.iter().enumerate().find(|(_, space)| space.id == on) else {
                continue;
            };
            let Some(window) = self.layout.window(id) else { continue };
            let Some(seen) = self.seen(id) else { continue };
            let (size, (picture, stretch)) = (seen.rect.size(), seen.stretch());
            let layer = Layer::of_window(self.layout.level(id), self.layout.is_over_panel(id), rested);
            let layer = WINDOW_LAYERS.iter().position(|other| *other == layer).unwrap_or(0);
            let known = self.windows.get(&id).filter(|shown| scene.node(shown.node).is_some());
            let stays = known.filter(|shown| (shown.output, shown.workspace) == (output, on));
            let part = part(&self.layout, id);
            // The bar comes over a fullscreen window or goes under it only while the strip rests.
            let moves = part == Part::Strip && rested == View::Desktop && !space.strip.rests(now);
            let layer = stays.filter(|_| moves).map_or(layer, |shown| shown.layer);
            let parent = space.nodes[layer];
            let desktop = plans[0].windows.get(&id).copied();
            let own = Rect { x: seen.rect.x - shape.0.x, y: seen.rect.y - shape.0.y, ..seen.rect };
            let home = desktop.filter(|_| !self.seen.contains_key(&id)).unwrap_or(own);
            let whole = self.layout.whole_of(id);
            let hovered = self.layout.extent(whole).filter(|_| self.hovered == Some(whole));
            let place = |view: usize| match plans[view].windows.get(&id) {
                Some(_) if view == View::Desktop as usize => home,
                Some(rect) if view == View::Windows as usize => hovered.map_or(*rect, |extent| {
                    let preview = extent.mapped(window.rect, *rect);
                    let more = (preview.width + 2. * HOVER) / preview.width.max(1.);
                    let larger = preview.centered(Size::new(preview.width * more, preview.height * more));
                    rect.mapped(preview, larger)
                }),
                Some(rect) => *rect,
                // One that is in no list goes with the desktop.
                None => {
                    let front = plans[view].front;
                    home.mapped(plans[0].front, Rect { x: 0., y: 0., ..front })
                }
            };
            let step = plans[0].step.unwrap_or(0.);
            let aims = |of: fn(&Rect) -> f64| {
                (0..plans.len()).map(move |view| Aim::Fixed(of(&place(view)))).collect::<Vec<_>>()
            };
            let mut x = aims(|rect| rect.x);
            let mut y = aims(|rect| rect.y);
            if sticky {
                let (axis, start) = if plans[0].vertical { (&mut y, home.y) } else { (&mut x, home.x) };
                axis[0] = Aim::row(order.len(), |at| start + (at - index as f64) * step);
            }
            let scale: Vec<_> =
                (0..plans.len()).map(|view| Aim::Fixed(place(view).width / size.width.max(1.))).collect();

            // One that comes from another output is a new one here.
            let was_here = known.filter(|shown| shown.output == output);
            let plus =
                |a: Sample, b: Sample, by: f64| Sample { value: a.value + by * b.value, speed: a.speed + by * b.speed };
            // What a strip is away from its place is no part of the window's own, and there only on the desktop.
            let away = |of: Part, strip: &Offset, view: usize| {
                if of == Part::Strip && view == 0 { strip.at(now) } else { Sample::default() }
            };
            let was = |view: usize| -> Option<[Sample; 3]> {
                let there = |aim: &Aim| aim.at(slide).value;
                let Some(shown) = was_here else {
                    // A new one grows from its middle.
                    let from = |start: &Aim, side: f64| Sample { value: there(start) + side / 2., speed: 0. };
                    let rect = place(view);
                    return (view > 0)
                        .then(|| [from(&x[view], rect.width), from(&y[view], rect.height), Sample::default()]);
                };
                let at = |number: &Number| number.at(view, old_slide, now);
                // One that has another size is as wide as before. On the desktop it is so in both ways, by its stretch.
                let wider = if view == 0 { 1. } else { shown.size.width / size.width.max(1.) };
                let scale = at(&shown.scale)?;
                let scale = Sample { value: scale.value * wider, speed: scale.speed * wider };
                let (old, old_strip) = was.get(&shown.workspace)?;
                // It goes on by itself, unless it is laid out now.
                let by = |by: &Motion| if view == 0 && part != Part::None { by.sample(now) } else { Sample::default() };
                let x = plus(at(&shown.x)?, away(shown.part, old_strip, view), 1.);
                let inside = [plus(x, by(&shown.by.0), 1.), plus(at(&shown.y)?, by(&shown.by.1), 1.), scale];
                let [x, y, scale] = space.place.within(view, old.out(view, inside, old_slide, now)?, slide, now)?;
                Some([plus(x, away(part, &space.strip, view), -1.), y, scale])
            };
            // What is laid out goes to another place also on the desktop.
            let seen_here = stays.is_some_and(|shown| scene.node(shown.node).is_some_and(|node| node.visible));
            let goes = part != Part::None && !jumps && seen_here && desktop.is_some();
            let was_large = |of: fn(&Shown) -> &Number, before: fn(&Size) -> f64| {
                let large = was_here.filter(|_| glides || goes).and_then(|shown| {
                    let (at, by) = (of(shown).at(0, old_slide, now)?, share(before(&shown.picture), before(&picture)));
                    Some(Sample { value: at.value * by, speed: at.speed * by })
                });
                move |view: usize| large.filter(|_| view == 0)
            };
            let stretched = |to: f64, was: &dyn Fn(usize) -> Option<Sample>| {
                Number::glide(vec![Aim::Fixed(to); plans.len()], was, slide, now)
            };
            let across = stretched(stretch.0, &was_large(|shown| &shown.across, |size| size.width));
            let down = stretched(stretch.1, &was_large(|shown| &shown.down, |size| size.height));
            let was: Vec<_> = (0..plans.len()).map(|view| was(view).filter(|_| glides || goes && view == 0)).collect();
            let number = |aims, part: usize| {
                Number::glide(aims, |view| was.get(view).copied().flatten().map(|was| was[part]), slide, now)
            };
            let (x, y, scale) = (number(x, 0), number(y, 1), number(scale, 2));
            // One that the desktop gave its place touches an edge or a neighbour. Another keeps its size while it is
            // dragged.
            let whole = part != Part::None && !self.play;
            let placed = self.layout.is_placed(id);
            let (node, inside, minimized, goes) = match known {
                Some(shown) => {
                    if (shown.workspace, shown.layer, shown.output) != (on, layer, output) {
                        scene.reparent(shown.node, parent);
                    }
                    (shown.node, shown.inside, shown.minimized, shown.goes)
                }
                None => {
                    let bare = || Node::new(Rect::default(), Content::None);
                    let Some(node) = scene.insert(parent, bare()) else { continue };
                    let Some(inside) = scene.insert(node, bare()) else { continue };
                    self.bare.push(id);
                    (node, inside, !self.layout.is_shown(id), false)
                }
            };
            let listed = window.standing.is_listed();
            let goes_on = was_here.filter(|_| part == Part::None);
            let by = goes_on.map_or((Motion::at(0.), Motion::at(0.)), |shown| shown.by);
            let shape = shape_of(&self.layout, id);
            let shown = Shown {
                node,
                inside,
                minimized,
                goes,
                output,
                workspace: on,
                layer,
                part,
                shape,
                size,
                picture,
                across,
                down,
                by,
                x,
                y,
                scale,
            };
            if let Some(node) = scene.node_mut(node) {
                let value = |number: &Number| number.value(follows.0, follows.1);
                node.rect = RectValue {
                    x: value(&shown.x),
                    y: value(&shown.y),
                    width: picture.width.into(),
                    height: picture.height.into(),
                };
                node.transform.origin = Point::default();
                node.transform.scale = value(&shown.scale);
                let in_strip = part == Part::Strip;
                // A stashed player still has its ordinary preview.
                let offset = |motion: Motion| {
                    if self.play && motion.target() != 0. {
                        Value::Shared { progress: self.overview, stops: vec![(0., motion), (1., Motion::at(0.))] }
                    } else {
                        Value::Own(motion)
                    }
                };
                node.transform.x =
                    if in_strip { space.strip.value(self.overview, plans.len()) } else { offset(shown.by.0) };
                node.transform.y = offset(shown.by.1);
                // Beside its workspace is another one then.
                node.confined = in_strip && (self.play || sliding);
                node.transform.stretch = (value(&shown.across), value(&shown.down));
                node.visible = desktop.is_some() || goes;
                node.snap = match node.snap {
                    _ if whole => Snap::Whole,
                    _ if placed => Snap::Edges,
                    Snap::SizeFrom { .. } => node.snap,
                    _ => Snap::Size,
                };
                let shows = |view| if view == 0 || listed { 1. } else { 0. };
                let shows = Number::new((0..plans.len()).map(|view| Aim::Fixed(shows(view))).collect());
                node.opacity = value(&shows);
            }
            stacks.entry(parent).or_default().push(node);
            self.windows.insert(id, shown);
        }
        for (parent, order) in stacks {
            scene.restack_all(parent, &order);
        }
        // What was in them has gone elsewhere.
        for space in gone {
            space.nodes.into_iter().chain([space.back]).for_each(|node| scene.remove(node));
        }
        if let Some(node) = scene.node_mut(screen.first) {
            node.visible = screen.spaces.is_empty();
        }
        for node in [screen.backdrop, screen.blurred].into_iter().chain(scene.children(screen.blurred).to_vec()) {
            if let Some(node) = scene.node_mut(node) {
                node.rect = Rect::new(0., 0., shape.0.width, shape.0.height).into();
            }
        }
    }

    /// The wallpaper of a workspace, which shows as much of itself as the overview has room for.
    fn lay_back(&self, scene: &mut Scene, space: &Space, (output, area): (Rect, Rect), plans: &[Plan]) {
        let whole = Rect::new(0., 0., output.width, output.height);
        let shown = |view: usize| {
            let front = plans[view].front;
            if view == 0 {
                return whole;
            }
            let area = Rect { x: area.x - output.x, y: area.y - output.y, ..area };
            let shown = whole.mapped(area, Rect { x: 0., y: 0., ..front });
            // Its edges and the workspace's are rounded to pixels apart, and nothing may be seen between them.
            Rect::new(shown.x - 1., shown.y - 1., shown.width + 2., shown.height + 2.)
        };
        let stops: Vec<_> = (0..plans.len()).map(|view| (view as f64, shown(view))).collect();
        let rect = if stops.len() == 1 { whole.into() } else { RectValue::shared(self.overview, &stops) };
        for child in scene.children(space.back).to_vec() {
            if let Some(node) = scene.node_mut(child) {
                node.rect = rect.clone();
            }
        }
        let radius = plans.iter().enumerate().map(|(view, plan)| {
            let share = plan.front.width / plans.get(1).map_or(1., |plan| plan.front.width.max(1.));
            Aim::Fixed(if view == 0 { 0. } else { RADIUS * share })
        });
        let radius = Number::new(radius.collect()).value(self.overview, self.overview);
        if let Some(node) = scene.node_mut(space.back) {
            node.radius = Corners::<f64>::from(0.).map(|_| radius.clone());
        }
    }

    /// The node that the windows of a workspace are in, unless they are over the panel.
    pub(crate) fn windows_of(&self, workspace: WorkspaceId) -> Option<NodeId> {
        let mut spaces = self.screens.values().flat_map(|screen| &screen.spaces);
        spaces.find(|space| space.id == workspace).map(|space| space.nodes[0])
    }

    /// The nodes whose children are the wallpaper: one of each workspace, one for an output without any, and the blurred
    /// one behind them.
    pub(super) fn holders(&self, output: OutputId) -> Vec<NodeId> {
        let screen = self.screens.get(&output).into_iter();
        let holders = |screen: &Screen| [screen.first, screen.blurred];
        screen.flat_map(|screen| screen.spaces.iter().map(|space| space.back).chain(holders(screen))).collect()
    }

    /// Whether the wallpaper in this node is the blurred one.
    pub(super) fn is_blurred(&self, holder: NodeId) -> bool {
        self.screens.values().any(|screen| screen.blurred == holder)
    }

    /// Has so much of the blurred wallpaper come with the overview, from 0 to 1.
    pub(super) fn show_blurred(&self, scene: &mut Scene, strength: f64) {
        for screen in self.screens.values() {
            if let Some(node) = scene.node_mut(screen.blurred) {
                let stops = vec![(0., Motion::at(0.)), (1., Motion::at(WALLPAPER * strength))];
                node.opacity = Value::Shared { progress: self.overview, stops };
            }
        }
    }

    /// Whether everything is where the overview and the switches have it.
    pub(super) fn is_settled(&self, time: Time) -> bool {
        let spaces = self.screens.values().flat_map(|screen| &screen.spaces);
        let spaces = spaces.flat_map(|space| {
            let Place { x, y, width, height, scale } = &space.place;
            [x, y, width, height, scale]
        });
        let mut strips = self.screens.values().flat_map(|screen| &screen.spaces);
        self.windows.values().all(|shown| shown.is_settled(time))
            && spaces.into_iter().all(|number| number.is_settled(time))
            && strips.all(|space| space.strip.is_settled(time))
    }

    /// The strips that were sent somewhere since the last time, with how far they are from it.
    pub(crate) fn strips_sent(&mut self) -> Vec<(WorkspaceId, Offset)> {
        let spaces = self.screens.values_mut().flat_map(|screen| &mut screen.spaces);
        spaces.filter_map(|space| space.strip.begins().then_some((space.id, space.strip))).collect()
    }

    /// How far a strip is from its place.
    pub(crate) fn strip_offset(&self, workspace: WorkspaceId) -> Option<Offset> {
        let mut spaces = self.screens.values().flat_map(|screen| &screen.spaces);
        spaces.find(|space| space.id == workspace).map(|space| space.strip)
    }

    /// Fingers have a strip with its view here. Nothing else is laid out for that.
    pub(crate) fn hold_strip(&mut self, scene: &mut Scene, workspace: WorkspaceId, shown: f64) {
        let views = if self.play { 3 } else { 1 };
        let overview = self.overview;
        let mut spaces = self.screens.values_mut().flat_map(|screen| &mut screen.spaces);
        let space = spaces.find(|space| space.id == workspace);
        let Some((space, now)) = space.zip(self.layout.strip(workspace)) else { return };
        let strip = &mut space.strip;
        strip.hold(now, shown);
        let value = strip.value(overview, views);
        for shown in self.windows.values().filter(|shown| shown.workspace == workspace && shown.part == Part::Strip) {
            if let Some(node) = scene.node_mut(shown.node) {
                node.transform.x = value.clone();
            }
        }
    }

    /// The next time that everything is laid out it goes to its place from there.
    pub(crate) fn let_strip_go(&mut self, workspace: WorkspaceId, now: Time, release: Release) {
        let mut spaces = self.screens.values_mut().flat_map(|screen| &mut screen.spaces);
        if let Some(space) = spaces.find(|space| space.id == workspace) {
            space.strip.let_go(now, release);
        }
    }

    /// With reduced motion, the outputs that do not show their workspace yet.
    pub(super) fn behind(&self, scene: &Scene) -> Vec<OutputId> {
        let screens = self.screens.iter().filter(|(_, screen)| self.still && !screen.held);
        let behind = screens.filter(|(output, screen)| {
            let active = self.layout.active_workspace(**output);
            let at = screen.spaces.iter().position(|space| Some(space.id) == active);
            let slide = scene.progress(screen.slide).map(Motion::target);
            at.zip(slide).is_some_and(|(at, slide)| at as f64 != slide)
        });
        behind.map(|(output, _)| *output).collect()
    }

    /// The direction a new gesture on this output follows.
    pub(crate) fn vertical(&self, output: OutputId) -> bool {
        self.layout.active_workspace(output).is_some_and(|id| self.layout.vertical(id))
    }

    /// From one workspace to the next on an output, as it is shown at rest.
    pub(super) fn step(&self, output: OutputId) -> f64 {
        let active = self.layout.active_workspace(output);
        let plan = active.map(|active| Plan::new(&self.layout, output, self.view, active, self.vertical(output)));
        // Over the app grid all workspaces are in the picture, and the smallest step is that of their row.
        plan.map_or(1., |plan| plan.step.unwrap_or(plan.front.width).max(1.))
    }

    /// The place of a window's preview for something that goes with it: a node like that of its workspace, and in it the
    /// point at a share of the way across and down. Dialogs that are attached to the window are part of the preview.
    pub(crate) fn beside_window(
        &self,
        window: WindowId,
        across: f64,
        down: f64,
        now: Time,
    ) -> Option<(Node, RectValue)> {
        let shown = self.windows.get(&window)?;
        let screen = self.screens.get(&shown.output)?;
        let space = screen.spaces.iter().find(|space| space.id == shown.workspace)?;
        let follows = (self.overview, screen.slide);
        let mut frame = Node::new(Rect::default(), Content::None);
        space.place.write(&mut frame, follows);
        let (own, all) = (self.layout.window(window)?.rect, self.layout.extent(window)?);
        let value = |start: &Number, way: f64| start.plus(&shown.scale, way, now).value(follows.0, follows.1);
        let x = value(&shown.x, all.x - own.x + across * all.width);
        let y = value(&shown.y, all.y - own.y + down * all.height);
        Some((frame, RectValue { x, y, width: 0.0.into(), height: 0.0.into() }))
    }
}

impl Screen {
    pub(super) fn order(&self) -> Vec<WorkspaceId> {
        self.spaces.iter().map(|space| space.id).collect()
    }

    /// A place between the workspaces shown as one between those that the shell knows.
    pub(super) fn known_at(&self, at: f64) -> f64 {
        let last = self.spaces.len().saturating_sub(1);
        let known = |i: usize| {
            let id = self.spaces.get(i).map(|space| space.id);
            self.known.iter().position(|other| Some(*other) == id).map_or(i as f64, |i| i as f64)
        };
        let below = (at.max(0.) as usize).min(last);
        let (from, to) = (known(below), known((below + 1).min(last)));
        if at < 0. || below == last { from + at - below as f64 } else { from + (to - from) * (at - below as f64) }
    }
}

/// Where a workspace is in each view. One that the layout has given up is beside the others until it is gone.
fn place(plans: &[Plan], id: WorkspaceId, index: f64, count: usize, was: Option<&Place>) -> Place {
    let aims = |of: &dyn Fn(usize, &Plan) -> Aim| -> Number {
        Number::new(plans.iter().enumerate().map(|(view, plan)| of(view, plan)).collect())
    };
    let x = |view: usize, plan: &Plan| match plan.step {
        Some(_) if plan.vertical => Aim::Fixed(plan.front.x),
        Some(step) => Aim::row(count, |at| plan.front.x + (index - at) * step),
        None => {
            let known = plan.spaces.get(&id).map(|rect| Aim::Fixed(rect.x));
            known.or_else(|| was?.x.aim(view).cloned()).unwrap_or(Aim::Fixed(plan.front.x))
        }
    };
    let scale = |_: usize, plan: &Plan| {
        if plan.beside == 1. {
            return Aim::Fixed(1.);
        }
        Aim::row(count, |at| 1. - (1. - plan.beside) * (index - at).abs().min(1.))
    };
    Place {
        x: aims(&x),
        y: aims(&|_, plan| match plan.step {
            Some(step) if plan.vertical => Aim::row(count, |at| plan.front.y + (index - at) * step),
            _ => Aim::Fixed(plan.front.y),
        }),
        width: aims(&|_, plan| Aim::Fixed(plan.front.width)),
        height: aims(&|_, plan| Aim::Fixed(plan.front.height)),
        scale: aims(&scale),
    }
}

impl Space {
    fn new(scene: &mut Scene, screen: &Screen, id: WorkspaceId, place: Place, overview: ProgressId) -> Option<Self> {
        let mut insert = |layer: Layer, node| scene.insert(screen.layers[layer as usize], node);
        let plain = || Node::new(Rect::default(), Content::None);
        let [windows, fullscreen, over] = WINDOW_LAYERS.map(|layer| insert(layer, plain()));
        let back = insert(Layer::Background, Node { clip: true, shadows: vec![shadow(overview)], ..plain() });
        let space = Self { id, nodes: [windows?, fullscreen?, over?], back: back?, place, strip: Offset::default() };
        // The same pictures as behind an output without a workspace.
        for node in scene.children(screen.first).to_vec() {
            if let Some(node) = scene.node(node).cloned() {
                scene.insert(space.back, node);
            }
        }
        Some(space)
    }
}

//! An activation has one source. Only its window may take over the lifted picture.

mod origin;

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_layout::{Point, Rect, View, WindowId};
use dwerg_protocol::origin::server::dwerg_open_origin_v1::DwergOpenOriginV1;
use dwerg_scene::{Color, Content, ContentId, Node, NodeId, ProgressId, RectValue, Shadow, Snap, Transform, Value};
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::Serial,
};

use crate::{State, TimerId, desktop::Layer, shell::rests_at};

const WAIT: Duration = Duration::from_millis(1500);
const FADE: Style = Style::new(120, Curve::EaseOutQuad);

#[derive(Default)]
pub(crate) struct Preview {
    pub press: Option<(WlSurface, Serial)>,
    prepared: Option<Source>,
    waiting: Option<Waiting>,
    open: BTreeMap<WindowId, Viewer>,
    returning: Vec<Return>,
}

#[derive(Clone)]
struct Source {
    surface: WlSurface,
    part: Rect,
    radius: f64,
}

struct Origin {
    object: DwergOpenOriginV1,
    token: String,
    source: Source,
}

struct Waiting {
    origin: Option<Origin>,
    window: Option<WindowId>,
    expires: TimerId,
    icons: Vec<NodeId>,
}

struct Viewer {
    origin: Origin,
    over_search: bool,
    flight: Option<Flight>,
}

struct Flight {
    progress: ProgressId,
    edges: [Motion; 4],
    icons: Vec<NodeId>,
    travels: bool,
}

struct Return {
    node: NodeId,
    under: Option<NodeId>,
    parts: Vec<NodeId>,
    pictures: Vec<ContentId>,
    flight: Flight,
}

impl Preview {
    pub fn new(display: &DisplayHandle) -> Self {
        origin::register(display);
        Self::default()
    }

    pub fn hidden(&self) -> impl Iterator<Item = NodeId> + '_ {
        let waiting = self.waiting.iter().flat_map(|w| &w.icons);
        let growing = self.open.values().filter_map(|v| v.flight.as_ref()).flat_map(|f| &f.icons);
        let leaving = self.returning.iter().flat_map(|r| r.flight.icons.iter().chain(&r.parts).chain([&r.node]));
        waiting.chain(growing).chain(leaving).copied()
    }
}

struct Icon {
    place: Rect,
    radius: f64,
    content: Content,
}

fn edges(rect: Rect) -> [f64; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

fn blend(progress: ProgressId, from: f64, to: f64) -> Value {
    Value::Shared { progress, stops: vec![(0., Motion::at(from)), (1. / 3., Motion::at(to))] }
}

impl State {
    fn preview_icon(&self, source: &Source) -> Option<Icon> {
        let surface = &source.surface;
        if !surface.is_alive() || self.is_locked() {
            return None;
        }
        let (laid, own) = self.surfaces.laid(surface);
        let picture = laid.get(own?)?;
        let size = Rect::new(0., 0., picture.rect.width, picture.rect.height);
        let r = source.part;
        let (x, y) = (r.x.max(0.), r.y.max(0.));
        let width = (r.x + r.width).min(size.width) - x;
        let height = (r.y + r.height).min(size.height) - y;
        if width <= 0. || height <= 0. || width.max(height) > 512. {
            return None;
        }
        let crop = Rect::new(x, y, width, height);
        let place = if let Some(window) = self.xdg.window(surface) {
            if !self.desktop.layout().is_visible(window) || self.desktop.has_overview() {
                return None;
            }
            let at = self.surface_corner(surface)?;
            Rect { x: at.x + x, y: at.y + y, ..crop }
        } else {
            if self.desktop.view() == View::Desktop {
                return None;
            }
            self.shell_part(surface, crop)?
        };
        if !self.desktop.layout().outputs().any(|output| output.rect.meets(place)) {
            return None;
        }
        let source_rect = crop.mapped(size, picture.source);
        Some(Icon {
            place,
            radius: source.radius.clamp(0., width.min(height) / 2.),
            content: Content::Picture { id: picture.content, source: source_rect.into() },
        })
    }

    fn lift_icon(&mut self, icon: &Icon, flight: Option<&Flight>) -> Vec<NodeId> {
        if self.settings.motion.reduced {
            return Vec::new();
        }
        let mut nodes = Vec::new();
        for output in self.desktop.layout().outputs() {
            let Some(parent) = self.desktop.layer(output.id, Layer::Drag) else { continue };
            let mut node = Node::new(icon.place, icon.content.clone());
            node.snap = Snap::Off;
            node.radius = icon.radius.into();
            node.shadows =
                vec![Shadow { offset: 4., blur: 12., spread: 0., color: Color::from_argb(0x6600_0000) }.into()];
            let mut bounds = edges(icon.place).map(Motion::at);
            if let Some(flight) = flight {
                node.opacity = blend(flight.progress, 1., 0.);
                bounds = flight.edges;
            }
            let [mut x, mut y, width, height] = bounds;
            x.shift(-output.rect.x);
            y.shift(-output.rect.y);
            node.rect =
                RectValue { x: Value::Own(x), y: Value::Own(y), width: Value::Own(width), height: Value::Own(height) };
            nodes.extend(self.scene.insert(parent, node));
        }
        nodes
    }

    fn clear_icons(&mut self, nodes: Vec<NodeId>) {
        for node in nodes {
            self.scene.remove(node);
        }
        self.redraw_all();
    }

    fn stop_waiting(&mut self) {
        if let Some(wait) = self.preview.waiting.take() {
            self.cancel(wait.expires);
            self.clear_icons(wait.icons);
            if let Some(origin) = wait.origin.filter(|o| o.object.is_alive()) {
                origin.object.done();
            }
        }
    }

    fn wait_for_preview(&mut self, origin: Option<Origin>, icon: Option<Icon>) {
        self.stop_waiting();
        let expires = self.after(WAIT, State::stop_waiting);
        let icons = icon.map_or_else(Vec::new, |icon| self.lift_icon(&icon, None));
        self.preview.waiting = Some(Waiting { origin, window: None, expires, icons });
        self.redraw_all();
    }

    pub(crate) fn preview_key(&mut self, key: u32) {
        if self.drags() || self.is_locked() || self.held_modifiers() != Default::default() {
            return;
        }
        if key == 28 && self.preview_focus().is_some() && self.preview_focus() == self.keyboard_focus() {
            self.show(View::Desktop);
        }
        if key == 57
            && self.preview.waiting.is_none()
            && let Some(source) = &self.preview.prepared
            && self.keyboard_focus().as_ref() == Some(&source.surface)
            && let Some(icon) = self.preview_icon(source)
        {
            self.wait_for_preview(None, Some(icon));
        }
    }

    pub(crate) fn activate_preview(&mut self, token: &str, window: WindowId) {
        if let Some(waiting) = &mut self.preview.waiting
            && waiting.origin.as_ref().is_some_and(|origin| origin.token == token)
        {
            waiting.window = Some(window);
        }
    }

    pub(crate) fn over_search(&self, id: WindowId) -> bool {
        self.preview.open.get(&id).is_some_and(|viewer| viewer.over_search)
    }

    pub(crate) fn stack_returning(&mut self) {
        for left in &self.preview.returning {
            self.scene.restack(left.node, left.under);
            for &part in &left.parts {
                self.scene.restack(part, None);
            }
        }
    }

    pub(crate) fn preview_focus(&self) -> Option<WlSurface> {
        let id = self.desktop.layout().focus()?;
        self.preview.open.get(&id).filter(|v| v.over_search)?;
        self.xdg.surface(id).cloned()
    }

    pub(crate) fn open_preview(&mut self, id: WindowId) -> bool {
        if self.preview.waiting.as_ref().and_then(|w| w.window) != Some(id) {
            return false;
        }
        let Some(mut wait) = self.preview.waiting.take() else { return false };
        self.cancel(wait.expires);
        self.clear_icons(wait.icons);
        let Some(origin) = wait.origin.take() else { return false };
        let over_search = self.shell_output(&origin.source.surface).is_some() && self.desktop.view() != View::Desktop;
        if over_search
            && let Some(on) = self.window_output(id)
            && let Some(layer) = self.desktop.layer(on, Layer::Popup)
            && let Some(rect) = self.outputs.rect(on)
        {
            self.desktop.lift(&mut self.scene, id, layer, rect);
            if let Some(node) = self.window_node(id).and_then(|node| self.scene.node_mut(node)) {
                node.visible = true;
                node.opacity = 1.0.into();
            }
        }
        self.preview.open.insert(id, Viewer { origin, over_search, flight: None });
        self.refresh_focus();
        true
    }

    // Start at presentation time. Using the map time here loses a different piece of the spring on every refresh rate.
    pub(crate) fn preview_frame(&mut self, now: Time) {
        if self.preview.open.is_empty() {
            return;
        }
        let pending =
            self.preview.open.iter().filter_map(|(&id, v)| v.flight.is_none().then_some(id)).collect::<Vec<_>>();
        for id in pending {
            let Some(inside) = self.window_inside(id) else { continue };
            let Some(rect) = self.desktop.layout().window(id).map(|w| w.rect) else { continue };
            let icon = self.preview_icon(&self.preview.open[&id].origin.source);
            let travels = !self.settings.motion.reduced && icon.is_some();
            let start = icon.as_ref().filter(|_| travels).map_or(rect, |i| i.place);
            let mut flight = Flight {
                progress: self.scene.add_progress(Motion::at(0.)),
                edges: edges(start).map(Motion::at),
                icons: Vec::new(),
                travels,
            };
            self.fly_preview(&mut flight, now, inside, rect, icon, false);
            if let Some(viewer) = self.preview.open.get_mut(&id) {
                viewer.flight = Some(flight);
            }
        }
    }

    fn fly_preview(
        &mut self,
        flight: &mut Flight,
        now: Time,
        inside: NodeId,
        rect: Rect,
        icon: Option<Icon>,
        back: bool,
    ) {
        let Some(progress) = self.scene.progress_mut(flight.progress) else { return };
        let target = if back { 0. } else { 1. };
        if flight.travels {
            progress.pull(now, target, Spring::MOVE)
        } else {
            progress.to(now, target, FADE)
        }
        let opacity = *progress;
        let to = icon.as_ref().filter(|_| back && flight.travels).map_or(rect, |i| i.place);
        if flight.travels {
            for (edge, value) in flight.edges.iter_mut().zip(edges(to)) {
                edge.pull(now, value, Spring::MOVE);
            }
        }
        if let Some(node) = self.scene.node_mut(inside) {
            let [mut x, mut y, width, height] = flight.edges;
            x.shift(-rect.x);
            y.shift(-rect.y);
            node.rect = Rect::new(0., 0., rect.width, rect.height).into();
            node.transform = Transform {
                origin: Point::default(),
                x: Value::Own(x),
                y: Value::Own(y),
                stretch: (scaled(width, rect.width, now), scaled(height, rect.height, now)),
                ..Default::default()
            };
            node.opacity = if flight.travels { blend(flight.progress, 0., 1.) } else { Value::Own(opacity) };
        }
        if flight.travels
            && let Some(icon) = icon
        {
            flight.icons = self.lift_icon(&icon, Some(flight));
        }
    }

    pub(crate) fn close_preview(&mut self, id: WindowId, root: &WlSurface) -> bool {
        if self.preview.waiting.as_ref().and_then(|w| w.window) == Some(id) {
            self.stop_waiting();
        }
        let Some(viewer) = self.preview.open.remove(&id) else { return false };
        self.desktop.forget_lifted(id);
        if viewer.origin.object.is_alive() {
            viewer.origin.object.done();
        }
        let Some(mut flight) = viewer.flight else { return true };
        self.clear_icons(std::mem::take(&mut flight.icons));
        let icon = self.preview_icon(&viewer.origin.source);
        let window = self.desktop.layout().window(id).filter(|_| self.desktop.layout().is_visible(id));
        let Some(rect) = window.map(|w| w.rect) else {
            self.scene.remove_progress(flight.progress);
            return false;
        };
        let Some((node, inside, under)) = self.desktop.leave(&self.scene, id) else {
            self.scene.remove_progress(flight.progress);
            return false;
        };
        let mut pictures = self.leave_tree(root);
        pictures.extend(self.leave_bar(id));
        let now = self.moment();
        if flight.edges.iter().all(|edge| edge.is_settled(now)) {
            flight.edges = edges(rect).map(Motion::at);
        }
        if flight.travels && (icon.is_none() || self.settings.motion.reduced) {
            flight.travels = false;
            if let Some(progress) = self.scene.progress_mut(flight.progress) {
                progress.jump((progress.sample(now).value * 3.).clamp(0., 1.));
            }
            for edge in &mut flight.edges {
                edge.jump(edge.sample(now).value);
            }
        }
        self.fly_preview(&mut flight, now, inside, rect, icon, true);
        let ends = rests_at(now, |at| {
            flight.edges.iter().all(|edge| edge.is_settled(at))
                && self.scene.progress(flight.progress).is_none_or(|p| p.is_settled(at))
        });
        let parts = self.desktop.leave_spread(id);
        self.preview.returning.push(Return { node, under, parts, pictures, flight });
        self.at(ends, move |state| {
            let Some(i) = state.preview.returning.iter().position(|r| r.node == node) else { return };
            let left = state.preview.returning.swap_remove(i);
            for part in left.parts {
                state.scene.remove(part);
            }
            state.scene.remove(node);
            state.scene.remove_progress(left.flight.progress);
            state.clear_icons(left.flight.icons);
            for picture in left.pictures {
                state.remove_picture(picture);
            }
        });
        true
    }
}

fn scaled(motion: Motion, length: f64, now: Time) -> Value {
    let length = length.max(1.);
    if motion.is_settled(now) {
        return (motion.target() / length).into();
    }
    let at = motion.sample(now);
    let mut scale = Motion::at(at.value / length);
    scale.release(
        now,
        dwerg_anim::Release { target: motion.target() / length, speed: at.speed / length, spring: Spring::MOVE },
    );
    Value::Own(scale)
}

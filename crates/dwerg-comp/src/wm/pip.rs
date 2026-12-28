//! A small player belongs to a corner of the work area. The layout always has an accessible
//! rectangle for it. Only the scene travels past the edge, so a hidden player can still be
//! selected in the overview and never migrates to another display by accident.

use std::collections::BTreeMap;

use dwerg_anim::{Motion, Release, Spring};
use dwerg_layout::{Command, Displays, Edges, Level, OutputId, Point, Rect, Size, View, WindowId};
use dwerg_scene::{Color, Content, Material, Node, NodeId, Shadow, Value};
use resvg::tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::{
    State,
    desktop::{Layer, Pixels},
    seat::Holder,
    surface::root_of,
};

const GAP: f64 = 16.;
const TAB: f64 = 32.;
const HEIGHT: f64 = 88.;
const CLEAR: f64 = 40.;
const SLOP: f64 = 10.;
const FLICK: f64 = 900.;
const SPRING: Spring = Spring::lasting(0.35);

#[derive(Default)]
pub(super) struct Players {
    windows: BTreeMap<WindowId, Player>,
    last: Option<Corner>,
    placing: bool,
}

struct Player {
    corner: Corner,
    aspect: f64,
    tab: Option<Tab>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Corner {
    right: bool,
    bottom: bool,
}

const CORNERS: [Corner; 4] = [
    Corner { right: true, bottom: true },
    Corner { right: false, bottom: true },
    Corner { right: true, bottom: false },
    Corner { right: false, bottom: false },
];

impl Corner {
    fn place(self, area: Rect, size: Size) -> Rect {
        let start = |low: f64, length: f64, side: f64, far: bool| {
            let room = (length - side).max(0.);
            let gap = GAP.min(room / 2.);
            (low + if far { room - gap } else { gap }).round()
        };
        Rect::new(
            start(area.x, area.width, size.width, self.right),
            start(area.y, area.height, size.height, self.bottom),
            size.width,
            size.height,
        )
    }

    fn direction(self) -> f64 {
        if self.right { 1. } else { -1. }
    }
}

struct Tab {
    node: NodeId,
    output: OutputId,
    screen: Rect,
    rect: Rect,
}

impl State {
    pub(crate) fn is_player(&self, id: WindowId) -> bool {
        self.wm.players.windows.contains_key(&id)
    }

    pub(super) fn fit_player(&mut self, id: WindowId, suspended: bool) {
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id) else { return };
        if suspended || window.parent.is_some() || !window.state.sticky || window.state.level == Level::Normal {
            return self.forget_player(id);
        }
        let Some(output) = self.window_output(id) else { return self.forget_player(id) };
        let Some(screen) = layout.output(output) else { return };
        let (area, screen, rect) = (screen.beside_bar(), screen.rect, window.rect);
        if self.wm.players.placing || self.is_in_hand(id) || layout.is_held(id) || self.pulled_size(id).is_some() {
            return;
        }
        if rect.width <= 0. || rect.height <= 0. || rect.width > area.width || rect.height > area.height {
            return self.forget_player(id);
        }
        let aspect = rect.width / rect.height;
        if !self.is_player(id) {
            let free = |corner: &Corner| {
                !self
                    .wm
                    .players
                    .windows
                    .iter()
                    .any(|(other, player)| player.corner == *corner && self.window_output(*other) == Some(output))
            };
            let corner =
                self.wm.players.last.filter(free).or_else(|| CORNERS.into_iter().find(free)).unwrap_or(CORNERS[0]);
            self.wm.players.windows.insert(id, Player { corner, aspect, tab: None });
        }
        let Some(player) = self.wm.players.windows.get_mut(&id) else { return };
        // Keep the original ratio across whole-pixel resizes. A different video can change it.
        if (rect.height * player.aspect - rect.width).abs() > player.aspect.max(1.) + 0.5 {
            player.aspect = aspect;
        }
        let player = &self.wm.players.windows[&id];
        let target = player.corner.place(area, rect.size());
        if let Some(tab) = &player.tab
            && (tab.output != output
                || tab.screen != screen
                || tab.rect != target
                || !layout.is_visible(id)
                || !self.outer_edge(screen, player.corner.right))
        {
            self.restore_player(id);
        }
        if target != rect {
            self.wm.players.placing = true;
            self.apply_for_an_app(Command::SetRect { window: id, rect: target });
            self.wm.players.placing = false;
        }
    }

    fn outer_edge(&self, screen: Rect, right: bool) -> bool {
        let edge = screen.x + if right { screen.width } else { -1. };
        !self.desktop.layout().outputs().any(|output| {
            let other = output.rect;
            other.x <= edge
                && edge < other.x + other.width
                && other.y < screen.y + screen.height
                && screen.y < other.y + other.height
        })
    }

    pub(super) fn forget_player(&mut self, id: WindowId) {
        if let Some(player) = self.wm.players.windows.remove(&id) {
            if let Some(tab) = player.tab {
                self.remove_tab(tab);
            }
            self.desktop.send(&mut self.scene, id, (Motion::at(0.), Motion::at(0.)));
        }
    }

    pub(crate) fn player_at(&self, at: Point) -> Option<WindowId> {
        if self.wm.players.windows.is_empty()
            || self.is_modal()
            || self.desktop.view() != View::Desktop
            || self.has_window()
            || self.drags()
        {
            return None;
        }
        let (surface, _) = self.under(at)?;
        let id = self.xdg.window(&root_of(&surface))?;
        self.is_player(id).then_some(id)
    }

    pub(crate) fn drag_player(&mut self, id: WindowId, holder: Holder, from: Point, to: Point) {
        if (to.x - from.x).hypot(to.y - from.y) <= SLOP || !self.is_player(id) || self.drags() || self.has_window() {
            return;
        }
        // There is no client hit map for video controls. Leave the transport strip to the app,
        // including drags that start on the seek bar and then leave the window.
        let Some((output, [_, y, _, height])) = self.desktop.frame(&self.scene, id, self.now()) else { return };
        let Some(screen) = self.outputs.rect(output) else { return };
        let controls = 64_f64.min(0.45 * height.value);
        if from.y < screen.y + y.value + height.value - controls {
            self.take_window(id, None, holder, from);
        }
    }

    /// Take it where the hand saw it, even halfway through another throw.
    pub(super) fn catch_player(&mut self, id: WindowId) {
        if !self.is_player(id) {
            return;
        }
        let Some((output, [x, y, ..])) = self.desktop.frame(&self.scene, id, self.now()) else { return };
        let Some(screen) = self.outputs.rect(output) else { return };
        let Some(rect) = self.desktop.layout().window(id).map(|w| w.rect) else { return };
        self.desktop.send(&mut self.scene, id, (Motion::at(0.), Motion::at(0.)));
        let rect = Rect { x: (screen.x + x.value).round(), y: (screen.y + y.value).round(), ..rect };
        self.apply(Command::SetRect { window: id, rect });
    }

    pub(super) fn land_player(&mut self, id: WindowId, at: Point, speed: (f64, f64)) -> Option<(Rect, bool)> {
        if !self.is_player(id) {
            return None;
        }
        let window = self.desktop.layout().window(id)?;
        let screen = self.desktop.layout().output(self.output_at(at)?)?;
        let (area, screen, rect) = (screen.beside_bar(), screen.rect, window.rect);
        let centre = rect.center();
        let x = centre.x + speed.0 * 0.22;
        let y = centre.y + speed.1 * 0.22;
        let corner = Corner { right: x >= area.center().x, bottom: y >= area.center().y };
        let edge = screen.x + if corner.right { screen.width } else { 0. };
        let past = |x: f64| (x - edge) * corner.direction();
        let pushed = past(at.x) >= -2. && past(centre.x) + rect.width / 2. > 0.;
        let flicked = past(x) >= 0. && (past(centre.x) >= 0. || speed.0 * corner.direction() >= FLICK);
        let hide = (pushed || flicked) && self.outer_edge(screen, corner.right);
        self.wm.players.windows.get_mut(&id)?.corner = corner;
        if !hide {
            self.wm.players.last = Some(corner);
        }
        Some((rect, hide))
    }

    pub(super) fn settle_player(&mut self, id: WindowId, from: Rect, hide: bool, speed: (f64, f64)) {
        let Some(player) = self.wm.players.windows.get(&id) else { return };
        let Some(output) = self.window_output(id) else { return };
        let Some(screen) = self.outputs.rect(output) else { return };
        let Some(rect) = self.desktop.layout().window(id).map(|w| w.rect) else { return };
        let corner = player.corner;
        let mut offset = Point::default();
        if hide
            && self.outer_edge(screen, corner.right)
            && let Some(tab) = self.make_tab(id, output, screen, rect, corner, from.center().y)
        {
            offset.y = from.y - rect.y;
            offset.x = if corner.right {
                screen.x + screen.width + CLEAR - rect.x
            } else {
                screen.x - CLEAR - rect.width - rect.x
            };
            if let Some(player) = self.wm.players.windows.get_mut(&id) {
                player.tab = Some(tab);
            }
            self.focus_beside_player();
        }
        self.send_player(id, Point::new(from.x - rect.x, from.y - rect.y), offset, speed);
    }

    pub(super) fn stashed(&self, id: WindowId) -> bool {
        self.wm.players.windows.get(&id).is_some_and(|player| player.tab.is_some())
    }

    /// The layout keeps the player available to the overview, including in its focus history.
    /// If closing another window brought that history back to a tab, skip over it.
    pub(crate) fn focus_beside_player(&mut self) {
        let layout = self.desktop.layout();
        if layout.focus().is_some_and(|id| self.stashed(id)) {
            let together = layout.rules().displays == Displays::Together;
            let next = layout
                .used()
                .filter(|w| together || self.window_output(w.id) == layout.output_in_use())
                .filter(|w| w.standing.takes_focus() && layout.is_visible(w.id) && !self.stashed(w.id))
                .last()
                .map(|w| w.id);
            self.apply(Command::Focus(next));
        }
    }

    fn send_player(&mut self, id: WindowId, by: Point, offset: Point, speed: (f64, f64)) {
        let motion = |start, target, speed: f64| {
            if self.settings.motion.reduced {
                return Motion::at(target);
            }
            let mut motion = Motion::at(start);
            motion.release(self.now(), Release { target, speed: speed.clamp(-3200., 3200.), spring: SPRING });
            motion
        };
        let by = (motion(by.x, offset.x, speed.0), motion(by.y, offset.y, speed.1));
        self.desktop.send(&mut self.scene, id, by);
        self.refresh_pointer();
        self.redraw_all();
    }

    pub(crate) fn restore_player(&mut self, id: WindowId) -> bool {
        let Some(tab) = self.wm.players.windows.get_mut(&id).and_then(|p| p.tab.take()) else { return false };
        self.remove_tab(tab);
        let Some((output, [x, y, ..])) = self.desktop.frame(&self.scene, id, self.now()) else { return true };
        let Some(screen) = self.outputs.rect(output) else { return true };
        let Some(window) = self.desktop.layout().window(id) else { return true };
        let by = Point::new(screen.x + x.value - window.rect.x, screen.y + y.value - window.rect.y);
        self.send_player(id, by, Point::default(), (x.speed, y.speed));
        true
    }

    pub(crate) fn player_tab(&self, node: NodeId) -> Option<WindowId> {
        if self.wm.players.windows.is_empty() || self.desktop.view() != View::Desktop || self.is_modal() {
            return None;
        }
        self.wm.players.windows.iter().find_map(|(id, player)| (player.tab.as_ref()?.node == node).then_some(*id))
    }

    fn remove_tab(&mut self, tab: Tab) {
        let icon = self.scene.children(tab.node).first().and_then(|id| match self.scene.node(*id)?.content {
            Content::Picture { id, .. } => Some(id),
            _ => None,
        });
        self.scene.remove(tab.node);
        if let Some(icon) = icon {
            self.remove_picture(icon);
        }
    }

    fn make_tab(
        &mut self,
        id: WindowId,
        output: OutputId,
        screen: Rect,
        rect: Rect,
        corner: Corner,
        y: f64,
    ) -> Option<Tab> {
        let area = self.desktop.layout().output(output)?.beside_bar();
        let (left, right) = (area.x - screen.x, area.x + area.width - screen.x);
        let x = if corner.right { right - TAB } else { left };
        let y = (y - HEIGHT / 2.).clamp(area.y, area.y + (area.height - HEIGHT).max(0.)).round() - screen.y;
        let extra = if (corner.right && right == screen.width) || (!corner.right && left == 0.) { 14. } else { 0. };
        let inset = if corner.right { 0. } else { extra };
        let mut node = Node::new(Rect::new(x - inset, y, TAB + extra, HEIGHT), Content::None);
        node.input = true;
        node.radius = 14.0.into();
        node.material = Some(Material {
            color: Color::from_argb(0xd52a2a2e),
            blur: None,
            border: Some((Color::from_argb(0x40ffffff), 1.)),
        });
        node.shadows = vec![Shadow { offset: 3., blur: 14., spread: 0., color: Color::from_argb(0x48000000) }.into()];
        node.opacity = Value::Shared {
            progress: self.desktop.overview(),
            stops: vec![(0., Motion::at(1.)), (0.2, Motion::at(0.))],
        };
        if !self.settings.motion.reduced {
            let mut slide = Motion::at(TAB * corner.direction());
            slide.pull(self.now(), 0., SPRING);
            node.transform.x = Value::Own(slide);
        }
        let pixels = chevron(corner.right)?;
        let layer = self.desktop.layer(output, Layer::OverFullscreen)?;
        let node = self.scene.insert(layer, node)?;
        let gpu = self.window_gpu(id);
        self.upload_kept(gpu, pixels, move |state, icon| {
            let content = Content::Picture { id: icon, source: Rect::new(0., 0., 60., 60.).into() };
            let sign = Node::new(Rect::new(inset + 6., 34., 20., 20.), content);
            if state.scene.insert(node, sign).is_none() {
                state.remove_picture(icon);
            }
        });
        Some(Tab { node, output, screen, rect })
    }
}

fn chevron(right: bool) -> Option<Pixels> {
    let mut image = Pixmap::new(60, 60)?;
    let mut path = PathBuilder::new();
    let (a, b) = if right { (13., 7.) } else { (7., 13.) };
    path.move_to(a, 4.);
    path.line_to(b, 10.);
    path.line_to(a, 16.);
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 240);
    let stroke = Stroke { width: 3., line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    image.stroke_path(&path.finish()?, &paint, &stroke, Transform::from_scale(3., 3.), None);
    Some(Pixels { size: (60, 60), data: image.take() })
}

impl State {
    /// A corner follows the closest point on the player's diagonal. A single edge
    /// controls one dimension, and the other grows towards the centre of the screen.
    pub(super) fn player_size(&self, id: WindowId, from: Rect, sides: Edges, width: f64, height: f64) -> Option<Rect> {
        let player = self.wm.players.windows.get(&id)?;
        // Cancelling a pinch must also restore a client size outside our interactive limits.
        if width == from.width && height == from.height {
            return Some(from);
        }
        let aspect = player.aspect;
        let window = self.desktop.layout().window(id)?;
        let area = self.desktop.layout().output(self.window_output(id)?)?.beside_bar();
        let wanted = match (sides.left || sides.right, sides.top || sides.bottom) {
            (true, true) => (width * aspect + height) * aspect / (aspect * aspect + 1.),
            (false, _) => height * aspect,
            _ => width,
        };
        let least = window.min_size.width.max(window.min_size.height * aspect);
        let mut most = 0.6 * (area.width - 2. * GAP).min((area.height - 2. * GAP) * aspect);
        if let Some(max) = window.max_size {
            most = most.min(max.width).min(max.height * aspect);
        }
        let min = 200_f64.max(112. * aspect).min(most).max(least).max(1.);
        let width = wanted.clamp(min, most.max(min)).round();
        let height = (width / aspect).round().max(1.);
        let right = sides.left || !sides.right && player.corner.right;
        let bottom = sides.top || !sides.bottom && player.corner.bottom;
        let x = if right { from.x + from.width - width } else { from.x };
        let y = if bottom { from.y + from.height - height } else { from.y };
        Some(Rect::new(x, y, width, height))
    }

    pub(crate) fn pinch_player(&mut self, id: WindowId) -> bool {
        let Some(player) = self.wm.players.windows.get(&id) else { return false };
        if self.has_window() || self.drags() || self.is_modal() || self.wm.pull.is_some() {
            return false;
        }
        let sides = Edges { left: player.corner.right, right: !player.corner.right, ..Edges::default() };
        self.begin_pull(id, sides, Point::default())
    }

    pub(crate) fn scale_player(&mut self, id: WindowId, scale: f64) {
        if self.is_player(id) && !self.has_window() && self.pulled_size(id).is_some() && scale.is_finite() {
            self.scale_pull(scale);
        }
    }

    pub(crate) fn release_player(&mut self, id: WindowId, cancelled: bool) {
        if self.has_window() || self.pulled_size(id).is_none() {
            return;
        }
        if cancelled {
            self.pull_to(Point::default());
        }
        self.end_pull();
    }
}

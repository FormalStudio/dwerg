//! The desktop on its way out of focus behind the lock, and back (`docs/design/coming-and-going.md`). Everything follows a
//! few numbers for each output, which are 0 at the lock and 1 on the desktop, so a motion can turn round at any moment.
//!
//! The session is not shown as locked before the last frame of this, and gets no input from the first one on.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_scene::{Content, ContentId, Node, NodeId, ProgressId, Transform, Value};

use crate::{State, TimerId, desktop::Layer, shell::rests_at};

/// The wallpaper at the lock: how much larger and darker it is. Without one there is black.
const NEAR: f64 = 1.32;
const SHADE: f64 = 0.35;

#[derive(Clone, Copy, PartialEq)]
enum Arrival {
    Rise,
    Sides,
}

impl Arrival {
    fn current() -> Self {
        #[cfg(feature = "test-control")]
        if std::env::var("DWERG_FILM").is_ok_and(|name| name.ends_with("::sides")) {
            return Self::Sides;
        }
        Self::Rise
    }

    fn window(self, progress: ProgressId, place: Rect, on: Rect) -> Transform {
        let foot = Point::new(place.width / 2., place.height);
        let (size, across, down) = match self {
            Self::Rise => (0., 0., 0.08 * place.height),
            Self::Sides => {
                let x = place.center().x / on.width - 0.5;
                let bottom = place.center().y / on.height - 0.5;
                if bottom > x.abs() || x.abs() < 0.10 {
                    (0.54, 0., on.height - place.y - 0.46 * place.height)
                } else {
                    let edge = if x < 0. { -0.27 * place.width } else { on.width + 0.27 * place.width };
                    (0.54, edge - place.center().x, 0.12 * place.height)
                }
            }
        };
        // The inside node can still have the dimensions it opened at.
        Transform {
            origin: Point::default(),
            scale: along(progress, size, 1.),
            x: along(progress, across + foot.x * (1. - size), 0.),
            y: along(progress, down + foot.y * (1. - size), 0.),
            ..Transform::default()
        }
    }

    fn spacing(self, count: usize, comes: bool) -> Duration {
        let (gap, total) = match (self, comes) {
            (Self::Rise, true) => (78, 195),
            (Self::Sides, true) => (55, 155),
            (Self::Rise, false) => (41, 90),
            (Self::Sides, false) => (31, 80),
        };
        Duration::from_millis(gap.min(total / count.saturating_sub(1).max(1) as u64))
    }
}

const LEAVES: Duration = Duration::from_millis(320);
const LEAVE: Style = Style::new(320, Curve::EaseOutQuad);
const WINDOW_LEAVES: Spring = Spring::with_omega(17.);

/// Where nothing moves: the picture of the one goes over into that of the other. A film or a game has it sooner.
const OVER: Style = Style::new(200, Curve::EaseOutQuad);
const OVER_FULLSCREEN: Style = Style::new(150, Curve::EaseOutQuad);

/// The prompt of an accepted password goes this way.
const PROMPT: Style = Style::new(115, Curve::EaseOutQuad);
/// What the lock's process shows comes this way once the desktop is gone.
const LOCK_COMES: Style = Style::new(150, Curve::EaseOutQuad);

/// A spring by the time of one swing it would have without damping.
fn response(seconds: f64) -> Spring {
    Spring::with_omega(std::f64::consts::TAU / seconds)
}

/// Between a value at the lock and one on the desktop.
fn along(progress: ProgressId, lock: f64, desktop: f64) -> Value {
    Value::Shared { progress, stops: vec![(0., Motion::at(lock)), (1., Motion::at(desktop))] }
}

/// The windows are opaque for the first part of leaving, and for the last of coming.
const STACK: [(f64, f64); 2] = [(0., 0.), (0.94, 1.)];

/// What moves on one output.
struct Screen {
    output: OutputId,
    /// Set where nothing moves, and the paper is over everything.
    over: Option<Style>,
    /// Over the wallpapers of the workspaces.
    paper: NodeId,
    focus: ProgressId,
    bar: ProgressId,
    ink: ProgressId,
    /// How well the windows are seen, all of them as one picture.
    stack: ProgressId,
    /// Edge surfaces, including docks supplied by layer-shell.
    edges: Vec<NodeId>,
    /// The furthest first.
    windows: Vec<(NodeId, ProgressId)>,
}

/// A motion between the lock and the desktop.
pub(super) struct Passage {
    /// The desktop comes, and else it goes.
    comes: bool,
    screens: Vec<Screen>,
    /// What a lock showed that is over.
    left: Vec<(NodeId, Vec<ContentId>)>,
    ends: Option<TimerId>,
}

impl State {
    /// Whether an output still shows the desktop, though the session is locked already. One that came later does not.
    pub(crate) fn leaves(&self, output: OutputId) -> bool {
        let leaving = self.lock.passage.as_ref().filter(|passage| !passage.comes);
        leaving.is_some_and(|passage| passage.screens.iter().any(|screen| screen.output == output))
    }

    /// Whether any does.
    pub(crate) fn is_leaving(&self) -> bool {
        self.lock.passage.as_ref().is_some_and(|passage| !passage.comes)
    }

    /// Whether anybody could see it.
    pub(super) fn can_pass(&self) -> bool {
        !self.are_all_dark()
    }

    /// How an output changes over, if nothing is to move on it.
    fn changes_over(&self, output: OutputId) -> Option<Style> {
        let still = self.settings.motion.reduced || self.desktop.has_overview();
        let fullscreen = || self.has_fullscreen(output).then_some(OVER_FULLSCREEN);
        if still { Some(OVER) } else { fullscreen() }
    }

    /// The wallpaper as it is at the lock, or on its way there.
    fn lock_paper(&self, output: OutputId, focus: Option<ProgressId>) -> Option<Node> {
        let on = self.outputs.rect(output)?;
        let value = |lock: f64, desktop: f64| focus.map_or(lock.into(), |focus| along(focus, lock, desktop));
        let paper = self.blurred_paper(output, value(1., 0.));
        let shade = value(if paper.is_some() { SHADE } else { 1. }, 0.);
        let content = paper.unwrap_or(Content::Color(self.ground().into()));
        let transform = Transform {
            origin: if Arrival::current() == Arrival::Rise { Point::new(0.5, 0.08) } else { Point::new(0.5, 0.88) },
            scale: value(NEAR, 1.),
            ..Transform::default()
        };
        Some(Node { shade, transform, ..Node::new(Rect::new(0., 0., on.width, on.height), content) })
    }

    /// Hangs the wallpaper behind the lock's surfaces, where it is not there yet or has another size.
    pub(super) fn hang_lock_papers(&mut self) {
        if !self.is_locked() {
            return;
        }
        let outputs = self.outputs.ids();
        self.lock.papers.retain(|output, _| outputs.contains(output));
        for output in outputs {
            let hangs = self.lock.papers.get(&output).and_then(|node| self.scene.node(*node));
            let size = |rect: Rect| (rect.width, rect.height);
            if hangs.is_some_and(|node| Some(size(node.rect.at_rest())) == self.outputs.rect(output).map(size)) {
                continue;
            }
            let Some((layer, paper)) = self.desktop.layer(output, Layer::Lock).zip(self.lock_paper(output, None))
            else {
                continue;
            };
            let first = self.scene.children(layer).first().copied();
            let paper = Node { visible: !self.is_leaving(), ..paper };
            if let Some(node) = self.scene.insert(layer, paper) {
                self.scene.restack(node, first);
                if let Some(before) = self.lock.papers.insert(output, node) {
                    self.scene.remove(before);
                }
            }
        }
    }

    /// An output has another wallpaper, or none, and the picture of the one before is about to be let go of.
    pub(crate) fn lock_paper_changed(&mut self, output: OutputId, paper: Option<ContentId>) {
        if let Some(before) = self.lock.papers.remove(&output) {
            self.scene.remove(before);
            self.hang_lock_papers();
        }
        let screens = self.lock.passage.iter().flat_map(|passage| &passage.screens);
        let Some(node) = screens.into_iter().find(|screen| screen.output == output).map(|screen| screen.paper) else {
            return;
        };
        if let Some(Content::Wallpaper { id, .. }) = self.scene.node_mut(node).map(|node| &mut node.content)
            && let Some(paper) = paper
        {
            *id = paper;
        }
    }

    pub(super) fn drop_lock_papers(&mut self) {
        std::mem::take(&mut self.lock.papers).into_values().for_each(|node| self.scene.remove(node));
    }

    /// The lock's process has its first picture on an output.
    pub(crate) fn lock_surface_came(&mut self, output: OutputId) {
        if self.lock.fades && !self.is_leaving() {
            let mut opacity = Motion::at(0.);
            opacity.to(self.moment(), 1., LOCK_COMES);
            self.fade_lock_surface(output, opacity);
        }
    }

    /// What holds the windows of an output, and not one that is fullscreen.
    fn window_stack(&mut self, output: OutputId) -> Option<&mut Node> {
        let layer = self.desktop.layer(output, Layer::Windows)?;
        self.scene.node_mut(layer)
    }

    /// Puts everything on the outputs where it is at the lock, or on the desktop, with the numbers that it follows.
    fn set_off(&mut self, comes: bool) -> Vec<Screen> {
        let at = Motion::at(if comes { 0. } else { 1. });
        let mut screens = Vec::new();
        for output in self.outputs.ids() {
            let over = self.changes_over(output);
            // One that is dark comes back with the lock and nothing else.
            if !comes && self.is_off(output) {
                continue;
            }
            let [focus, bar, ink, stack] = [(); 4].map(|()| self.scene.add_progress(at));
            let layer = if over.is_some() { Layer::Lock } else { Layer::Background };
            let paper = match over {
                Some(_) => self.lock_paper(output, None).map(|node| Node { opacity: along(focus, 1., 0.), ..node }),
                None => self.lock_paper(output, Some(focus)),
            };
            let paper = self.desktop.layer(output, layer).zip(paper);
            let paper = paper.and_then(|(layer, paper)| {
                let first = self.scene.children(layer).first().copied();
                let node = self.scene.insert(layer, paper)?;
                if over.is_some() {
                    self.scene.restack(node, first);
                }
                Some(node)
            });
            let (Some(paper), Some(on)) = (paper, self.outputs.rect(output)) else {
                [focus, bar, ink, stack].into_iter().for_each(|progress| self.scene.remove_progress(progress));
                continue;
            };
            let screen = Screen { output, over, paper, focus, bar, ink, stack, edges: Vec::new(), windows: Vec::new() };
            if over.is_some() {
                screens.push(screen);
                continue;
            }
            let height = self.desktop.layout().output(output).map_or(0., |output| output.reserved.top);
            let panel = self.desktop.layer(output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform.y = along(bar, -height, 0.);
                if Arrival::current() == Arrival::Sides {
                    panel.transform.origin = Point::default();
                    panel.transform.stretch.0 = along(bar, 0.46, 1.);
                    panel.transform.x = along(bar, on.width * 0.27, 0.);
                }
            }
            if let Some(node) = self.window_stack(output) {
                node.group = true;
                node.opacity =
                    Value::Shared { progress: stack, stops: STACK.map(|(at, seen)| (at, Motion::at(seen))).into() };
            }
            let mut edges = Vec::new();
            for layer in [Layer::LayerBottom, Layer::LayerTop] {
                let Some(layer) = self.desktop.layer(output, layer) else { continue };
                for id in self.scene.children(layer).to_vec() {
                    let Some(node) = self.scene.node_mut(id) else { continue };
                    let r = node.rect.at_rest();
                    if r.width > r.height && r.height < on.height * 0.25 {
                        let y = if r.center().y < on.height / 2. { -r.y - r.height } else { on.height - r.y };
                        node.transform.y = along(ink, y, 0.);
                    } else if r.width < on.width * 0.25 {
                        let x = if r.center().x < on.width / 2. { -r.x - r.width } else { on.width - r.x };
                        node.transform.x = along(ink, x, 0.);
                    } else {
                        continue;
                    }
                    edges.push(id);
                }
            }
            let mut windows = Vec::new();
            let arrival = Arrival::current();
            for (node, place) in self.desktop.in_view(&self.scene, output) {
                let progress = self.scene.add_progress(at);
                if let Some(node) = self.scene.node_mut(node) {
                    node.transform = arrival.window(progress, place, on);
                }
                windows.push((node, progress));
            }
            screens.push(Screen { windows, edges, ..screen });
        }
        screens
    }

    /// The shell can commit another picture of the bar in mid-motion.
    pub(crate) fn panel_changed(&mut self, output: OutputId) {
        let screens = self.lock.passage.iter().flat_map(|passage| &passage.screens);
        let Some(screen) = screens.into_iter().find(|s| s.output == output && s.over.is_none()) else { return };
        let height = self.desktop.layout().output(output).map_or(0., |o| o.reserved.top);
        for id in self.panel_ink(output) {
            if let Some(node) = self.scene.node_mut(id) {
                node.transform.y = along(screen.ink, -height, 0.);
            }
        }
    }

    /// The user has got in: the desktop comes. Before the lock ends, whose surfaces it takes.
    pub(super) fn enter_session(&mut self) {
        if !self.can_pass() {
            return;
        }
        let turns = self.lock.passage.take();
        let mut passage =
            turns.unwrap_or_else(|| Passage { comes: true, screens: self.set_off(true), left: Vec::new(), ends: None });
        passage.comes = true;
        self.lock.passage = Some(passage);
        self.outputs.ids().into_iter().for_each(|output| self.panel_changed(output));
        let now = self.moment();
        let left = self.leave_lock_surfaces();
        for (node, _) in &left {
            let Some(node) = self.scene.node_mut(*node) else { continue };
            let mut opacity = match node.opacity {
                Value::Own(motion) => motion,
                _ => Motion::at(1.),
            };
            opacity.to(now, 0., PROMPT);
            node.opacity = Value::Own(opacity);
        }
        let Some(passage) = &mut self.lock.passage else { return };
        passage.left.extend(left);
        let mut all = Vec::new();
        for screen in &passage.screens {
            if screen.over.is_some() {
                continue;
            }
            let arrival = Arrival::current();
            let ms = Duration::from_millis;
            all.push((screen.focus, Duration::ZERO, response(0.47)));
            all.push((screen.stack, ms(36), response(0.32)));
            all.push((screen.bar, ms(60), response(0.22)));
            all.push((screen.ink, ms(106), response(0.24)));
            let next = arrival.spacing(screen.windows.len(), true);
            for (i, (_, progress)) in screen.windows.iter().enumerate() {
                let swing = if arrival == Arrival::Rise { 0.30 } else { 0.36 };
                all.push((*progress, ms(56) + next * i as u32, response(swing)));
            }
        }
        // They come in the time of the others at the latest.
        let over: Vec<_> = passage.screens.iter().filter_map(|on| Some((on.focus, on.over?))).collect();
        for (progress, style) in &over {
            if let Some(motion) = self.scene.progress_mut(*progress) {
                motion.to(now, 1., *style);
            }
        }
        for (progress, wait, spring) in &all {
            if let Some(motion) = self.scene.progress_mut(*progress) {
                // One that is turned round goes at once, or its speed would be lost in the wait.
                let wait = if motion.is_settled(now) { *wait } else { Duration::ZERO };
                motion.pull(now + wait, 1., *spring);
            }
        }
        let rest = |time: Time| {
            let progresses = all.iter().map(|(progress, ..)| progress).chain(over.iter().map(|(focus, _)| focus));
            progresses
                .into_iter()
                .all(|progress| self.scene.progress(*progress).is_none_or(|motion| motion.is_settled(time)))
        };
        let there = rests_at(now, rest);
        self.passage_ends_at(there);
    }

    /// The session is locked, and the desktop leaves.
    pub(super) fn leave_session(&mut self) {
        let mut passage = self.lock.passage.take().unwrap_or_else(|| Passage {
            comes: false,
            screens: self.set_off(false),
            left: Vec::new(),
            ends: None,
        });
        passage.comes = false;
        self.lock.passage = Some(passage);
        self.lock.fades = true;
        for paper in self.lock.papers.values() {
            if let Some(paper) = self.scene.node_mut(*paper) {
                paper.visible = false;
            }
        }
        self.outputs.ids().into_iter().for_each(|output| self.panel_changed(output));
        let now = self.moment();
        let Some(passage) = &self.lock.passage else { return };
        for screen in &passage.screens {
            let next = Arrival::current().spacing(screen.windows.len(), false);
            // The one in use goes first.
            for (i, (_, progress)) in screen.windows.iter().rev().enumerate() {
                if let Some(motion) = self.scene.progress_mut(*progress) {
                    let wait = if motion.is_settled(now) { next * i as u32 } else { Duration::ZERO };
                    motion.pull(now + wait, 0., WINDOW_LEAVES);
                }
            }
            let rest = [
                (screen.focus, Duration::ZERO, screen.over.unwrap_or(LEAVE)),
                (screen.stack, Duration::ZERO, Style::new(320, Curve::EaseOutSine)),
                (screen.bar, Duration::from_millis(55), Style::new(192, Curve::EaseOutQuad)),
                (screen.ink, Duration::from_millis(28), Style::new(162, Curve::EaseOutQuad)),
            ];
            for (progress, wait, style) in rest {
                if let Some(motion) = self.scene.progress_mut(progress) {
                    let wait = if motion.is_settled(now) { wait } else { Duration::ZERO };
                    motion.to(now + wait, 0., style);
                }
            }
        }
        let still = passage.screens.iter().all(|screen| screen.over.is_some());
        self.passage_ends_at(now + if still { OVER.duration } else { LEAVES });
    }

    fn passage_ends_at(&mut self, time: Time) {
        let ends = self.at(time, |state| {
            if let Some(passage) = &mut state.lock.passage {
                passage.ends = None;
            }
            state.passage_ends(true);
        });
        let before = self.lock.passage.as_mut().and_then(|passage| passage.ends.replace(ends));
        if let Some(before) = before {
            self.cancel(before);
        }
        self.redraw_all();
    }

    /// Ends a motion where it was going, at once.
    pub(super) fn cut_passage(&mut self) {
        self.passage_ends(false);
    }

    fn passage_ends(&mut self, slowly: bool) {
        let Some(passage) = self.lock.passage.take() else { return };
        if !passage.comes {
            // The frames until now show the session. None of them may be seen after this, and the next one is seen in any case.
            self.backend.lock();
            self.restart_frames();
        }
        if let Some(ends) = passage.ends {
            self.cancel(ends);
        }
        for (node, pictures) in passage.left {
            self.scene.remove(node);
            pictures.into_iter().for_each(|picture| self.remove_picture(picture));
        }
        for screen in passage.screens {
            self.scene.remove(screen.paper);
            [screen.focus, screen.bar, screen.ink, screen.stack]
                .into_iter()
                .for_each(|it| self.scene.remove_progress(it));
            if screen.over.is_some() {
                continue;
            }
            for id in screen.edges.into_iter().chain(self.panel_ink(screen.output)) {
                if let Some(node) = self.scene.node_mut(id) {
                    node.transform = Transform::default();
                }
            }
            let panel = self.desktop.layer(screen.output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform = Transform::default();
            }
            for (node, progress) in &screen.windows {
                // A window that did something else in the meantime has its own motion.
                let follows = |value: &Value| matches!(value, Value::Shared { progress: of, .. } if of == progress);
                if let Some(node) = self.scene.node_mut(*node).filter(|node| follows(&node.transform.scale)) {
                    node.transform = Transform::default();
                }
                self.scene.remove_progress(*progress);
            }
            if let Some(node) = self.window_stack(screen.output) {
                (node.group, node.opacity) = (false, 1.0.into());
            }
        }
        if !passage.comes {
            for paper in self.lock.papers.values() {
                if let Some(paper) = self.scene.node_mut(*paper) {
                    paper.visible = true;
                }
            }
            let mut opacity = Motion::at(if slowly { 0. } else { 1. });
            opacity.to(self.moment(), 1., LOCK_COMES);
            self.show_lock_surfaces(opacity);
        }
        self.redraw_all();
    }
}

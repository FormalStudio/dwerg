//! The desktop on its way out of focus behind the lock, and back (`docs/design/coming-and-going.md`). Everything follows a
//! few numbers for each output, which are 0 at the lock and 1 on the desktop, so a motion can turn round at any moment.
//!
//! The session is not shown as locked before the last frame of this, and gets no input from the first one on.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_scene::{Content, ContentId, Frame, Node, NodeId, ProgressId, Transform, Value};

use crate::{State, TimerId, desktop::Layer, shell::rests_at};

/// The wallpaper at the lock: how much larger and darker it is. Without one there is black.
const NEAR: f64 = 1.32;
const SHADE: f64 = 0.35;

/// How long each waits in milliseconds, and the spring it comes in on.
const PAPER: (u64, Spring) = (0, response(0.47));
const WINDOWS: (u64, Spring) = (36, response(0.32));
const WINDOW: (u64, Spring) = (56, response(0.36));
const BAR: (u64, Spring) = (60, response(0.22));
const INK: (u64, Spring) = (106, response(0.24));
const BAR_WIDTH: f64 = 0.46;
const WINDOW_SCALE: f64 = 0.54;

/// The gap between windows and the most between the first and the last.
const COMING: (u64, u64) = (55, 155);
const GOING: (u64, u64) = (31, 80);

const LEAVE: Style = Style::new(320, Curve::EaseOutQuad);
const WINDOWS_LEAVE: Style = Style::new(320, Curve::EaseOutSine);
const WINDOW_LEAVES: Spring = Spring::with_omega(17.);
const BAR_LEAVES: (u64, Style) = (55, Style::new(192, Curve::EaseOutQuad));
const INK_LEAVES: (u64, Style) = (28, Style::new(162, Curve::EaseOutQuad));

/// Where nothing moves: the picture of the one goes over into that of the other. A film or a game has it sooner.
const OVER: Style = Style::new(200, Curve::EaseOutQuad);
const OVER_FULLSCREEN: Style = Style::new(150, Curve::EaseOutQuad);

/// What the lock shows goes this way: the time, and the prompt of an accepted password.
const LOCK_GOES: Style = Style::new(115, Curve::EaseOutQuad);
/// It comes this way, and so much later than the bar goes that there are never two clear clocks.
const LOCK_COMES: Style = Style::new(220, Curve::EaseOutQuad);
const LOCK_WAITS: Duration = Duration::from_millis(100);

/// A spring by the time of one swing it would have without damping.
const fn response(seconds: f64) -> Spring {
    Spring::with_omega(std::f64::consts::TAU / seconds)
}

/// The bottom edge takes a window nearest it, and one in the middle of the display.
fn from_edge(progress: ProgressId, place: Rect, on: Rect) -> Transform {
    let scale = WINDOW_SCALE;
    let x = place.center().x / on.width - 0.5;
    let bottom = place.center().y / on.height - 0.5;
    let (left, top) = if bottom > x.abs() || x.abs() < 0.10 {
        (place.width * (1. - scale) / 2., on.height - place.y)
    } else {
        let edge = if x < 0. { -scale * place.width } else { on.width };
        (edge - place.x, 0.58 * place.height)
    };
    // The inside node can still have the dimensions it opened at.
    Transform {
        origin: Point::default(),
        scale: along(progress, scale, 1.),
        x: along(progress, left, 0.),
        y: along(progress, top, 0.),
        ..Transform::default()
    }
}

fn spacing(count: usize, (gap, total): (u64, u64)) -> Duration {
    Duration::from_millis(gap.min(total / count.saturating_sub(1).max(1) as u64))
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
    /// Over the wallpapers of the workspaces. The one in front is last.
    papers: Vec<NodeId>,
    focus: ProgressId,
    bar: ProgressId,
    ink: ProgressId,
    edges: Vec<NodeId>,
    /// How well the windows are seen, all of them as one picture.
    stack: ProgressId,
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

    /// Whether the desktop is on its way, out or in.
    pub(crate) fn is_passing(&self) -> bool {
        self.lock.passage.is_some()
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
        let shade = value(if paper.is_some() || self.ready.at_login() || self.is_ending() { SHADE } else { 1. }, 0.);
        let content = paper.unwrap_or(Content::Color(self.ground().into()));
        let transform = if self.settings.motion.reduced {
            Transform::default()
        } else {
            Transform { origin: Point::new(0.5, 0.88), scale: value(NEAR, 1.), ..Transform::default() }
        };
        Some(Node { shade, transform, ..Node::new(Rect::new(0., 0., on.width, on.height), content) })
    }

    /// The same as far as it has come in on the desktop: over the one before or the plain colour, or not there yet.
    fn coming_paper(&self, output: OutputId, paper: Node) -> Vec<Node> {
        if !matches!(paper.content, Content::Wallpaper { .. }) {
            return vec![paper];
        }
        let comes = self.paper_comes(output);
        if comes.is_some_and(|(_, comes)| comes.is_settled(self.now()) && comes.target() == 1.) {
            return vec![paper];
        }
        let content = match (&paper.content, comes) {
            (Content::Wallpaper { source, blur, blurred, .. }, Some((Some(id), _))) => {
                Content::Wallpaper { id, source: *source, blur: *blur, blurred: blurred.clone() }
            }
            _ => Content::Color(self.ground().into()),
        };
        let ground = Node { content, ..paper.clone() };
        let Some((_, comes)) = comes else { return vec![ground] };
        let opacity = match &paper.opacity {
            Value::Shared { progress, .. } => {
                Value::Shared { progress: *progress, stops: vec![(0., comes), (1., Motion::at(0.))] }
            }
            _ => Value::Own(comes),
        };
        vec![ground, Node { opacity, ..paper }]
    }

    /// The first modeset and frames waiting for the bar must show the same picture.
    pub(crate) fn login_picture(&mut self, output: OutputId, onto: OutputId, at: Time) -> Option<Frame> {
        let layer = self.desktop.layer(output, Layer::Lock)?;
        let clock = if self.brings_clock() { self.scene.children(layer).to_vec() } else { Vec::new() };
        let papers = self.coming_paper(output, self.lock_paper(output, None)?);
        let papers: Vec<_> = papers.into_iter().filter_map(|paper| self.scene.insert(layer, paper)).collect();
        let frame = self.sample(onto, at, Some(&[&*papers, &*clock].concat()));
        papers.into_iter().for_each(|node| self.scene.remove(node));
        frame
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
    pub(crate) fn lock_paper_changed(&mut self, output: OutputId) {
        if let Some(before) = self.lock.papers.remove(&output) {
            self.scene.remove(before);
            self.hang_lock_papers();
        }
        let Some(mut passage) = self.lock.passage.take() else { return };
        for screen in passage.screens.iter_mut().filter(|screen| screen.output == output) {
            let new = self.hang_passage_papers(output, screen.over, screen.focus, screen.papers.first().copied());
            std::mem::replace(&mut screen.papers, new).into_iter().for_each(|node| self.scene.remove(node));
        }
        self.lock.passage = Some(passage);
    }

    /// The wallpaper on its way: as it is at the lock over everything, or going there behind the windows. In front of what
    /// is in its layer, or right behind this node.
    fn hang_passage_papers(
        &mut self,
        output: OutputId,
        over: Option<Style>,
        focus: ProgressId,
        behind: Option<NodeId>,
    ) -> Vec<NodeId> {
        let paper = match over {
            Some(_) => self.lock_paper(output, None).map(|node| Node { opacity: along(focus, 1., 0.), ..node }),
            None => self.lock_paper(output, Some(focus)),
        };
        let layer = self.desktop.layer(output, if over.is_some() { Layer::Lock } else { Layer::Background });
        let Some((layer, mut paper)) = layer.zip(paper) else { return Vec::new() };
        // The plain colour of a desktop that comes stays as dark as it was when no wallpaper comes for it.
        let is_plain = |node: &Node| matches!(node.content, Content::Color(_));
        let before = behind.and_then(|node| self.scene.node(node)).filter(|before| is_plain(before));
        if let Some(before) = before.filter(|_| is_plain(&paper) && !self.is_locked()) {
            paper.shade = before.shade.clone();
        }
        let mut papers = Vec::new();
        for paper in self.coming_paper(output, paper) {
            let Some(node) = self.scene.insert(layer, paper) else { continue };
            if behind.is_some() {
                self.scene.restack(node, behind);
            }
            papers.push(node);
        }
        papers
    }

    pub(super) fn drop_lock_papers(&mut self) {
        std::mem::take(&mut self.lock.papers).into_values().for_each(|node| self.scene.remove(node));
    }

    /// The lock's process has its first picture on an output.
    pub(crate) fn lock_surface_came(&mut self, output: OutputId) {
        let Some(from) = self.lock.comes else { return };
        let now = self.moment();
        let mut screens = self.lock.passage.iter().flat_map(|passage| &passage.screens);
        let over = screens.find(|screen| screen.output == output).and_then(|screen| screen.over);
        let (from, style) = over.map_or((from.max(now), LOCK_COMES), |over| (now, over));
        let mut opacity = Motion::at(0.);
        opacity.to(from, 1., style);
        self.fade_lock_surface(output, opacity);
    }

    /// Has the windows of an output seen this well, also those that open or go fullscreen on the way.
    fn show_windows(&mut self, output: OutputId, opacity: &Value) {
        for layer in [Layer::Windows, Layer::Fullscreen, Layer::OverFullscreen] {
            let layer = self.desktop.layer(output, layer);
            if let Some(node) = layer.and_then(|layer| self.scene.node_mut(layer)) {
                node.group = matches!(opacity, Value::Shared { .. });
                node.opacity = opacity.clone();
            }
        }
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
            // Over everything is still behind what the lock shows.
            let lock = self.desktop.layer(output, Layer::Lock).filter(|_| over.is_some());
            let first = lock.and_then(|layer| self.scene.children(layer).first().copied());
            let papers = self.hang_passage_papers(output, over, focus, first);
            let Some(on) = self.outputs.rect(output).filter(|_| !papers.is_empty()) else {
                [focus, bar, ink, stack].into_iter().for_each(|progress| self.scene.remove_progress(progress));
                continue;
            };
            let screen =
                Screen { output, over, papers, focus, bar, ink, stack, edges: Vec::new(), windows: Vec::new() };
            if over.is_some() {
                screens.push(screen);
                continue;
            }
            let shift = self.bar_away(output);
            let panel = self.desktop.layer(output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform.y = along(bar, shift, 0.);
                panel.transform.origin = Point::default();
                panel.transform.stretch.0 = along(bar, BAR_WIDTH, 1.);
                panel.transform.x = along(bar, on.width * (1. - BAR_WIDTH) / 2., 0.);
            }
            self.keep_signs(output);
            let stops = STACK.map(|(at, seen)| (at, Motion::at(seen))).into();
            self.show_windows(output, &Value::Shared { progress: stack, stops });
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
            for (node, place) in self.desktop.in_view(&self.scene, output) {
                let progress = self.scene.add_progress(at);
                if let Some(node) = self.scene.node_mut(node) {
                    node.transform = from_edge(progress, place, on);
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
        let shift = self.bar_away(output);
        for id in self.panel_ink(output) {
            if let Some(node) = self.scene.node_mut(id) {
                node.transform.y = along(screen.ink, shift, 0.);
            }
        }
    }

    /// The user has got in: the desktop comes. Before the lock ends, whose surfaces it takes.
    pub(crate) fn enter_session(&mut self) {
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
            // It may still be coming.
            if let Value::Own(opacity) = &mut node.opacity {
                opacity.to(now, 0., LOCK_GOES);
            }
        }
        let Some(passage) = &mut self.lock.passage else { return };
        let gone: Vec<_> = left.iter().map(|(node, _)| *node).collect();
        passage.left.extend(left);
        let (mut all, mut over) = (Vec::new(), Vec::new());
        for screen in &passage.screens {
            if let Some(style) = screen.over {
                over.push((screen.focus, style));
                continue;
            }
            for (progress, (wait, spring)) in
                [(screen.focus, PAPER), (screen.stack, WINDOWS), (screen.bar, BAR), (screen.ink, INK)]
            {
                all.push((progress, Duration::from_millis(wait), spring));
            }
            let next = spacing(screen.windows.len(), COMING);
            let (wait, spring) = WINDOW;
            for (i, (_, progress)) in screen.windows.iter().enumerate() {
                all.push((*progress, Duration::from_millis(wait) + next * i as u32, spring));
            }
        }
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
        self.at(now + LOCK_GOES.duration, move |state| state.drop_left(|node| gone.contains(node)));
    }

    /// Takes away what a lock showed. Its fade can be over long before the windows rest.
    fn drop_left(&mut self, gone: impl Fn(&NodeId) -> bool) {
        let Some(passage) = &mut self.lock.passage else { return };
        for (node, pictures) in passage.left.extract_if(.., |(node, _)| gone(node)).collect::<Vec<_>>() {
            self.scene.remove(node);
            pictures.into_iter().for_each(|picture| self.remove_picture(picture));
        }
    }

    /// The session is locked, and the desktop leaves.
    pub(super) fn leave_desktop(&mut self) {
        let mut passage = self.lock.passage.take().unwrap_or_else(|| Passage {
            comes: false,
            screens: self.set_off(false),
            left: Vec::new(),
            ends: None,
        });
        passage.comes = false;
        self.lock.passage = Some(passage);
        self.outputs.ids().into_iter().for_each(|output| self.panel_changed(output));
        for paper in self.lock.papers.values() {
            if let Some(paper) = self.scene.node_mut(*paper) {
                paper.visible = false;
            }
        }
        let now = self.moment();
        self.lock.comes = Some(now + LOCK_WAITS);
        let Some(passage) = &self.lock.passage else { return };
        for screen in &passage.screens {
            let next = spacing(screen.windows.len(), GOING);
            // The one in use goes first.
            for (i, (_, progress)) in screen.windows.iter().rev().enumerate() {
                if let Some(motion) = self.scene.progress_mut(*progress) {
                    let wait = if motion.is_settled(now) { next * i as u32 } else { Duration::ZERO };
                    motion.pull(now + wait, 0., WINDOW_LEAVES);
                }
            }
            let rest = [
                (screen.focus, (0, screen.over.unwrap_or(LEAVE))),
                (screen.stack, (0, WINDOWS_LEAVE)),
                (screen.bar, BAR_LEAVES),
                (screen.ink, INK_LEAVES),
            ];
            for (progress, (wait, style)) in rest {
                if let Some(motion) = self.scene.progress_mut(progress) {
                    let wait = if motion.is_settled(now) { Duration::from_millis(wait) } else { Duration::ZERO };
                    motion.to(now + wait, 0., style);
                }
            }
        }
        let lasts = passage.screens.iter().map(|screen| screen.over.map_or(LEAVE.duration, |over| over.duration)).max();
        self.passage_ends_at(now + lasts.unwrap_or_default());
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
    pub(crate) fn cut_passage(&mut self) {
        self.passage_ends(false);
    }

    fn passage_ends(&mut self, slowly: bool) {
        self.drop_left(|_| true);
        let Some(passage) = self.lock.passage.take() else { return };
        if let Some(ends) = passage.ends {
            self.cancel(ends);
        }
        for screen in passage.screens {
            screen.papers.into_iter().for_each(|paper| self.scene.remove(paper));
            for id in screen.edges.into_iter().chain(self.panel_ink(screen.output)) {
                if let Some(node) = self.scene.node_mut(id) {
                    node.transform.y = 0.0.into();
                    node.transform.x = 0.0.into();
                }
            }
            let panel = self.desktop.layer(screen.output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform = Transform::default();
            }
            self.keep_signs(screen.output);
            for (node, progress) in &screen.windows {
                // A window that did something else in the meantime has its own motion.
                let follows = |value: &Value| matches!(value, Value::Shared { progress: of, .. } if of == progress);
                if let Some(node) = self.scene.node_mut(*node).filter(|node| follows(&node.transform.scale)) {
                    node.transform = Transform::default();
                }
                self.scene.remove_progress(*progress);
            }
            self.show_windows(screen.output, &1.0.into());
            [screen.focus, screen.bar, screen.ink, screen.stack]
                .into_iter()
                .for_each(|it| self.scene.remove_progress(it));
        }
        if !passage.comes {
            for paper in self.lock.papers.values() {
                if let Some(paper) = self.scene.node_mut(*paper) {
                    paper.visible = true;
                }
            }
            if !slowly || self.lock.ending.is_some() {
                self.lock.comes = None;
                let outputs = self.outputs.ids();
                outputs.into_iter().for_each(|output| self.fade_lock_surface(output, Motion::at(1.)));
            }
            // The frames until now show the session. None of them may be seen after this, and the next one is seen in any case.
            // A display that has yet to be lit loses its first picture as well, and gets one of what is there now.
            self.lock_outputs();
            self.restart_frames();
        }
        self.redraw_all();
    }
}

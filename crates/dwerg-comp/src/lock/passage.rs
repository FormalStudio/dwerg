//! The desktop on its way out of focus behind the lock, and back (`docs/design/coming-and-going.md`). Everything follows a
//! few numbers for each output, which are 0 at the lock and 1 on the desktop, so a motion can turn round at any moment.
//!
//! The session is not shown as locked before the last frame of this, and gets no input from the first one on.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_layout::{OutputId, Point, Rect, Size};
use dwerg_protocol::server::dwerg_shell_v1::Role;
use dwerg_scene::{Content, ContentId, Node, NodeId, ProgressId, Transform, Value};

use crate::{
    State, TimerId,
    desktop::Layer,
    shell::{Clock, rests_at},
};

/// The wallpaper at the lock: how much larger and darker it is. Without one there is black.
const NEAR: f64 = 1.08;
const SHADE: f64 = 0.35;
/// A window at the lock: its size, and how far down it is.
const FAR: f64 = 0.9;
const BELOW: f64 = 48.;

/// The time at the lock, as `lock::view` of the shell lays it out: how much larger its letters are than the bar's, the
/// height of its line and of the bar's in the same measure, and how far down the display it begins.
const LARGER: f64 = 96. / (44. / 3.);
const CLOCK_LINE: f64 = 118.;
const LINE: f64 = 19.;
const CLOCK_AT: f64 = 0.14;
/// While it takes the bar's ink, by the number the windows fade with: when that ink is dark they are light, and it passes over them.
const INK: [f64; 2] = [0.25, 0.55];
/// How far it has come when the bar's own picture takes the place of the lock's.
const LANDS: f64 = 0.98;

/// By how much later the bar comes, and each window than the one before, with all of them in this time.
const BAR_WAITS: Duration = Duration::from_millis(80);
const NEXT_WAITS: Duration = Duration::from_millis(30);
const WINDOWS_WAIT: Duration = Duration::from_millis(150);

/// How long it takes to leave, and the last window of it.
const LEAVES: Duration = Duration::from_millis(320);
const LEAVE: Style = Style::new(320, Curve::EaseOutCubic);
const WINDOW_LEAVES: Style = Style::new(240, Curve::EaseOutCubic);
const NEXT_LEAVES: Duration = Duration::from_millis(15);
const WINDOWS_LEAVE: Duration = Duration::from_millis(75);

/// Where nothing moves: the picture of the one goes over into that of the other. A film or a game has it sooner.
const OVER: Style = Style::new(200, Curve::EaseOutQuad);
const OVER_FULLSCREEN: Style = Style::new(150, Curve::EaseOutQuad);

/// The prompt of an accepted password goes this way.
const PROMPT: Style = Style::new(140, Curve::EaseOutQuad);
const PROMPT_GROWS: f64 = 1.06;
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
const STACK: [(f64, f64); 2] = [(0., 0.), (0.7, 1.)];

/// What moves on one output.
struct Screen {
    output: OutputId,
    /// Set where nothing moves, and the paper is over everything.
    over: Option<Style>,
    /// Over the wallpapers of the workspaces.
    paper: NodeId,
    focus: ProgressId,
    bar: ProgressId,
    clock: ProgressId,
    /// How well the windows are seen, all of them as one picture.
    stack: ProgressId,
    /// The time on its way.
    flight: Option<NodeId>,
    /// The lock's picture of it, which is kept for a bar that changes on the way.
    large: Option<Clock>,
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

    /// Whether the time is on its way between the lock and the bar of an output, and shown by nobody else.
    pub(crate) fn clock_flies(&self, output: OutputId) -> bool {
        let screens = self.lock.passage.iter().flat_map(|passage| &passage.screens);
        screens.into_iter().any(|screen| screen.output == output && screen.flight.is_some())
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
        let transform = Transform { scale: value(NEAR, 1.), ..Transform::default() };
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
        if self.is_leaving() {
            // The large time is there to fly to.
            return self.fly_clock(output);
        }
        if self.lock.fades {
            let mut opacity = Motion::at(0.);
            opacity.to(self.moment(), 1., LOCK_COMES);
            self.fade_lock_surface(output, opacity);
            self.after(LOCK_COMES.duration, Self::drop_held_clocks);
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
            let [focus, bar, clock, stack] = [(); 4].map(|()| self.scene.add_progress(at));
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
                [focus, bar, clock, stack].into_iter().for_each(|progress| self.scene.remove_progress(progress));
                continue;
            };
            let screen = Screen {
                output,
                over,
                paper,
                focus,
                bar,
                clock,
                stack,
                flight: None,
                large: None,
                windows: Vec::new(),
            };
            if over.is_some() {
                screens.push(screen);
                continue;
            }
            let height = self.desktop.layout().output(output).map_or(0., |output| output.reserved.top);
            let panel = self.desktop.layer(output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform.y = along(bar, -height, 0.);
            }
            if let Some(node) = self.window_stack(output) {
                node.group = true;
                node.opacity =
                    Value::Shared { progress: stack, stops: STACK.map(|(at, seen)| (at, Motion::at(seen))).into() };
            }
            let mut windows = Vec::new();
            for (node, place) in self.desktop.in_view(&self.scene, output) {
                let progress = self.scene.add_progress(at);
                if let Some(node) = self.scene.node_mut(node) {
                    // About the middle of the display, whatever rectangle the node has.
                    let by = |middle: f64, place: f64| (middle - place) * (1. - FAR);
                    node.transform = Transform {
                        scale: along(progress, FAR, 1.),
                        origin: dwerg_layout::Point::default(),
                        x: along(progress, by(on.width / 2., place.x), 0.),
                        y: along(progress, by(on.height / 2., place.y) + BELOW, 0.),
                        ..Transform::default()
                    };
                }
                windows.push((node, progress));
            }
            screens.push(Screen { windows, ..screen });
        }
        screens
    }

    /// The bar or the lock has another picture of the time.
    pub(crate) fn clock_changed(&mut self, output: OutputId) {
        if self.lock.passage.as_ref().is_some_and(|passage| passage.screens.iter().any(|on| on.output == output)) {
            self.fly_clock(output);
        }
    }

    /// Where the lock has the time on an output, whose bar has it here.
    fn lock_clock(&self, output: OutputId, small: Rect) -> Option<Rect> {
        let on = self.outputs.rect(output)?;
        let em = small.height / LINE;
        let middle = Point::new(on.width / 2., on.height * CLOCK_AT + CLOCK_LINE * em / 2.);
        let size = Size::new(small.width * LARGER, CLOCK_LINE * em);
        Some(Rect::new(middle.x, middle.y, 0., 0.).centered(size))
    }

    /// Has the time fly: in the lock's picture, which is the sharper one, until it is all but in its place in the bar. As long
    /// as the lock's process has none, in the bar's. Both have the same letters, and never show together.
    fn fly_clock(&mut self, output: OutputId) {
        let [new, small] = [Role::Lock, Role::Panel].map(|role| self.clock_on(role, output));
        let expected = small.as_ref().and_then(|small| self.lock_clock(output, small.rect));
        let layer = self.desktop.layer(output, Layer::Lock);
        let screens = self.lock.passage.iter_mut().flat_map(|passage| &mut passage.screens);
        let mut moves = screens.into_iter().filter(|screen| screen.over.is_none());
        let Some(screen) = moves.find(|screen| screen.output == output) else { return };
        if new.is_some() {
            screen.large = new;
        }
        let large = screen.large.clone();
        let from = large.as_ref().map(|large| large.rect).or(expected);
        let (Some(from), Some(small), Some(layer)) = (from, small, layer) else { return };
        let (progress, stack) = (screen.clock, screen.stack);
        let before = screen.flight.take();
        let to = small.rect;
        let (across, down) = (to.center().x - from.center().x, to.center().y - from.center().y);
        let Some(flight) = self.scene.insert(layer, Node::new(Rect::default(), Content::None)) else { return };
        if let Some(before) = before {
            self.scene.remove(before);
        }
        let shade = small.shade;
        let until = if large.is_some() { LANDS } else { 0. };
        let mut show = |clock: Clock, [lock, desktop]: [(f64, f64, f64); 2], [above, below]: [f64; 2]| {
            if let Some(node) = self.scene.node_mut(clock.node) {
                node.visible = false;
            }
            let transform = Transform {
                scale: along(progress, lock.0, desktop.0),
                x: along(progress, lock.1, desktop.1),
                y: along(progress, lock.2, desktop.2),
                ..Transform::default()
            };
            let stops = vec![(until, Motion::at(above)), (until + 1e-9, Motion::at(below))];
            let opacity = Value::Shared { progress, stops };
            let shade =
                Value::Shared { progress: stack, stops: vec![(INK[0], Motion::at(0.)), (INK[1], Motion::at(shade))] };
            self.scene.insert(flight, Node { transform, opacity, shade, ..Node::new(clock.rect, clock.content) });
        };
        if let Some(large) = large {
            show(large, [(1., 0., 0.), (1. / LARGER, across, down)], [1., 0.]);
            show(small, [(LARGER, -across, -down), (1., 0., 0.)], [0., 1.]);
        } else {
            show(small, [(LARGER, -across, -down), (1., 0., 0.)], [1., 1.]);
        }
        let screens = self.lock.passage.iter_mut().flat_map(|passage| &mut passage.screens);
        if let Some(screen) = screens.into_iter().find(|screen| screen.output == output) {
            screen.flight = Some(flight);
        }
        self.redraw(output);
    }

    /// Leaves the time at the lock, in the bar's picture, until the lock's process has its own.
    fn hold_clock(&mut self, output: OutputId) {
        if self.clock_on(Role::Lock, output).is_some() {
            return;
        }
        let Some(small) = self.clock_on(Role::Panel, output) else { return };
        let (Some(at), Some(layer)) = (self.lock_clock(output, small.rect), self.desktop.layer(output, Layer::Lock))
        else {
            return;
        };
        let (from, to) = (small.rect.center(), at.center());
        let (x, y) = ((to.x - from.x).into(), (to.y - from.y).into());
        let transform = Transform { scale: LARGER.into(), x, y, ..Transform::default() };
        let node = self.scene.insert(layer, Node { transform, ..Node::new(small.rect, small.content) });
        if let Some(before) = node.and_then(|node| self.lock.held.insert(output, node)) {
            self.scene.remove(before);
        }
    }

    pub(super) fn drop_held_clocks(&mut self) {
        std::mem::take(&mut self.lock.held).into_values().for_each(|node| self.scene.remove(node));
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
        self.outputs.ids().into_iter().for_each(|output| self.fly_clock(output));
        let now = self.moment();
        let left = self.leave_lock_surfaces();
        let grows = if self.settings.motion.reduced { 1. } else { PROMPT_GROWS };
        for (node, _) in &left {
            let Some(node) = self.scene.node_mut(*node) else { continue };
            let (mut opacity, mut scale) = (Motion::at(1.), Motion::at(1.));
            opacity.to(now, 0., PROMPT);
            scale.to(now, grows, PROMPT);
            (node.opacity, node.transform.scale) = (Value::Own(opacity), Value::Own(scale));
        }
        let Some(passage) = &mut self.lock.passage else { return };
        passage.left.extend(left);
        let mut all = Vec::new();
        for screen in &passage.screens {
            all.push((screen.focus, Duration::ZERO, response(0.55)));
            all.push((screen.clock, Duration::ZERO, response(0.5)));
            all.push((screen.stack, Duration::ZERO, response(0.45)));
            all.push((screen.bar, BAR_WAITS, response(0.42)));
            let next = NEXT_WAITS.min(WINDOWS_WAIT / (screen.windows.len().max(1) as u32));
            for (i, (_, progress)) in screen.windows.iter().enumerate() {
                all.push((*progress, next * i as u32, response(0.45)));
            }
        }
        // They come in the time of the others at the latest.
        let over: Vec<_> = passage.screens.iter().filter_map(|on| Some((on.focus, on.over?))).collect();
        all.retain(|(progress, ..)| !over.iter().any(|(focus, _)| focus == progress));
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
        self.outputs.ids().into_iter().for_each(|output| self.fly_clock(output));
        let now = self.moment();
        let Some(passage) = &self.lock.passage else { return };
        for screen in &passage.screens {
            let next = NEXT_LEAVES.min(WINDOWS_LEAVE / (screen.windows.len().max(1) as u32));
            // The one in use goes first.
            let windows = screen.windows.iter().rev().enumerate();
            let windows = windows.map(|(i, (_, progress))| (*progress, next * i as u32, WINDOW_LEAVES));
            let stack = std::iter::once((screen.stack, Duration::ZERO, WINDOW_LEAVES));
            let rest = [screen.focus, screen.clock, screen.bar]
                .map(|progress| (progress, Duration::ZERO, screen.over.unwrap_or(LEAVE)));
            for (progress, wait, style) in rest.into_iter().chain(stack).chain(windows) {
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
            if let Some(flight) = screen.flight {
                self.scene.remove(flight);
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
            [screen.focus, screen.bar, screen.clock, screen.stack]
                .into_iter()
                .for_each(|it| self.scene.remove_progress(it));
            for role in [Role::Lock, Role::Panel] {
                let clock = self.clock_on(role, screen.output);
                if let Some(node) = clock.and_then(|clock| self.scene.node_mut(clock.node)) {
                    node.visible = true;
                }
            }
            if !passage.comes {
                self.hold_clock(screen.output);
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

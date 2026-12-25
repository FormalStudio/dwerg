//! The desktop on its way out of focus behind the lock, and back (`docs/design/coming-and-going.md`). Everything follows a
//! few numbers for each output, which are 0 at the lock and 1 on the desktop, so a motion can turn round at any moment.
//!
//! The session is not shown as locked before the last frame of this, and gets no input from the first one on.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_layout::{OutputId, Rect};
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

/// The same, all of it in the middle third.
fn across(progress: ProgressId, lock: f64, desktop: f64) -> Value {
    Value::Shared { progress, stops: vec![(1. / 3., Motion::at(lock)), (2. / 3., Motion::at(desktop))] }
}

/// How well a window can be seen. It is opaque for most of the way, since those behind it would shine through.
fn seen(progress: ProgressId) -> Value {
    Value::Shared { progress, stops: vec![(0.15, Motion::at(0.)), (0.6, Motion::at(1.))] }
}

/// What moves on one output.
struct Screen {
    output: OutputId,
    /// Over the wallpapers of the workspaces.
    paper: NodeId,
    focus: ProgressId,
    bar: ProgressId,
    clock: ProgressId,
    /// The time on its way, in the lock's picture and in the bar's.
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
    /// Whether the desktop can still be seen, though the session is locked already.
    pub(crate) fn is_leaving(&self) -> bool {
        self.lock.passage.as_ref().is_some_and(|passage| !passage.comes)
    }

    /// Whether the time is on its way between the lock and the bar of an output, and shown by nobody else.
    pub(crate) fn clock_flies(&self, output: OutputId) -> bool {
        let screens = self.lock.passage.iter().flat_map(|passage| &passage.screens);
        screens.into_iter().any(|screen| screen.output == output && screen.flight.is_some())
    }

    /// Whether there is anything to move, and it may.
    pub(super) fn can_pass(&self) -> bool {
        !self.settings.motion.reduced && !self.desktop.has_overview() && !self.are_all_dark()
    }

    /// The wallpaper as it is at the lock, or on its way there.
    fn lock_paper(&self, output: OutputId, focus: Option<ProgressId>) -> Option<Node> {
        let on = self.outputs.rect(output)?;
        let value = |lock: f64, desktop: f64| focus.map_or(lock.into(), |focus| along(focus, lock, desktop));
        let paper = self.blurred_paper(output, value(1., 0.));
        let shade = value(if paper.is_some() { SHADE } else { 1. }, 0.);
        let content = paper.unwrap_or(Content::Color(crate::desktop::PLAIN.into()));
        let transform = Transform { scale: value(NEAR, 1.), ..Transform::default() };
        Some(Node { shade, transform, ..Node::new(Rect::new(0., 0., on.width, on.height), content) })
    }

    /// Hangs the wallpaper behind the lock's surfaces, where it is not there yet.
    pub(super) fn hang_lock_papers(&mut self) {
        if !self.is_locked() {
            return;
        }
        let outputs = self.outputs.ids();
        self.lock.papers.retain(|output, _| outputs.contains(output));
        for output in outputs {
            if self.lock.papers.contains_key(&output) {
                continue;
            }
            let Some((layer, paper)) = self.desktop.layer(output, Layer::Lock).zip(self.lock_paper(output, None))
            else {
                continue;
            };
            let first = self.scene.children(layer).first().copied();
            if let Some(node) = self.scene.insert(layer, paper) {
                self.scene.restack(node, first);
                self.lock.papers.insert(output, node);
            }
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
        }
    }

    /// Puts everything on the outputs where it is at the lock, or on the desktop, with the numbers that it follows.
    fn set_off(&mut self, comes: bool) -> Vec<Screen> {
        let at = Motion::at(if comes { 0. } else { 1. });
        let mut screens = Vec::new();
        for output in self.outputs.ids() {
            let [focus, bar, clock] = [(); 3].map(|()| self.scene.add_progress(at));
            let paper = self.desktop.layer(output, Layer::Background).zip(self.lock_paper(output, Some(focus)));
            let paper = paper.and_then(|(layer, paper)| self.scene.insert(layer, paper));
            let (Some(paper), Some(on)) = (paper, self.outputs.rect(output)) else {
                [focus, bar, clock].into_iter().for_each(|progress| self.scene.remove_progress(progress));
                continue;
            };
            let height = self.desktop.layout().output(output).map_or(0., |output| output.reserved.top);
            let panel = self.desktop.layer(output, Layer::Panel);
            if let Some(panel) = panel.and_then(|panel| self.scene.node_mut(panel)) {
                panel.transform.y = along(bar, -height, 0.);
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
                    node.opacity = seen(progress);
                }
                windows.push((node, progress));
            }
            screens.push(Screen { output, paper, focus, bar, clock, flight: None, large: None, windows });
        }
        screens
    }

    /// The bar or the lock has another picture of the time.
    pub(crate) fn clock_changed(&mut self, output: OutputId) {
        if self.lock.passage.as_ref().is_some_and(|passage| passage.screens.iter().any(|on| on.output == output)) {
            self.fly_clock(output);
        }
    }

    /// Has the time fly with the pictures there are of it: the lock's, the bar's or both.
    fn fly_clock(&mut self, output: OutputId) {
        let [new, small] = [Role::Lock, Role::Panel].map(|role| self.clock_on(role, output));
        let screens = self.lock.passage.iter_mut().flat_map(|passage| &mut passage.screens);
        let Some(screen) = screens.into_iter().find(|screen| screen.output == output) else { return };
        if new.is_some() {
            screen.large = new;
        }
        let large = screen.large.clone();
        if let Some(large) = &large {
            self.lock.clocks.insert(output, large.rect);
        }
        let from = large.as_ref().map(|large| large.rect).or_else(|| self.lock.clocks.get(&output).copied());
        let layer = self.desktop.layer(output, Layer::Lock);
        let screens = self.lock.passage.iter_mut().flat_map(|passage| &mut passage.screens);
        let Some(screen) = screens.into_iter().find(|screen| screen.output == output) else { return };
        let (Some(from), Some(small), Some(layer)) = (from, small, layer) else { return };
        let progress = screen.clock;
        let before = screen.flight.take();
        let to = small.rect;
        let (across_by, down_by) = (to.center().x - from.center().x, to.center().y - from.center().y);
        let smaller = to.height / from.height.max(1.);
        let Some(flight) = self.scene.insert(layer, Node::new(Rect::default(), Content::None)) else { return };
        if let Some(before) = before {
            self.scene.remove(before);
        }
        let mut show = |clock: Clock, [lock, desktop]: [(f64, f64, f64, f64); 2]| {
            if let Some(node) = self.scene.node_mut(clock.node) {
                node.visible = false;
            }
            let transform = Transform {
                scale: along(progress, lock.0, desktop.0),
                x: along(progress, lock.1, desktop.1),
                y: along(progress, lock.2, desktop.2),
                ..Transform::default()
            };
            let opacity = across(progress, lock.3, desktop.3);
            self.scene.insert(flight, Node { transform, opacity, ..Node::new(clock.rect, clock.content) });
        };
        if let Some(large) = large {
            show(large, [(1., 0., 0., 1.), (smaller, across_by, down_by, 0.)]);
        }
        show(small, [(1. / smaller, -across_by, -down_by, 0.), (1., 0., 0., 1.)]);
        let screens = self.lock.passage.iter_mut().flat_map(|passage| &mut passage.screens);
        if let Some(screen) = screens.into_iter().find(|screen| screen.output == output) {
            screen.flight = Some(flight);
        }
        self.redraw(output);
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
        for (node, _) in &left {
            let Some(node) = self.scene.node_mut(*node) else { continue };
            let (mut opacity, mut scale) = (Motion::at(1.), Motion::at(1.));
            opacity.to(now, 0., PROMPT);
            scale.to(now, PROMPT_GROWS, PROMPT);
            (node.opacity, node.transform.scale) = (Value::Own(opacity), Value::Own(scale));
        }
        let Some(passage) = &mut self.lock.passage else { return };
        passage.left.extend(left);
        let mut all = Vec::new();
        for screen in &passage.screens {
            all.push((screen.focus, Duration::ZERO, response(0.55)));
            all.push((screen.clock, Duration::ZERO, response(0.5)));
            all.push((screen.bar, BAR_WAITS, response(0.42)));
            let next = NEXT_WAITS.min(WINDOWS_WAIT / (screen.windows.len().max(1) as u32));
            for (i, (_, progress)) in screen.windows.iter().enumerate() {
                all.push((*progress, next * i as u32, response(0.45)));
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
            all.iter().all(|(progress, ..)| self.scene.progress(*progress).is_none_or(|motion| motion.is_settled(time)))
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
            let rest = [screen.focus, screen.clock, screen.bar].map(|progress| (progress, Duration::ZERO, LEAVE));
            for (progress, wait, style) in rest.into_iter().chain(windows) {
                if let Some(motion) = self.scene.progress_mut(progress) {
                    let wait = if motion.is_settled(now) { wait } else { Duration::ZERO };
                    motion.to(now + wait, 0., style);
                }
            }
        }
        self.passage_ends_at(now + LEAVES);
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
                    (node.transform, node.opacity) = (Transform::default(), 1.0.into());
                }
                self.scene.remove_progress(*progress);
            }
            [screen.focus, screen.bar, screen.clock].into_iter().for_each(|it| self.scene.remove_progress(it));
            for role in [Role::Lock, Role::Panel] {
                let clock = self.clock_on(role, screen.output);
                if let Some(node) = clock.and_then(|clock| self.scene.node_mut(clock.node)) {
                    node.visible = true;
                }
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

//! Fingers and the pointer on the overview and the workspaces.

use dwerg_anim::{Release, Tracker, TrackerConfig};
use dwerg_layout::{Command, OutputId, Point, View, WindowId, WorkspaceId};
use dwerg_settings::{Action, keys::Gesture};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::grip::{Grip, Hand};
use crate::{
    State,
    strip::{Sideways, Swipe},
    surface::root_of,
};

/// How far they go before it is known which way, and how far the pointer goes before a press is a drag.
const DECIDES: f64 = 16.;
pub(crate) const DRAGS: f64 = 8.;
/// How far they go for the overview, and for one workspace.
const OVERVIEW: f64 = 300.;
const WORKSPACE: f64 = 400.;
/// The slowest release that goes on by itself, per second.
pub(crate) const FLING: f64 = 600.;
/// How far they go back before that is another direction, as a share of the way.
const TURNS: f64 = 0.02;
/// How near to a view it counts as there.
const ALMOST: f64 = 0.25;

/// What fingers and the pointer are in the middle of.
#[derive(Debug, Default)]
pub(super) struct Hands {
    grip: Grip<Moves>,
}

#[derive(Debug)]
enum Moves {
    /// It is not known yet which way they go. How many they are, how far they went, and what they do upwards and sideways.
    Begins(u32, Point, [Gesture; 2]),
    /// A button or a finger went down on the overview.
    Press(Press),
    /// It carries a preview away.
    Lifts,
    Overview {
        tracker: Tracker,
        upright: bool,
        /// The first and the last view that this swipe can reach.
        reach: (f64, f64),
        /// Which way they go, and the farthest that they were that way.
        way: Option<(View, bool, f64)>,
    },
    Switch(Switch),
    Strip(Swipe),
    /// Something is done at the end when they went far enough either way.
    Run {
        action: Action,
        tracker: Tracker,
        upright: bool,
    },
    Nothing,
}

/// The switch between the workspaces of an output.
#[derive(Debug)]
struct Switch {
    output: OutputId,
    tracker: Tracker,
    upright: bool,
    distance: f64,
    /// The workspaces that it counts.
    order: Vec<(usize, WorkspaceId)>,
    /// Where the hand was last on the desktop, when it is one that points.
    last: Point,
}

// The desktop can still have empty previews in flight. Map the gesture back to their screen positions.
fn slide_index(order: &[(usize, WorkspaceId)], value: f64) -> f64 {
    let i = (value as usize).min(order.len().saturating_sub(1));
    let Some(&(from, _)) = order.get(i) else { return value };
    let span = order.get(i + 1).map_or(1, |(to, _)| to - from);
    from as f64 + (value - i as f64) * if value < 0. { 1. } else { span as f64 }
}

#[derive(Debug)]
struct Press {
    on: Pressed,
    from: Point,
}

#[derive(Clone, Copy, Debug)]
enum Pressed {
    Window(WindowId),
    /// The background, or the wallpaper of a workspace.
    Behind(Option<(OutputId, WorkspaceId)>),
}

/// Whose the fingers that swipe are.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Swiped {
    Desktop,
    App,
    /// The app's from now on, which has not heard yet of so many fingers that went so far.
    AppNow(u32, Point),
}

impl Hands {
    pub fn has_overview(&self) -> bool {
        matches!(self.grip.what(), Some(Moves::Overview { .. }))
    }

    /// Something else sends the overview somewhere. The fingers do nothing until they are lifted.
    pub fn let_go(&mut self) {
        if self.has_overview()
            && let Some(hand) = self.grip.hand()
        {
            self.grip.take(hand);
            self.grip.put(Moves::Nothing);
        }
    }
}

/// How far fingers go up, or to the left.
fn along(by: Point, upright: bool) -> f64 {
    if upright { -by.y } else { -by.x }
}

fn view(at: f64) -> View {
    match at.round() as i32 {
        ..=0 => View::Desktop,
        1 => View::Windows,
        _ => View::Apps,
    }
}

impl State {
    /// The display on which a hand moves the desktop, or a preview.
    pub(crate) fn swiped(&self) -> Option<OutputId> {
        match self.desktop.hands.grip.what()? {
            Moves::Nothing => None,
            Moves::Switch(switch) => Some(switch.output),
            Moves::Strip(swipe) => Some(swipe.output),
            Moves::Press(press) => self.output_at(press.from),
            Moves::Lifts => self.preview_held_at().and_then(|at| self.output_at(at)),
            Moves::Begins(..) | Moves::Overview { .. } | Moves::Run { .. } => self.output_in_use(),
        }
    }

    /// Fingers begin to move on the touchpad. False when they are not for the desktop.
    pub(crate) fn desktop_swipe_begun(&mut self, fingers: u32) -> bool {
        // The end of the last one may never have come.
        self.desktop_swipe_ended(true);
        let output = self.output_in_use();
        let vertical = self.switch_output(output).or(output).is_some_and(|output| self.desktop.vertical(output));
        let layout = self.desktop.layout();
        let scrolling = !self.desktop.has_overview()
            && output
                .and_then(|output| layout.active_workspace(output))
                .and_then(|id| layout.layout(id))
                .is_some_and(|layout| layout.name() == "scrolling");
        let does = self.settings.swipe_gestures(fingers, vertical, scrolling);
        let takes = does != [Gesture::None; 2] && !self.is_modal();
        if takes {
            self.desktop.hands.grip.begin(Hand::Touchpad, Moves::Begins(fingers, Point::default(), does));
        }
        takes
    }

    pub(crate) fn desktop_swipe_moved(&mut self, by: Point) -> Swiped {
        let Some(motion) = self.desktop.hands.grip.take(Hand::Touchpad) else {
            return if self.desktop.hands.grip.is_down(Hand::Touchpad) { Swiped::Desktop } else { Swiped::App };
        };
        let motion = match motion {
            Moves::Begins(fingers, sum, does) => {
                let sum = Point::new(sum.x + by.x, sum.y + by.y);
                let (x, y) = (sum.x.abs(), sum.y.abs());
                // A slightly staggered landing can start a sideways swipe on the
                // diagonal. Give it another finger-width before locking the axis.
                let distance = x.hypot(y);
                let diagonal = does[1] == Gesture::Sideways && x.min(y) * 1.5 >= x.max(y);
                let upright = if diagonal { y > x * 1.2 } else { y >= x };
                match if upright { does[0] } else { does[1] } {
                    _ if distance < DECIDES || diagonal && distance < 2. * DECIDES => Moves::Begins(fingers, sum, does),
                    Gesture::None => {
                        self.desktop.hands.grip.end(Hand::Touchpad);
                        return Swiped::AppNow(fingers, sum);
                    }
                    gesture => self.swipe_taken(gesture, upright, along(sum, upright) > 0.),
                }
            }
            Moves::Overview { tracker, upright, reach, way } => {
                self.overview_moved(tracker, upright, reach, way, along(by, upright))
            }
            Moves::Switch(switch) => {
                let by = along(by, switch.upright);
                self.switch_moved(switch, by)
            }
            Moves::Strip(swipe) => self.strip_swiped(swipe, along(by, false)).map_or(Moves::Nothing, Moves::Strip),
            Moves::Run { action, mut tracker, upright } => {
                tracker.update(self.hand_time(), along(by, upright));
                Moves::Run { action, tracker, upright }
            }
            other => other,
        };
        self.desktop.hands.grip.put(motion);
        Swiped::Desktop
    }

    pub(crate) fn desktop_swipe_ended(&mut self, cancelled: bool) -> bool {
        let was_down = self.desktop.hands.grip.is_down(Hand::Touchpad);
        if let Some(motion) = self.desktop.hands.grip.end(Hand::Touchpad) {
            self.let_go(motion, cancelled);
        }
        was_down
    }

    fn swipe_taken(&mut self, gesture: Gesture, upright: bool, ahead: bool) -> Moves {
        let factor = self.settings.gestures.distance;
        match gesture {
            Gesture::Overview if self.may_act(Action::Overview) => self.overview_taken(upright),
            Gesture::Workspaces | Gesture::Sideways if self.may_act(Action::WorkspaceNext) => {
                let distance = WORKSPACE * factor;
                let output = if gesture == Gesture::Sideways && !upright {
                    match self.sideways_taken(ahead, distance) {
                        Sideways::Strip(swipe) => return Moves::Strip(*swipe),
                        Sideways::Empty => return Moves::Nothing,
                        Sideways::Workspaces(output) => output,
                    }
                } else {
                    None
                };
                let taken = self.switch_taken(output, upright, distance, Point::default());
                taken.unwrap_or(Moves::Nothing)
            }
            Gesture::Run(action) => {
                let distance = if upright { OVERVIEW } else { WORKSPACE } * factor;
                let config = TrackerConfig { stops: vec![-1., 0., 1.], distance, fling: FLING, long: false };
                Moves::Run { action, tracker: Tracker::new(config, self.hand_time(), 0.), upright }
            }
            _ => Moves::Nothing,
        }
    }

    /// Fingers that pinch have the overview. False when another hand has something already.
    pub(crate) fn overview_pinched(&mut self) -> bool {
        let grip = &mut self.desktop.hands.grip;
        grip.begin(Hand::Touchpad, Moves::Nothing);
        let has = grip.take(Hand::Touchpad).is_some();
        if has {
            let taken = self.overview_taken(true);
            self.desktop.hands.grip.put(taken);
        } else {
            self.desktop.hands.grip.end(Hand::Touchpad);
        }
        has
    }

    /// They move it by so many steps.
    pub(crate) fn overview_pinched_by(&mut self, steps: f64) {
        self.desktop_swipe_moved(Point::new(0., -steps * OVERVIEW * self.settings.gestures.distance));
    }

    fn overview_taken(&mut self, upright: bool) -> Moves {
        let (now, shown) = (self.hand_time(), self.moment());
        self.begin_overview();
        let mut value = 0.;
        if let Some(progress) = self.scene.progress(self.desktop.overview) {
            value = progress.sample(shown).value;
        }
        if !self.settings.motion.reduced {
            // It is not there before the fingers have let go.
            if let Some(rests) = self.desktop.rests.take() {
                self.cancel(rests);
            }
            self.scene.turn(self.desktop.overview, shown, None);
            if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
                progress.jump(value);
            }
        }
        // One view further each way, and two when the first is all but there.
        let reach = (((value - ALMOST).ceil() - 1.).max(0.), ((value + ALMOST).floor() + 1.).min(2.));
        let stops = [0., 1., 2.].into_iter().filter(|stop| *stop >= reach.0 && *stop <= reach.1).collect();
        let config =
            TrackerConfig { stops, distance: OVERVIEW * self.settings.gestures.distance, fling: FLING, long: false };
        Moves::Overview { tracker: Tracker::new(config, now, value), upright, reach, way: None }
    }

    fn overview_moved(
        &mut self,
        mut tracker: Tracker,
        upright: bool,
        reach: (f64, f64),
        way: Option<(View, bool, f64)>,
        by: f64,
    ) -> Moves {
        let before = tracker.value();
        let value = tracker.update(self.hand_time(), by);
        if value == before {
            return Moves::Overview { tracker, upright, reach, way };
        }
        let up = match way {
            None => value > before,
            Some((_, true, farthest)) => value > farthest - TURNS,
            Some((_, false, farthest)) => value > farthest + TURNS,
        };
        let beyond =
            |to: View| if up { value > f64::from(to as u8) + TURNS } else { value < f64::from(to as u8) - TURNS };
        let to = match way {
            // Fingers that stop at a view are not on their way to the next one.
            Some((to, same, _)) if same == up && !beyond(to) => to,
            _ => view(if up { value.floor() + 1. } else { value.ceil() - 1. }.clamp(reach.0, reach.1)),
        };
        let farthest = match way {
            Some((_, same, farthest)) if same == up => {
                if up {
                    value.max(farthest)
                } else {
                    value.min(farthest)
                }
            }
            _ => value,
        };
        if !self.settings.motion.reduced {
            if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
                progress.jump(value);
            }
            // Also when it is the same way as before: motion may have been reduced until now.
            if !self.desktop.goes || self.desktop.view != to {
                self.head_for(to);
            }
            self.redraw_all();
        }
        Moves::Overview { tracker, upright, reach, way: Some((to, up, farthest)) }
    }

    pub(crate) fn switch_output(&self, output: Option<OutputId>) -> Option<OutputId> {
        let several = |output: &OutputId| self.desktop.layout.workspaces(*output).count() > 1;
        output
            .or_else(|| self.output_in_use())
            .filter(several)
            .or_else(|| self.desktop.layout.primary_output().filter(several))
    }

    /// The switch between workspaces is under a finger or the pointer from now on: that of an output, or of the one in use,
    /// or the primary one when that has a single workspace.
    fn switch_taken(&mut self, output: Option<OutputId>, upright: bool, distance: f64, last: Point) -> Option<Moves> {
        let output = self.switch_output(output)?;
        let shown = self.moment();
        let order = self.switch_order(output);
        let tracker = self.switch_tracker(output, distance, shown, &order)?;
        let screen = self.desktop.screens.get_mut(&output)?;
        screen.held = true;
        if let Some(rests) = screen.rests.take() {
            self.cancel(rests);
        }
        if !self.settings.motion.reduced {
            self.slide_to(output, slide_index(&order, tracker.value()));
        }
        self.arrange();
        Some(Moves::Switch(Switch { output, tracker, upright, distance, order, last }))
    }

    // A removed preview can still be on screen under the fingers. The dynamic spare is still in the layout.
    fn swipe_destination(&self, output: OutputId, id: WorkspaceId) -> bool {
        let layout = &self.desktop.layout;
        (self.desktop.view != View::Desktop || layout.occupied(id)) && layout.workspaces(output).any(|w| w.id == id)
    }

    fn switch_order(&self, output: OutputId) -> Vec<(usize, WorkspaceId)> {
        let layout = &self.desktop.layout;
        let active = layout.active_workspace(output);
        self.desktop
            .screens
            .get(&output)
            .into_iter()
            .flat_map(|screen| screen.order())
            .enumerate()
            .filter(|(_, id)| Some(*id) == active || self.swipe_destination(output, *id))
            .collect()
    }

    fn switch_tracker(
        &self,
        output: OutputId,
        distance: f64,
        shown: dwerg_anim::Time,
        order: &[(usize, WorkspaceId)],
    ) -> Option<Tracker> {
        let screen = self.desktop.screens.get(&output)?;
        let value = self.scene.progress(screen.slide)?.sample(shown).value;
        let i = order.partition_point(|(at, _)| (*at as f64) <= value).saturating_sub(1);
        let from = order.get(i)?.0 as f64;
        let span = order.get(i + 1).map_or(1., |(to, _)| *to as f64 - from);
        let start = i as f64 + (value - from) / if value < from { 1. } else { span };
        let stops = (0..order.len()).map(|i| i as f64).collect();
        let long = self.desktop.view != View::Desktop;
        Some(Tracker::new(TrackerConfig { stops, distance, fling: FLING, long }, self.hand_time(), start))
    }

    /// The workspaces of an output give way by some pixels while something on the one in front is pulled past its end.
    pub(crate) fn push_workspaces(&mut self, output: OutputId, by: f64) {
        let (step, at, shown) = (self.desktop.step(output), self.front(output), self.moment());
        let Some(screen) = self.desktop.screens.get_mut(&output) else { return };
        if by == 0. && !screen.held {
            return;
        }
        let begins = !std::mem::replace(&mut screen.held, true);
        if begins {
            // A switch may still be on its way.
            let seen = self.scene.progress(screen.slide).map_or(at, |slide| slide.sample(shown).value);
            screen.pushed = seen - at;
        }
        let (pushed, rests) = (screen.pushed, screen.rests.take());
        if let Some(rests) = rests {
            self.cancel(rests);
        }
        self.slide_to(output, at + pushed + by / step);
        if by == 0. {
            self.let_workspaces_go(output, None);
        }
        if begins || by == 0. {
            self.arrange();
        }
    }

    /// They go to their place the next time that everything is laid out, at a speed in pixels or as a switch does.
    pub(crate) fn let_workspaces_go(&mut self, output: OutputId, release: Option<Release>) {
        let (step, at) = (self.desktop.step(output), self.front(output));
        let Some(screen) = self.desktop.screens.get_mut(&output).filter(|screen| screen.held) else { return };
        screen.held = false;
        screen.release = release.map(|release| Release { speed: release.speed / step, ..release });
        if self.settings.motion.reduced {
            self.slide_to(output, at);
        }
    }

    /// Where the workspace in front is among those that an output shows.
    fn front(&self, output: OutputId) -> f64 {
        let active = self.desktop.layout.active_workspace(output);
        let order = self.desktop.screens.get(&output).map(|screen| screen.order()).unwrap_or_default();
        order.iter().position(|id| Some(*id) == active).unwrap_or(0) as f64
    }

    /// What the fingers have of a strip that was laid out again.
    pub(crate) fn strip_changes_under_fingers(&mut self) {
        let grip = &mut self.desktop.hands.grip;
        if !matches!(grip.what(), Some(Moves::Strip(_))) {
            return;
        }
        let Some(Moves::Strip(swipe)) = grip.take(Hand::Touchpad) else { return };
        let mut next = self.swipe_with_changes(swipe);
        if let Some(swipe) = &mut next {
            self.show_swipe(swipe);
        }
        self.desktop.hands.grip.put(next.map_or(Moves::Nothing, Moves::Strip));
    }

    fn slide_to(&mut self, output: OutputId, to: f64) {
        let Some(screen) = self.desktop.screens.get(&output) else { return };
        for (progress, to) in [(screen.slide, to), (screen.dots, screen.known_at(to))] {
            if let Some(progress) = self.scene.progress_mut(progress) {
                progress.jump(to);
            }
        }
    }

    fn switch_moved(&mut self, mut switch: Switch, by: f64) -> Moves {
        let output = switch.output;
        // One came or went under the finger.
        let now = self.switch_order(output);
        if now != switch.order {
            switch.order = now;
            let again = self.switch_tracker(output, switch.distance, self.now(), &switch.order);
            let Some(again) = again else { return Moves::Nothing };
            switch.tracker = again;
        }
        let value = switch.tracker.update(self.hand_time(), by);
        if !self.settings.motion.reduced {
            self.slide_to(output, slide_index(&switch.order, value));
            self.redraw_all();
        }
        Moves::Switch(switch)
    }

    fn let_go(&mut self, motion: Moves, cancelled: bool) {
        let now = self.hand_time();
        let release = |tracker: Tracker| if cancelled { tracker.cancel(now) } else { tracker.release(now) };
        match motion {
            Moves::Overview { tracker, .. } => {
                let release = release(tracker);
                self.go(view(release.target), |motion, now| motion.release(now, release));
            }
            Moves::Switch(Switch { output, tracker, order, .. }) => {
                let release = release(tracker);
                let Some(screen) = self.desktop.screens.get_mut(&output) else { return };
                (screen.held, screen.release) = (false, Some(release));
                let to = order.get(release.target as usize).map(|(_, id)| *id);
                let active = self.desktop.layout.active_workspace(output);
                match to.filter(|to| Some(*to) != active && self.swipe_destination(output, *to)) {
                    Some(to) => self.apply(Command::ActivateWorkspace(to)),
                    None => self.arrange(),
                }
                self.redraw_all();
            }
            Moves::Strip(swipe) => self.strip_let_go(swipe, cancelled),
            Moves::Run { action, tracker, .. } => {
                if release(tracker).target != 0. {
                    self.act_for_hands(action);
                }
            }
            Moves::Lifts => drop(self.set_preview_down(!cancelled)),
            Moves::Begins(..) | Moves::Press(_) | Moves::Nothing => {}
        }
    }

    /// A press on the overview, on a window or behind them. False when it is not for the desktop.
    pub(crate) fn overview_pressed(&mut self, root: Option<&WlSurface>, at: Point, hand: Hand) -> bool {
        if self.desktop.view == View::Desktop || self.is_modal() {
            return false;
        }
        let on = match root {
            Some(root) => match self.xdg.window(root) {
                Some(window) => Pressed::Window(window),
                None => return false,
            },
            None if self.menu_pressed(hand, at) => return true,
            None => Pressed::Behind(self.workspace_at(at)),
        };
        if !self.awaits_picker() {
            self.desktop.hands.grip.begin(hand, Moves::Press(Press { on, from: at }));
        }
        true
    }

    /// Whether a hand went down on the overview and has not moved since.
    pub(crate) fn presses_overview(&self, hand: Hand) -> bool {
        let grip = &self.desktop.hands.grip;
        grip.hand() == Some(hand) && matches!(grip.what(), Some(Moves::Press(_)))
    }

    /// The workspace whose wallpaper is seen at a point of the desktop.
    pub(crate) fn workspace_at(&self, at: Point) -> Option<(OutputId, WorkspaceId)> {
        let output = self.output_at(at)?;
        let (rect, screen) = (self.outputs.rect(output)?, self.desktop.screens.get(&output)?);
        let of = |node| screen.spaces.iter().find(|space| self.scene.children(space.back).contains(&node));
        let point = Point::new(at.x - rect.x, at.y - rect.y);
        let (node, _) = self.scene.hit(output, self.now(), point, |node, _| of(node).is_some())?;
        Some((output, of(node)?.id))
    }

    /// The pointer moved, whichever of its buttons is down.
    pub(crate) fn pointer_drags(&mut self, to: Point) {
        if let Some(hand @ Hand::Button(_)) = self.desktop.hands.grip.hand() {
            self.overview_dragged(hand, to);
        }
    }

    /// The pointer or the finger of a press moved.
    pub(crate) fn overview_dragged(&mut self, hand: Hand, to: Point) {
        let Some(motion) = self.desktop.hands.grip.take(hand) else { return };
        let motion = match motion {
            Moves::Press(press) if (to.x - press.from.x).hypot(to.y - press.from.y) < DRAGS => Moves::Press(press),
            Moves::Press(Press { on: Pressed::Behind(on), from }) => {
                let output = on.map(|(output, _)| output).or_else(|| self.output_at(from));
                let output = self.switch_output(output);
                let step = output.map(|output| self.desktop.step(output)).unwrap_or(WORKSPACE);
                let upright = output.is_some_and(|output| self.desktop.vertical(output));
                match self.switch_taken(output, upright, step, from) {
                    Some(motion) => self.drag_switch(motion, to),
                    None => Moves::Nothing,
                }
            }
            Moves::Press(Press { on: Pressed::Window(window), from }) => {
                if self.lift_preview(window, from, to) {
                    Moves::Lifts
                } else {
                    Moves::Nothing
                }
            }
            Moves::Lifts => {
                self.lifted_to(to);
                Moves::Lifts
            }
            other => self.drag_switch(other, to),
        };
        self.desktop.hands.grip.put(motion);
    }

    fn drag_switch(&mut self, motion: Moves, to: Point) -> Moves {
        match motion {
            Moves::Switch(switch) => {
                let by = if switch.upright { switch.last.y - to.y } else { switch.last.x - to.x };
                self.switch_moved(Switch { last: to, ..switch }, by)
            }
            other => other,
        }
    }

    /// The button or the finger of a press was lifted.
    pub(crate) fn overview_released(&mut self, hand: Hand) {
        match self.desktop.hands.grip.end(hand) {
            Some(Moves::Press(Press { on: Pressed::Window(window), .. })) => {
                self.show(View::Desktop);
                self.apply(Command::ActivateWindow(window));
            }
            Some(Moves::Press(Press { on: Pressed::Behind(Some((output, workspace))), .. }))
                if self.desktop.layout.active_workspace(output) != Some(workspace) =>
            {
                self.apply(Command::ActivateWorkspace(workspace));
            }
            Some(Moves::Press(_)) => self.show(View::Desktop),
            Some(motion) => self.let_go(motion, false),
            None => {}
        }
    }

    /// The presses of these hands turned out to mean something else, or nothing.
    pub(crate) fn overview_press_cancelled(&mut self, is_one: impl Fn(Hand) -> bool) {
        self.desktop.hands.grip.forget_others(&is_one);
        if let Some(hand) = self.desktop.hands.grip.hand().filter(|hand| is_one(*hand))
            && let Some(motion) = self.desktop.hands.grip.end(hand)
        {
            self.let_go(motion, true);
        }
    }

    /// Whether a surface is a window that is a preview now, or a popup of one. It gets no input.
    pub(crate) fn is_preview(&self, surface: &WlSurface) -> bool {
        self.desktop.view != View::Desktop
            && self.xdg.window(&self.xdg.base(&root_of(surface))).is_some_and(|id| !self.over_search(id))
    }

    /// Goes back from the apps to the windows and from there to the desktop. The search has the key first, to clear what is
    /// typed.
    pub(crate) fn leave_overview(&mut self) -> bool {
        let back = self.desktop.view != View::Desktop && self.shell_focus().is_none() && !self.is_modal();
        if back {
            self.show(if self.desktop.view == View::Apps { View::Windows } else { View::Desktop });
        }
        back
    }
}

//! Fingers, the pointer and keys on the overview and the workspaces. WP 2B has the keys and gestures of the settings and
//! takes the place of the first half of this.

use dwerg_anim::{Tracker, TrackerConfig};
use dwerg_layout::{Command, OutputId, Point, View, WindowId, WorkspaceId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::grip::{Grip, Hand};
use crate::{State, surface::root_of};

/// From `linux/input-event-codes.h`.
const SUPER: [u32; 2] = [125, 126];
const ESCAPE: u32 = 1;
const ONE: u32 = 2;
const NINE: u32 = 10;

/// How many fingers the desktop takes for itself.
const FINGERS: u32 = 3;
/// How far they go before it is known which way, and how far the pointer goes before a press is a drag.
const DECIDES: f64 = 16.;
const DRAGS: f64 = 8.;
/// How far they go for the overview, and for one workspace.
const OVERVIEW: f64 = 300.;
const WORKSPACE: f64 = 400.;
/// The slowest release that goes on by itself, per second.
const FLING: f64 = 600.;
/// How far they go back before that is another direction, as a share of the way.
const TURNS: f64 = 0.02;
/// How near to a view it counts as there.
const ALMOST: f64 = 0.25;

/// What fingers, pointer and keys are in the middle of.
#[derive(Debug, Default)]
pub(super) struct Hands {
    grip: Grip<Moves>,
    /// Super is down, and whether nothing else was pressed since.
    held: Option<bool>,
}

#[derive(Debug)]
enum Moves {
    /// It is not known yet what they do.
    Begins(Point),
    /// A button or a finger went down on the overview.
    Press(Press),
    Overview {
        tracker: Tracker,
        /// The first and the last view that this swipe can reach.
        reach: (f64, f64),
        /// Which way they go, and the farthest that they were that way.
        way: Option<(View, bool, f64)>,
    },
    Switch {
        output: OutputId,
        tracker: Tracker,
        distance: f64,
        /// The workspaces that it counts.
        order: Vec<WorkspaceId>,
        /// Where the hand was last on the desktop, when it is one that points.
        last: Point,
    },
    Nothing,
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

fn view(at: f64) -> View {
    match at.round() as i32 {
        ..=0 => View::Desktop,
        1 => View::Windows,
        _ => View::Apps,
    }
}

impl State {
    /// Fingers begin to move on the touchpad. False when they are not for the desktop.
    pub(crate) fn desktop_swipe_begun(&mut self, fingers: u32) -> bool {
        // The end of the last one may never have come.
        self.desktop_swipe_ended(true);
        let takes = fingers == FINGERS && !self.is_modal();
        if takes {
            self.desktop.hands.grip.begin(Hand::Touchpad, Moves::Begins(Point::default()));
        }
        takes
    }

    pub(crate) fn desktop_swipe_moved(&mut self, by: Point) -> bool {
        let Some(motion) = self.desktop.hands.grip.take(Hand::Touchpad) else {
            return self.desktop.hands.grip.is_down(Hand::Touchpad);
        };
        let motion = match motion {
            Moves::Begins(sum) => {
                let sum = Point::new(sum.x + by.x, sum.y + by.y);
                if sum.x.hypot(sum.y) < DECIDES {
                    Moves::Begins(sum)
                } else if sum.x.abs() > sum.y.abs() {
                    self.switch_taken(None, WORKSPACE, Point::default()).unwrap_or(Moves::Nothing)
                } else {
                    self.overview_taken()
                }
            }
            Moves::Overview { tracker, reach, way } => self.overview_moved(tracker, reach, way, -by.y),
            Moves::Switch { output, tracker, distance, order, last } => {
                self.switch_moved(output, tracker, distance, order, last, -by.x)
            }
            other => other,
        };
        self.desktop.hands.grip.put(motion);
        true
    }

    pub(crate) fn desktop_swipe_ended(&mut self, cancelled: bool) -> bool {
        let was_down = self.desktop.hands.grip.is_down(Hand::Touchpad);
        if let Some(motion) = self.desktop.hands.grip.end(Hand::Touchpad) {
            self.let_go(motion, cancelled);
        }
        was_down
    }

    fn overview_taken(&mut self) -> Moves {
        let (now, shown) = (self.now(), self.moment());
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
        let config = TrackerConfig { stops, distance: OVERVIEW, fling: FLING, long: false };
        Moves::Overview { tracker: Tracker::new(config, now, value), reach, way: None }
    }

    fn overview_moved(
        &mut self,
        mut tracker: Tracker,
        reach: (f64, f64),
        way: Option<(View, bool, f64)>,
        by: f64,
    ) -> Moves {
        let before = tracker.value();
        let value = tracker.update(self.now(), by);
        if value == before {
            return Moves::Overview { tracker, reach, way };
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
        Moves::Overview { tracker, reach, way: Some((to, up, farthest)) }
    }

    /// The switch between workspaces is under a finger or the pointer from now on: that of an output, or of the one in use,
    /// or the primary one when that has a single workspace.
    fn switch_taken(&mut self, output: Option<OutputId>, distance: f64, last: Point) -> Option<Moves> {
        let several = |output: &OutputId| self.desktop.layout.workspaces(*output).count() > 1;
        let primary = || self.desktop.layout.primary_output().filter(several);
        let output = output.or_else(|| self.output_in_use()).filter(several).or_else(primary)?;
        let shown = self.moment();
        let screen = self.desktop.screens.get_mut(&output)?;
        screen.held = true;
        if let Some(rests) = screen.rests.take() {
            self.cancel(rests);
        }
        let tracker = self.switch_tracker(output, distance, shown)?;
        if !self.settings.motion.reduced {
            self.slide_to(output, tracker.value());
        }
        self.arrange();
        let order = self.desktop.screens.get(&output)?.order();
        Some(Moves::Switch { output, tracker, distance, order, last })
    }

    fn switch_tracker(&self, output: OutputId, distance: f64, shown: dwerg_anim::Time) -> Option<Tracker> {
        let screen = self.desktop.screens.get(&output)?;
        let value = self.scene.progress(screen.slide)?.sample(shown).value;
        let stops = (0..screen.spaces.len()).map(|i| i as f64).collect();
        let long = self.desktop.view != View::Desktop;
        Some(Tracker::new(TrackerConfig { stops, distance, fling: FLING, long }, self.now(), value))
    }

    fn slide_to(&mut self, output: OutputId, to: f64) {
        let Some(screen) = self.desktop.screens.get(&output) else { return };
        for (progress, to) in [(screen.slide, to), (screen.dots, screen.known_at(to))] {
            if let Some(progress) = self.scene.progress_mut(progress) {
                progress.jump(to);
            }
        }
    }

    fn switch_moved(
        &mut self,
        output: OutputId,
        mut tracker: Tracker,
        distance: f64,
        mut order: Vec<WorkspaceId>,
        last: Point,
        by: f64,
    ) -> Moves {
        let Some(screen) = self.desktop.screens.get(&output) else { return Moves::Nothing };
        // One came or went under the finger.
        let now = screen.order();
        if now != order {
            order = now;
            let Some(again) = self.switch_tracker(output, distance, self.now()) else { return Moves::Nothing };
            tracker = again;
        }
        let value = tracker.update(self.now(), by);
        if !self.settings.motion.reduced {
            self.slide_to(output, value);
            self.redraw_all();
        }
        Moves::Switch { output, tracker, distance, order, last }
    }

    fn let_go(&mut self, motion: Moves, cancelled: bool) {
        let now = self.now();
        let release = |tracker: Tracker| if cancelled { tracker.cancel(now) } else { tracker.release(now) };
        match motion {
            Moves::Overview { tracker, .. } => {
                let release = release(tracker);
                self.go(view(release.target), |motion, now| motion.release(now, release));
            }
            Moves::Switch { output, tracker, order, .. } => {
                let release = release(tracker);
                let Some(screen) = self.desktop.screens.get_mut(&output) else { return };
                (screen.held, screen.release) = (false, Some(release));
                let to = order.get(release.target as usize).copied();
                let active = self.desktop.layout.active_workspace(output);
                let there = |id: &WorkspaceId| self.desktop.layout.workspaces(output).any(|other| other.id == *id);
                match to.filter(|to| Some(*to) != active && there(to)) {
                    Some(to) => self.apply(Command::ActivateWorkspace(to)),
                    None => self.arrange(),
                }
                self.redraw_all();
            }
            Moves::Begins(_) | Moves::Press(_) | Moves::Nothing => {}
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
            None => Pressed::Behind(self.workspace_at(at)),
        };
        self.desktop.hands.grip.begin(hand, Moves::Press(Press { on, from: at }));
        true
    }

    /// The workspace whose wallpaper is seen at a point of the desktop.
    fn workspace_at(&self, at: Point) -> Option<(OutputId, WorkspaceId)> {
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
                let step = output.map(|output| self.desktop.step(output)).unwrap_or(WORKSPACE);
                match self.switch_taken(output, step, from) {
                    Some(motion) => self.drag_switch(motion, to),
                    None => Moves::Nothing,
                }
            }
            Moves::Press(_) => Moves::Nothing,
            other => self.drag_switch(other, to),
        };
        self.desktop.hands.grip.put(motion);
    }

    fn drag_switch(&mut self, motion: Moves, to: Point) -> Moves {
        match motion {
            Moves::Switch { output, tracker, distance, order, last } => {
                self.switch_moved(output, tracker, distance, order, to, last.x - to.x)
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

    /// The fingers on a screen turned out to mean something else.
    pub(crate) fn overview_press_cancelled(&mut self) {
        let is_finger = |hand| matches!(hand, Hand::Finger(_));
        self.desktop.hands.grip.forget_others(is_finger);
        if let Some(hand) = self.desktop.hands.grip.hand().filter(|hand| is_finger(*hand))
            && let Some(motion) = self.desktop.hands.grip.end(hand)
        {
            self.let_go(motion, true);
        }
    }

    /// Whether a surface is a window that is a preview now, or a popup of one. It gets no input.
    pub(crate) fn is_preview(&self, surface: &WlSurface) -> bool {
        self.desktop.view != View::Desktop && self.xdg.window(&self.xdg.base(&root_of(surface))).is_some()
    }

    /// Whatever hands have begun is over, and what they still hold means nothing when they let go of it.
    pub(crate) fn stop_hands(&mut self) {
        self.desktop.hands.held = None;
        if let Some(hand) = self.desktop.hands.grip.hand()
            && let Some(motion) = self.desktop.hands.grip.end(hand)
        {
            self.let_go(motion, true);
        }
    }

    /// Super is held for something else than the overview.
    pub(crate) fn super_used(&mut self) {
        self.desktop.hands.held = self.desktop.hands.held.map(|_| false);
    }

    /// A key went down. True when the desktop takes it.
    pub(crate) fn desktop_key(&mut self, key: u32) -> bool {
        if self.is_modal() {
            return false;
        }
        if SUPER.contains(&key) {
            self.desktop.hands.held = Some(true);
            return true;
        }
        if let Some(alone) = &mut self.desktop.hands.held {
            *alone = false;
            if (ONE..=NINE).contains(&key) {
                if let Some(workspace) = self.desktop.layout.numbered((key - ONE) as usize + 1) {
                    self.apply(Command::ActivateWorkspace(workspace));
                }
                return true;
            }
        }
        // The search has it first, to clear what is typed.
        let back = key == ESCAPE && self.desktop.view != View::Desktop && self.shell_focus().is_none();
        if back {
            self.show(if self.desktop.view == View::Apps { View::Windows } else { View::Desktop });
        }
        back
    }

    /// A key was let go. Super alone opens the overview, goes on to the apps while that is on its way, and closes it.
    pub(crate) fn desktop_key_up(&mut self, key: u32) {
        if !SUPER.contains(&key) || self.desktop.hands.held.take() != Some(true) {
            return;
        }
        self.show(match self.desktop.view {
            View::Desktop => View::Windows,
            View::Windows if self.desktop.rested == View::Desktop => View::Apps,
            _ => View::Desktop,
        });
    }
}

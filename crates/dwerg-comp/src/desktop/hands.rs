//! Fingers, the pointer and keys on the overview and the workspaces. WP 2B has the keys and gestures of the settings and
//! takes the place of the first half of this.

use dwerg_anim::{Tracker, TrackerConfig};
use dwerg_layout::{Command, OutputId, Point, View, WindowId, WorkspaceId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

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
    motion: Option<Moves>,
    press: Option<Press>,
    /// Super is down, and whether nothing else was pressed since.
    held: Option<bool>,
}

#[derive(Debug)]
enum Moves {
    /// It is not known yet what they do.
    Begins(Point),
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
    },
    Nothing,
}

/// A button or a finger went down on the overview.
#[derive(Debug)]
struct Press {
    on: Pressed,
    from: Point,
    last: Point,
    drags: bool,
}

#[derive(Clone, Copy, Debug)]
enum Pressed {
    Window(WindowId),
    /// The background, or the wallpaper of a workspace.
    Behind(Option<(OutputId, WorkspaceId)>),
}

impl Hands {
    pub fn has_overview(&self) -> bool {
        matches!(self.motion, Some(Moves::Overview { .. }))
    }

    /// Something else sends the overview somewhere. The fingers do nothing until they are lifted.
    pub fn let_go(&mut self) {
        if self.has_overview() {
            self.motion = Some(Moves::Nothing);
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
        let takes = fingers == FINGERS && self.shell_modal().is_none();
        self.desktop.hands.motion = takes.then(|| Moves::Begins(Point::default()));
        takes
    }

    pub(crate) fn desktop_swipe_moved(&mut self, by: Point) -> bool {
        let Some(motion) = self.desktop.hands.motion.take() else { return false };
        let motion = match motion {
            Moves::Begins(sum) => {
                let sum = Point::new(sum.x + by.x, sum.y + by.y);
                if sum.x.hypot(sum.y) < DECIDES {
                    Moves::Begins(sum)
                } else if sum.x.abs() > sum.y.abs() {
                    self.switch_taken(None, WORKSPACE).unwrap_or(Moves::Nothing)
                } else {
                    self.overview_taken()
                }
            }
            Moves::Overview { tracker, reach, way } => self.overview_moved(tracker, reach, way, -by.y),
            Moves::Switch { output, tracker, distance, order } => {
                self.switch_moved(output, tracker, distance, order, -by.x)
            }
            Moves::Nothing => Moves::Nothing,
        };
        self.desktop.hands.motion = Some(motion);
        true
    }

    pub(crate) fn desktop_swipe_ended(&mut self, cancelled: bool) -> bool {
        let Some(motion) = self.desktop.hands.motion.take() else { return false };
        self.let_go(motion, cancelled);
        true
    }

    fn overview_taken(&mut self) -> Moves {
        let (now, shown) = (self.now(), self.moment());
        self.begin_overview();
        let mut value = 0.;
        if let Some(progress) = self.scene.progress(self.desktop.overview) {
            value = progress.sample(shown).value;
        }
        if !self.settings.appearance.reduced_motion {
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
        if !self.settings.appearance.reduced_motion {
            if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
                progress.jump(value);
            }
            if way.is_none_or(|(before, ..)| before != to) {
                self.head_for(to);
            }
            self.redraw_all();
        }
        Moves::Overview { tracker, reach, way: Some((to, up, farthest)) }
    }

    /// The switch between workspaces is under a finger or the pointer from now on: that of an output, or of the one in use,
    /// or the primary one when that has a single workspace.
    fn switch_taken(&mut self, output: Option<OutputId>, distance: f64) -> Option<Moves> {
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
        if !self.settings.appearance.reduced_motion {
            self.slide_to(output, tracker.value());
        }
        self.arrange();
        let order = self.desktop.screens.get(&output)?.order();
        Some(Moves::Switch { output, tracker, distance, order })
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
        if !self.settings.appearance.reduced_motion {
            self.slide_to(output, value);
            self.redraw_all();
        }
        Moves::Switch { output, tracker, distance, order }
    }

    fn let_go(&mut self, motion: Moves, cancelled: bool) {
        let now = self.now();
        let release = |tracker: Tracker| if cancelled { tracker.cancel(now) } else { tracker.release(now) };
        match motion {
            Moves::Overview { tracker, way, .. } => {
                let release = release(tracker);
                let to = view(release.target);
                if way.is_some_and(|(before, ..)| before == to) && !self.settings.appearance.reduced_motion {
                    return self.send(|motion, now| motion.release(now, release));
                }
                self.go(to, |motion, now| motion.release(now, release));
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
            Moves::Begins(_) | Moves::Nothing => {}
        }
    }

    /// A press on the overview, on a window or behind them. False when it is not for the desktop.
    pub(crate) fn overview_pressed(&mut self, root: Option<&WlSurface>, at: Point) -> bool {
        if self.desktop.view == View::Desktop || self.shell_modal().is_some() {
            return false;
        }
        if self.desktop.hands.press.is_some() {
            return true;
        }
        let on = match root {
            Some(root) => match self.xdg.window(root) {
                Some(window) => Pressed::Window(window),
                None => return false,
            },
            None => Pressed::Behind(self.workspace_at(at)),
        };
        self.desktop.hands.press = Some(Press { on, from: at, last: at, drags: false });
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

    /// The pointer or the finger of that press moved.
    pub(crate) fn overview_dragged(&mut self, to: Point) {
        let Some(mut press) = self.desktop.hands.press.take() else { return };
        let by = to.x - press.last.x;
        press.last = to;
        if press.drags {
            self.drag_switch(by);
        } else if (to.x - press.from.x).hypot(to.y - press.from.y) >= DRAGS {
            press.drags = true;
            if let Pressed::Behind(on) = press.on {
                let output = on.map(|(output, _)| output).or_else(|| self.output_at(press.from));
                let step = output.map(|output| self.desktop.step(output));
                self.desktop.hands.motion = self.switch_taken(output, step.unwrap_or(WORKSPACE));
                self.drag_switch(to.x - press.from.x);
            }
        }
        self.desktop.hands.press = Some(press);
    }

    fn drag_switch(&mut self, by: f64) {
        if let Some(Moves::Switch { output, tracker, distance, order }) = self.desktop.hands.motion.take() {
            self.desktop.hands.motion = Some(self.switch_moved(output, tracker, distance, order, -by));
        }
    }

    /// The button or the finger of that press was lifted.
    pub(crate) fn overview_released(&mut self) {
        let Some(press) = self.desktop.hands.press.take() else { return };
        if press.drags {
            if let Some(motion) = self.desktop.hands.motion.take() {
                self.let_go(motion, false);
            }
            return;
        }
        match press.on {
            Pressed::Window(window) => {
                self.show(View::Desktop);
                self.apply(Command::ActivateWindow(window));
            }
            Pressed::Behind(Some((output, workspace)))
                if self.desktop.layout.active_workspace(output) != Some(workspace) =>
            {
                self.apply(Command::ActivateWorkspace(workspace));
            }
            Pressed::Behind(_) => self.show(View::Desktop),
        }
    }

    /// The press turned out to mean something else.
    pub(crate) fn overview_press_cancelled(&mut self) {
        if self.desktop.hands.press.take().is_some_and(|press| press.drags)
            && let Some(motion) = self.desktop.hands.motion.take()
        {
            self.let_go(motion, true);
        }
    }

    /// Whether a surface is a window that is a preview now, or a popup of one. It gets no input.
    pub(crate) fn is_preview(&self, surface: &WlSurface) -> bool {
        self.desktop.view != View::Desktop && self.xdg.window(&self.xdg.base(&root_of(surface))).is_some()
    }

    /// Super is held for something else than the overview.
    pub(crate) fn super_used(&mut self) {
        self.desktop.hands.held = self.desktop.hands.held.map(|_| false);
    }

    /// A key went down. True when the desktop takes it.
    pub(crate) fn desktop_key(&mut self, key: u32) -> bool {
        if self.shell_modal().is_some() {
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

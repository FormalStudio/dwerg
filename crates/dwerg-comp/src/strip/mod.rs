//! Windows that are laid out: how they get to another place, and the strip that goes past an output.
//!
//! [`dwerg_layout`] says where everything rests. A window that has another place then goes there by the spring, and what
//! moves a whole strip is one offset that all of its windows have. No window hears a size of any of that.

mod bar;
pub(crate) mod choice;
mod keys;
mod menu;
mod rules;
mod swipe;

use std::collections::BTreeMap;

use dwerg_anim::{Motion, Release, Sample, Spring, Time};
use dwerg_layout::{Desktop, Extent, Layout, Level, OutputId, Scroll, WindowId, WorkspaceId};
use dwerg_scene::{ProgressId, Value};
use dwerg_settings::Monitor;

pub(crate) use menu::LongPress;
pub(crate) use swipe::{Sideways, Swipe};

use crate::{State, TimerId, shell::rests_at};

/// How far the windows of a workspace are from where the layout has its strip.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Offset {
    /// On its way to nothing.
    left: Motion,
    /// The [`dwerg_layout::Scroll::view`] that this counts from, or none where there is no strip.
    view: Option<f64>,
    /// It was sent somewhere since it was asked last.
    begins: bool,
    /// The last time it was there at once.
    jumped: bool,
    /// Fingers have it, with the first column that is seen: a window of that, and where in the strip it is.
    held: Option<(WindowId, f64)>,
    /// What brings it to its place after them.
    spring: Option<Spring>,
}

impl Offset {
    /// The strip rests somewhere else, and goes on from where it is seen. `jumps` when it follows the hand and is there at
    /// once.
    pub fn follow(&mut self, strip: Option<&Scroll>, now: Time, jumps: bool) {
        let view = strip.map(|strip| strip.view);
        let by = self.view.zip(view).map_or(0., |(before, view)| view - before);
        self.view = view;
        let spring = self.spring.take().unwrap_or(Spring::MOVE);
        if view.is_none() {
            (self.left, self.held) = (Motion::at(0.), None);
        } else if let Some((window, x)) = &mut self.held {
            // What is left of that column came or went, and the column stays under the fingers.
            let is = strip.and_then(|strip| strip.column(*window)).map_or(*x, |column| column.x);
            self.left.shift(by - (is - std::mem::replace(x, is)));
        } else if by != 0. && jumps {
            (self.begins, self.jumped) = (true, true);
        } else if by != 0. {
            let speed = self.left.sample(now).speed;
            self.left.shift(by);
            self.left.release(now, Release { target: 0., speed, spring });
            (self.begins, self.jumped) = (true, false);
        }
    }

    /// The fingers have a strip with its view here.
    pub fn hold(&mut self, strip: &Scroll, shown: f64) {
        self.left = Motion::at(strip.view - shown);
        let first = strip.columns.iter().find(|column| column.x + column.width > shown);
        self.held = first.or(strip.columns.last()).and_then(|column| Some((*column.windows.first()?, column.x)));
    }

    /// The fingers let it go at a speed, to the place it has or gets now.
    pub fn let_go(&mut self, now: Time, release: Release) {
        self.left.release(now, Release { target: 0., speed: -release.speed, ..release });
        (self.held, self.begins, self.jumped, self.spring) = (None, true, false, Some(release.spring));
    }

    /// Whether it was sent somewhere, once for each time.
    pub fn begins(&mut self) -> bool {
        std::mem::take(&mut self.begins)
    }

    pub fn at(&self, now: Time) -> Sample {
        self.left.sample(now)
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// It is at its place at once.
    pub fn jump(&mut self) {
        self.left = Motion::at(0.);
    }

    /// Whether nothing moves it by itself. Fingers may have it.
    pub fn is_settled(&self, now: Time) -> bool {
        self.left.is_settled(now)
    }

    /// Whether it is where the layout has it, to stay there.
    pub fn rests(&self, now: Time) -> bool {
        self.held.is_none() && self.is_settled(now)
    }

    /// For the nodes of the strip's windows. There is none of it in the overview, which shows all of them.
    pub fn value(&self, overview: ProgressId, views: usize) -> Value {
        if views < 2 || self.left == Motion::at(0.) {
            return Value::Own(self.left);
        }
        Value::Shared { progress: overview, stops: vec![(0., self.left), (1., Motion::at(0.))] }
    }
}

/// How a window goes along with what is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Part {
    /// Not at all: it lies where the user put it.
    #[default]
    None,
    /// In a tree, which moves by nothing but its own changes.
    Tree,
    /// In a strip, as a column, a part of one, or a dialog of one.
    Strip,
}

/// What a window is a part of.
pub(crate) fn part(layout: &Desktop, id: WindowId) -> Part {
    let mut at = layout.window(id);
    while let Some(window) = at {
        if layout.is_laid_out(window.id) {
            let strip = layout.strip(window.workspace).is_some_and(|strip| strip.column(window.id).is_some());
            return if strip { Part::Strip } else { Part::Tree };
        }
        // One that the user keeps in sight stays there, and so do its dialogs.
        if window.state.sticky || window.state.level != Level::Normal {
            return Part::None;
        }
        at = window.parent.and_then(|parent| layout.window(parent));
    }
    Part::None
}

/// The timers for strips that move, and which layouts the user chose.
#[derive(Debug, Default)]
pub(crate) struct Strips {
    rests: BTreeMap<WorkspaceId, TimerId>,
    bars: BTreeMap<OutputId, bar::Bar>,
    /// The key that goes through the layouts is held.
    pub(crate) choice: Option<choice::Choice>,
    /// Those of displays. A monitor keeps its number while the session lasts.
    of_outputs: BTreeMap<OutputId, &'static dyn Layout>,
    /// Which monitor each display is or was, for what the file says of it.
    pub(crate) monitors: BTreeMap<OutputId, Monitor>,
    /// What the shell was told of each workspace.
    told: BTreeMap<WorkspaceId, (&'static str, bool)>,
}

impl State {
    /// After a change of the layout: what waits until a strip rests is done when it does, and the windows that come into
    /// the picture on the way draw at once.
    pub(crate) fn strips_begin(&mut self) {
        let now = self.now();
        for (workspace, offset) in self.desktop.strips_sent() {
            if offset.jumped {
                // With reduced motion the bar is all that says where the view went. Else a hand has the strip, or it is on
                // another display.
                if self.settings.motion.reduced {
                    self.show_bar(workspace);
                }
                continue;
            }
            let there = rests_at(now, |time| offset.is_settled(time));
            let timer = self.at(there, move |state| state.strip_is_there(workspace));
            if let Some(before) = self.strips.rests.insert(workspace, timer) {
                self.cancel(before);
            }
            let shown = self.moment();
            if let Some(view) = self.desktop.layout().strip(workspace).map(|strip| strip.view) {
                let seen = view - offset.at(shown).value;
                self.wake_strip(workspace, (seen.min(view), seen.max(view)), None);
            }
            self.show_bar(workspace);
        }
        self.bars_follow();
        self.strip_changes_under_fingers();
    }

    fn strip_is_there(&mut self, workspace: WorkspaceId) {
        self.strips.rests.remove(&workspace);
        self.arrange();
        self.redraw_all();
    }

    /// Has the windows draw that are seen while the view goes from one place to another, but for those that are seen between
    /// two others.
    fn wake_strip(&mut self, workspace: WorkspaceId, views: (f64, f64), but: Option<(f64, f64)>) {
        let layout = self.desktop.layout();
        let output = layout.outputs().find(|output| layout.workspaces(output.id).any(|on| on.id == workspace));
        let Some((output, strip)) = output.zip(layout.strip(workspace)) else { return };
        let area = output.work_area().x + layout.rules().tiling.outer_gap - output.rect.x;
        let is_seen = |column: &Extent, (from, to): (f64, f64)| {
            column.x + column.width > from - area && column.x < to - area + output.rect.width
        };
        let columns = strip.columns.iter().filter(|column| is_seen(column, views));
        let columns = columns.filter(|column| !but.is_some_and(|but| is_seen(column, but)));
        let windows = columns.flat_map(|column| &column.windows);
        let roots: Vec<_> = windows.filter_map(|id| self.xdg.surface(*id).cloned()).collect();
        roots.iter().for_each(|root| self.wake_unseen(root));
    }
}

//! Windows that are laid out: how they get to another place, and the strip that goes past an output.
//!
//! [`dwerg_layout`] says where everything rests. A window that has another place then goes there by the spring, and what
//! moves a whole strip is one offset that all of its windows have. No window hears a size of any of that.

mod rules;

use std::collections::BTreeMap;

use dwerg_anim::{Motion, Release, Sample, Spring, Time};
use dwerg_layout::{Desktop, Level, WindowId, WorkspaceId};
use dwerg_scene::{ProgressId, Value};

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
}

impl Offset {
    /// The strip rests somewhere else, and goes on from where it is seen. `jumps` when it follows the hand and is there at
    /// once.
    pub fn follow(&mut self, view: Option<f64>, now: Time, jumps: bool) {
        let by = self.view.zip(view).map_or(0., |(before, view)| view - before);
        self.view = view;
        if view.is_none() {
            self.left = Motion::at(0.);
        } else if by != 0. && !jumps {
            let speed = self.left.sample(now).speed;
            self.left.shift(by);
            self.left.release(now, Release { target: 0., speed, spring: Spring::MOVE });
            self.begins = true;
        }
    }

    /// Whether it was sent somewhere, once for each time.
    pub fn begins(&mut self) -> bool {
        std::mem::take(&mut self.begins)
    }

    pub fn at(&self, now: Time) -> Sample {
        self.left.sample(now)
    }

    pub fn is_settled(&self, now: Time) -> bool {
        self.left.is_settled(now)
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

/// Where the layout has the strip of a workspace.
pub(crate) fn view(layout: &Desktop, workspace: WorkspaceId) -> Option<f64> {
    layout.strip(workspace).map(|strip| strip.view)
}

/// The timers for strips that move.
#[derive(Debug, Default)]
pub(crate) struct Strips {
    rests: BTreeMap<WorkspaceId, TimerId>,
}

impl State {
    /// After a change of the layout: what waits until a strip rests is done when it does, and the windows that come into
    /// the picture on the way draw at once.
    pub(crate) fn strips_begin(&mut self) {
        let now = self.now();
        for (workspace, offset) in self.desktop.strips_sent() {
            let there = rests_at(now, |time| offset.is_settled(time));
            let timer = self.at(there, move |state| state.strip_is_there(workspace));
            if let Some(before) = self.strips.rests.insert(workspace, timer) {
                self.cancel(before);
            }
            self.wake_strip(workspace);
        }
    }

    fn strip_is_there(&mut self, workspace: WorkspaceId) {
        self.strips.rests.remove(&workspace);
        self.arrange();
        self.refresh_pointer();
        self.redraw_all();
    }

    fn wake_strip(&mut self, workspace: WorkspaceId) {
        let windows = self.desktop.layout().strip(workspace).into_iter().flat_map(|strip| &strip.columns);
        let windows = windows.flat_map(|column| &column.windows);
        let roots: Vec<_> = windows.filter_map(|id| self.xdg.surface(*id).cloned()).collect();
        roots.iter().for_each(|root| self.wake_unseen(root));
    }
}

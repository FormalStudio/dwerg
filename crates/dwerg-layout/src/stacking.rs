//! Which window is over which. `Desktop::raised` has all windows in the order they were raised in, a dialog always after
//! its parent; what is drawn follows from that and the levels.

use crate::{Desktop, Level, Window, WindowId, WorkspaceId};

impl Desktop {
    /// The window and those it is a dialog of, up to the first.
    pub(crate) fn lineage(&self, id: WindowId) -> impl Iterator<Item = &Window> {
        std::iter::successors(self.windows.get(&id), |window| self.windows.get(&window.parent?))
    }

    /// Whether a window is `from` or a dialog of it, or of one of its dialogs.
    pub(crate) fn descends(&self, id: WindowId, from: WindowId) -> bool {
        self.lineage(id).any(|window| window.id == from)
    }

    /// The first window of a lineage.
    pub(crate) fn family(&self, id: WindowId) -> Option<WindowId> {
        self.lineage(id).last().map(|window| window.id)
    }

    /// Puts a window in front with its whole family, and in front of its siblings.
    pub(crate) fn raise(&mut self, id: WindowId) {
        let family = self.family(id);
        let mut order = std::mem::take(&mut self.raised);
        // Stable, so ancestors stay behind their dialogs.
        order.sort_by_key(|other| match self.family(*other) == family {
            false => 0,
            true if !self.descends(*other, id) => 1,
            true => 2,
        });
        self.raised = order;
    }

    /// Puts a new window into the order: in front, or, when it may not cover the window that has the focus, in front of
    /// its own family or behind that window's.
    pub(crate) fn insert_raised(&mut self, id: WindowId, in_front: bool) {
        let is_of = |other: &WindowId, family| self.family(*other) == family;
        let own = self.raised.iter().rposition(|other| is_of(other, self.family(id))).map(|last| last + 1);
        let focused =
            self.focus.and_then(|focus| self.raised.iter().position(|other| is_of(other, self.family(focus))));
        let at = own.or(focused).filter(|_| !in_front);
        self.raised.insert(at.unwrap_or(self.raised.len()), id);
    }

    /// The level a window is stacked on: its own, or that of a window it is a dialog of when that is higher. A window
    /// that is not there is on the normal one.
    pub fn level(&self, id: WindowId) -> Level {
        self.lineage(id).map(|window| window.state.level).max().unwrap_or_default()
    }

    /// Whether a window belongs over the panel while its workspace is shown: the fullscreen window in use with its
    /// dialogs, and every window on [`Level::OverFullscreen`].
    ///
    /// A fullscreen window is in use until another listed window is used after it. Then it stays fullscreen, and is under
    /// the panel and that window.
    pub fn is_over_panel(&self, id: WindowId) -> bool {
        let in_use = || self.fullscreen_in_use(self.windows.get(&id)?.workspace);
        self.level(id) == Level::OverFullscreen || in_use().is_some_and(|fullscreen| self.descends(id, fullscreen))
    }

    /// The fullscreen window of a workspace that nothing else was used after, but its own dialogs.
    fn fullscreen_in_use(&self, workspace: WorkspaceId) -> Option<WindowId> {
        let counts = |window: &&Window| {
            let on = window.workspace == workspace && window.listed && self.is_shown(window.id);
            on && self.level(window.id) < Level::OverFullscreen
        };
        let last = self.raised.iter().rev().filter_map(|id| self.windows.get(id)).find(counts)?;
        self.lineage(last.id).find(|window| window.state.fullscreen).map(|window| window.id)
    }

    /// The windows of a workspace, the lowest first.
    ///
    /// Within a level the one raised last is in front, and a dialog is on the level of its parent at least. A fullscreen
    /// window is over those that stay on top as long as nothing else was used after it.
    pub(crate) fn stacked(&self, workspace: WorkspaceId) -> Vec<WindowId> {
        let on = |id: &WindowId| self.windows.get(id).is_some_and(|w| w.workspace == workspace);
        let mut order: Vec<WindowId> = self.raised.iter().copied().filter(on).collect();
        let fullscreen = self.fullscreen_in_use(workspace);
        order.sort_by_key(|id| match self.level(*id) {
            Level::OverFullscreen => 3,
            _ if fullscreen.is_some_and(|fullscreen| self.descends(*id, fullscreen)) => 2,
            Level::Above => 1,
            Level::Normal => 0,
        });
        order
    }

    /// Whether a window is not minimized, nor one it is a dialog of.
    pub(crate) fn is_shown(&self, id: WindowId) -> bool {
        self.lineage(id).all(|window| !window.state.minimized)
    }

    /// Whether a window follows its output from workspace to workspace, or one it is a dialog of does.
    pub(crate) fn is_sticky(&self, id: WindowId) -> bool {
        self.lineage(id).any(|window| window.state.sticky)
    }
}

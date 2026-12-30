//! Which window is over which. `Desktop::raised` has all windows in the order they were raised in, a dialog always after
//! its parent; what is drawn follows from that and the levels.

use std::collections::BTreeSet;

use crate::{Desktop, Level, Window, WindowId, WorkspaceId};

impl Desktop {
    /// The window and those it is a dialog of, up to the first.
    pub(crate) fn lineage(&self, id: WindowId) -> impl Iterator<Item = &Window> {
        std::iter::successors(self.windows.get(&id), |window| self.windows.get(&window.parent?))
    }

    /// Whether a window is `from` or a dialog of it, or of one of its dialogs.
    pub fn descends(&self, id: WindowId, from: WindowId) -> bool {
        self.lineage(id).any(|window| window.id == from)
    }

    /// The first window of a lineage.
    pub(crate) fn family(&self, id: WindowId) -> Option<WindowId> {
        self.lineage(id).last().map(|window| window.id)
    }

    /// The families that come to the front with a window: its own, and those of the windows it is snapped together with.
    fn pack(&self, id: WindowId) -> BTreeSet<Option<WindowId>> {
        let family = self.family(id);
        let group = self.group(family.unwrap_or(id)).into_iter().map(|other| self.family(other));
        group.chain([family]).collect()
    }

    /// Puts a window in front with its whole family and its group, and in front of its siblings.
    pub(crate) fn raise(&mut self, id: WindowId) {
        let (family, pack) = (self.family(id), self.pack(id));
        let mut order = std::mem::take(&mut self.raised);
        // Stable, so ancestors stay behind their dialogs.
        order.sort_by_key(|other| match self.family(*other) {
            other if !pack.contains(&other) => 0,
            other if other != family => 1,
            _ if !self.descends(*other, id) => 2,
            _ => 3,
        });
        self.raised = order;
    }

    /// The families that come to the front with a window, the highest first: the first window of each, and all that is over
    /// that and not of its family.
    pub fn above(&self, id: WindowId) -> Vec<(WindowId, Vec<WindowId>)> {
        let pack = self.pack(id);
        let first = |(_, other): &(usize, &WindowId)| pack.contains(&Some(**other));
        let over = |(at, first): (usize, &WindowId)| {
            let others = self.raised.iter().skip(at).filter(|other| self.family(**other) != Some(*first));
            (*first, others.copied().collect())
        };
        self.raised.iter().enumerate().rev().filter(first).map(over).collect()
    }

    /// Puts a family under the lowest of these, unless it is there.
    pub(crate) fn lower(&mut self, id: WindowId, under: &[WindowId]) {
        let family = self.family(id);
        let is_own = |other: &WindowId| self.family(*other) == family;
        let (Some(at), Some(first)) =
            (self.raised.iter().position(|other| under.contains(other)), self.raised.iter().position(is_own))
        else {
            return;
        };
        if at < first {
            let (own, mut others): (Vec<_>, Vec<_>) = self.raised.iter().copied().partition(is_own);
            others.splice(at..at, own);
            self.raised = others;
        }
    }

    /// Whether [`Command::Raise`](crate::Command::Raise) would show more of a window: another one lies over it that is not
    /// over it for what it is.
    pub fn is_covered(&self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else { return false };
        let pack = self.pack(id);
        let on = |other: &Window| other.workspace == window.workspace;
        let rank = |other| self.rank(other, self.fullscreen_among(on));
        let order = self.stacked_among(on);
        order.into_iter().rev().take_while(|other| *other != id).any(|other| {
            let meets = self.windows.get(&other).is_some_and(|other| other.rect.meets(window.rect));
            meets && self.is_shown(other) && !pack.contains(&self.family(other)) && rank(other) == rank(id)
        })
    }

    /// Puts a new window into the order: in front, or, when it may not cover what is in use, in front of its own family
    /// or behind that of the focus with its group and that of a fullscreen window on its workspace.
    pub(crate) fn insert_raised(&mut self, id: WindowId, in_front: bool) {
        let family = self.family(id);
        let own = self.raised.iter().rposition(|other| self.family(*other) == family).map(|last| last + 1);
        let fullscreen = self.windows.get(&id).and_then(|window| self.fullscreen_in_use(window.workspace));
        let in_use = [self.focus, fullscreen].into_iter().flatten();
        let first_of = |pack: BTreeSet<_>| self.raised.iter().position(|other| pack.contains(&self.family(*other)));
        let behind = in_use.filter_map(|used| first_of(self.pack(used))).min();
        let at = own.or(behind).filter(|_| !in_front);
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
    /// A fullscreen window is in use until another window is used after it, also one that a swipe over a strip
    /// brought into the picture. Then it stays fullscreen, and is under the panel and that window.
    pub fn is_over_panel(&self, id: WindowId) -> bool {
        let in_use = || self.fullscreen_in_use(self.windows.get(&id)?.workspace);
        self.level(id) == Level::OverFullscreen || in_use().is_some_and(|fullscreen| self.descends(id, fullscreen))
    }

    /// The fullscreen window of a workspace that nothing else was used after, but its own dialogs.
    fn fullscreen_in_use(&self, workspace: WorkspaceId) -> Option<WindowId> {
        self.fullscreen_among(|window| window.workspace == workspace)
    }

    fn fullscreen_among(&self, on: impl Fn(&Window) -> bool) -> Option<WindowId> {
        let counts =
            |window: &&Window| on(window) && self.is_shown(window.id) && self.level(window.id) < Level::OverFullscreen;
        let last = self.used().filter(counts).last()?;
        // A parent can be on another workspace: a dialog moved to another output, or a sticky one.
        self.lineage(last.id).find(|window| window.state.fullscreen && on(window)).map(|window| window.id)
    }

    /// The windows of a workspace, the lowest first.
    pub(crate) fn stacked(&self, workspace: WorkspaceId) -> Vec<WindowId> {
        self.stacked_among(|window| window.workspace == workspace)
    }

    /// The same with one from elsewhere, which lies across the edge of its output.
    pub fn stacked_with(&self, workspace: WorkspaceId, other: WindowId) -> Vec<WindowId> {
        self.stacked_among(|window| window.workspace == workspace || self.descends(window.id, other))
    }

    /// The windows that are together on a workspace, the lowest first.
    ///
    /// Within a level the one raised last is in front, and a dialog is on the level of its parent at least. Those that a
    /// layout gave a place are under all others. A fullscreen window is over those that stay on top as long as nothing
    /// else was used after it.
    pub fn stacked_among(&self, on: impl Fn(&Window) -> bool) -> Vec<WindowId> {
        let mut order: Vec<WindowId> = self
            .raised
            .iter()
            .copied()
            .filter(|id| self.is_there(*id) && self.windows.get(id).is_some_and(&on))
            .collect();
        let fullscreen = self.fullscreen_among(on);
        order.sort_by_key(|id| self.rank(*id, fullscreen));
        order
    }

    /// What decides over which others a window is before the order they were raised in does.
    fn rank(&self, id: WindowId, fullscreen: Option<WindowId>) -> u8 {
        match self.level(id) {
            Level::OverFullscreen => 4,
            _ if fullscreen.is_some_and(|fullscreen| self.descends(id, fullscreen)) => 3,
            Level::Above => 2,
            Level::Normal if !self.lies_low(id) => 1,
            Level::Normal => 0,
        }
    }

    /// Whether a layout gave a window its place, and those it is a dialog of theirs.
    pub(crate) fn lies_low(&self, id: WindowId) -> bool {
        self.lineage(id).all(|window| self.is_laid_out(window.id))
    }

    /// Whether a window is not minimized, nor one it is a dialog of.
    pub fn is_shown(&self, id: WindowId) -> bool {
        self.lineage(id).all(|window| !window.state.minimized && self.is_there(window.id))
    }

    /// Whether a window is where it is on every workspace the user goes to: a sticky one, and the one in the hand.
    pub fn stays(&self, id: WindowId) -> bool {
        self.is_sticky(id) || self.lineage(id).any(|window| self.is_held(window.id))
    }

    /// Whether a window follows its output from workspace to workspace, or one it is a dialog of does.
    pub(crate) fn is_sticky(&self, id: WindowId) -> bool {
        self.lineage(id).any(|window| window.state.sticky)
    }
}

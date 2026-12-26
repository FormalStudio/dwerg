//! Which displays have a bar. The shell draws one for each, and one that does not belong on its display is hidden, so that it
//! is there with the frame in which the primary display changes.

use std::{collections::BTreeSet, time::Duration};

use dwerg_anim::Motion;
use dwerg_layout::{Insets, OutputId};
use dwerg_protocol::server::{
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{Placement, Reason},
};
use dwerg_settings::BarDisplays;

use super::RoleSurface;
use crate::{State, TimerId, output::Reserver, surface::surface_size};

/// A bar that was hidden shows an old time. After so long it comes with that, as an OSD does with its last picture.
const WAITS: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Bars {
    /// The displays that have one, with those on their way.
    on: BTreeSet<OutputId>,
    /// Those that have one or may soon. The shell keeps their picture current.
    due: BTreeSet<OutputId>,
    /// How long the current picture of one is still waited for.
    late: Option<TimerId>,
}

fn is_bar(s: &RoleSurface) -> bool {
    matches!(s.role, Role::Panel | Role::BarItem)
}

impl Bars {
    /// Whether a surface is no part of a bar that is hidden.
    pub fn shows(&self, s: &RoleSurface) -> bool {
        !is_bar(s) || self.on.contains(&s.on)
    }

    /// Whether the shell is to draw it.
    pub fn draws(&self, s: &RoleSurface) -> bool {
        !is_bar(s) || self.due.contains(&s.on)
    }
}

impl State {
    pub(crate) fn has_bar(&self, output: OutputId) -> bool {
        self.shell.bars.on.contains(&output)
    }

    /// Whether a display is to have a bar. One on its way is asked about for the time when all are there.
    pub(crate) fn bar_belongs(&self, output: OutputId) -> bool {
        let layout = self.desktop.layout();
        let is_primary = || {
            let there = layout.output(output).is_some();
            (if there { layout.primary_output() } else { self.primary_to_be() }) == Some(output)
        };
        self.settings.bar.displays == BarDisplays::All || is_primary()
    }

    /// The settings or the displays changed. A bar that comes and the one that goes change places in one frame, once the
    /// first has a current picture, with all that is on it.
    pub(crate) fn follow_bars(&mut self) {
        let on = self.bars_wanted();
        let due = on.union(&self.shell.bars.on).copied().collect();
        self.draw_bars(due);
        let waits = |s: &RoleSurface| is_bar(s) && on.contains(&s.on) && s.update.is_some();
        if !self.shell.surfaces.iter().any(|s| waits(s) && !self.has_bar(s.on)) {
            self.place_bars();
        } else if self.shell.bars.late.is_none() {
            let late = self.after(WAITS, |state| {
                state.shell.bars.late = None;
                state.place_bars();
            });
            self.shell.bars.late = Some(late);
        }
    }

    /// A surface of a bar has the picture it was asked for. The items are asked after their panel, since that says
    /// where they are.
    pub(super) fn bar_answered(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let on = s.on;
        if s.role == Role::Panel && !self.has_bar(on) {
            for item in 0..self.shell.surfaces.len() {
                let s = &self.shell.surfaces[item];
                if s.role == Role::BarItem && s.on == on && s.seen && s.node.is_some() {
                    self.ask(item);
                }
            }
        }
        self.follow_bars();
    }

    fn bars_wanted(&self) -> BTreeSet<OutputId> {
        let is_there = |output: &OutputId| self.bar_belongs(*output) && self.bar_is_there(*output);
        self.outputs.with_coming().into_iter().filter(is_there).collect()
    }

    /// Whether something hangs from the bar of a display, or it has the keyboard.
    pub(crate) fn bar_is_used(&self, output: OutputId) -> bool {
        let is_open = |s: &RoleSurface| s.role == Role::Popup && (s.open || s.opening.is_some());
        let hangs = |s: &RoleSurface| is_open(s) && s.placement == Placement::Anchor && !s.anchors.is_empty();
        self.shell.surfaces.iter().any(|s| s.on == output && (hangs(s) || is_bar(s) && s.keyboard))
    }

    /// The bar is at another edge now, or hides in another way.
    pub(crate) fn bar_changed(&mut self) {
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if s.role == Role::Panel && s.node.is_some() {
                let on = s.on;
                self.configure(i);
                self.place_again(i);
                self.reserve_bar(on);
            }
        }
        if !self.bar_hides() {
            // One that went is still where it slid to.
            self.outputs.ids().into_iter().for_each(|output| self.put_bar(output, Motion::at(0.)));
        }
        // What is not in the bar keeps clear of it as well.
        (0..self.shell.surfaces.len()).for_each(|i| self.place_again(i));
    }

    /// Has the shell draw the bars of these displays and no other. While one is waited for, any other display can
    /// be the next primary one.
    fn draw_bars(&mut self, mut due: BTreeSet<OutputId>) {
        if self.outputs.waits_for_any() {
            due.extend(self.outputs.with_coming());
        }
        let before = std::mem::replace(&mut self.shell.bars.due, due);
        for i in 0..self.shell.surfaces.len() {
            self.tell_seen(i);
            let s = &self.shell.surfaces[i];
            if s.role == Role::Panel && s.seen && s.node.is_some() && !before.contains(&s.on) {
                self.ask(i);
            }
        }
    }

    fn place_bars(&mut self) {
        if let Some(late) = self.shell.bars.late.take() {
            self.cancel(late);
        }
        let on = self.bars_wanted();
        self.draw_bars(on.clone());
        let before = std::mem::replace(&mut self.shell.bars.on, on);
        // Which displays have a bar changes also when it hides on all of them.
        self.outputs.ids().into_iter().for_each(|output| self.keep_signs(output));
        let changed: Vec<_> = before.symmetric_difference(&self.shell.bars.on).copied().collect();
        if changed.is_empty() {
            return;
        }
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if !changed.contains(&s.on) {
                continue;
            }
            let shows = self.shell.bars.shows(s);
            if is_bar(s) {
                self.shell.surfaces[i].keyboard &= shows;
                self.place_again(i);
            } else if s.role == Role::Popup && s.placement == Placement::Anchor && !self.has_bar(s.on) {
                self.set_open(i, false, Reason::Desktop);
            }
        }
        for ghost in self.shell.ghosts.iter().filter(|ghost| matches!(ghost.role, Role::Panel | Role::BarItem)) {
            if let Some(node) = self.scene.node_mut(ghost.node) {
                node.visible = self.shell.bars.on.contains(&ghost.on);
            }
        }
        for output in changed {
            self.reserve_bar(output);
            if self.has_bar(output) {
                self.bar_comes(output);
            }
        }
        self.refresh_focus();
        self.refresh_pointer();
        self.redraw_all();
    }

    /// Keeps windows clear of the bar of a display, which can be that of a shell that has died.
    pub(super) fn reserve_bar(&mut self, on: OutputId) {
        let panel = self.shell.surfaces.iter().position(|s| s.role == Role::Panel && s.on == on && s.node.is_some());
        let height = match panel {
            _ if !self.has_bar(on) && !(self.bar_hides() && self.bar_belongs(on)) => 0.,
            Some(i) => {
                let size = surface_size(&self.shell.surfaces[i].surface).unwrap_or_default();
                self.frame_part(i).map_or(size.height, |frame| frame.first().height)
            }
            None => {
                let ghost = self.shell.ghosts.iter().find(|ghost| ghost.role == Role::Panel && ghost.on == on);
                let Some(node) = ghost.and_then(|ghost| self.scene.node(ghost.node)) else { return };
                node.rect.at_rest().height
            }
        };
        let bar = self.bar_insets(height);
        self.cover_with_bar(on, bar);
        self.reserve(on, Reserver::Panel, if self.bar_hides() { Insets::default() } else { bar });
    }

    /// Where a popup of the bar opens that was asked for on this output.
    pub(super) fn output_with_bar(&self, i: usize, output: OutputId) -> OutputId {
        let s = &self.shell.surfaces[i];
        let hangs = s.role == Role::Popup && s.placement == Placement::Anchor && !s.anchors.is_empty();
        if !hangs || self.bar_belongs(output) {
            return output;
        }
        self.desktop.layout().primary_output().filter(|primary| self.bar_belongs(*primary)).unwrap_or(output)
    }
}

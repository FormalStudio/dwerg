//! At which edge the bar is, and when one that hides comes and goes. Which displays have one at all is in `shell/bars.rs`. A
//! bar that went is hidden as that of a display without one, so nobody draws it.

use std::collections::BTreeMap;

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::{Insets, OutputId, Point, Rect, View};
use dwerg_scene::Value;
use dwerg_settings::{BarEdge, BarHide};

use crate::{State, TimerId, desktop::Layer, input::corner::Pushed, shell::rests_at};

/// How a bar slides in from its edge, and out.
pub(crate) const SLIDES: Style = Style::new(200, Curve::EaseOutQuad);

/// The bars that hide.
#[derive(Default)]
pub(crate) struct Hiding {
    /// Those that are in the picture. One that slides out has a timer for its end.
    there: BTreeMap<OutputId, Option<TimerId>>,
    pushed: Pushed,
    /// Where the pointer was pushed so far against the edge that the bar comes.
    called: Option<OutputId>,
}

impl State {
    pub(crate) fn bar_hides(&self) -> bool {
        self.settings.bar.hide != BarHide::Never
    }

    pub(crate) fn bar_is_at_bottom(&self) -> bool {
        self.settings.bar.edge == BarEdge::Bottom
    }

    /// Whether the bar of a display that has one is in the picture, or on its way there or out.
    pub(crate) fn bar_is_there(&self, output: OutputId) -> bool {
        !self.bar_hides() || self.bar.there.contains_key(&output)
    }

    /// Whether a display that has a bar shows none now, or soon will.
    pub(crate) fn bar_is_gone(&self, output: OutputId) -> bool {
        let is_there = self.has_bar(output) && self.bar.there.get(&output) == Some(&None);
        self.bar_hides() && self.bar_belongs(output) && !is_there
    }

    /// What a bar of this height covers.
    pub(crate) fn bar_insets(&self, height: f64) -> Insets {
        match self.settings.bar.edge {
            BarEdge::Top => Insets { top: height, ..Insets::default() },
            BarEdge::Bottom => Insets { bottom: height, ..Insets::default() },
        }
    }

    /// How far down from its place a bar is when it is just out of the picture.
    pub(crate) fn bar_away(&self, output: OutputId) -> f64 {
        self.desktop.layout().output(output).map_or(0., |output| output.bar.bottom - output.bar.top)
    }

    /// Where the bar of a display is on the desktop, whether or not it hides now.
    fn bar_rect(&self, output: OutputId) -> Option<Rect> {
        let output = self.desktop.layout().output(output)?;
        let Rect { x, y, width, height } = output.rect;
        let Insets { top, bottom, .. } = output.bar;
        Some(if bottom > 0. { Rect::new(x, y + height - bottom, width, bottom) } else { Rect::new(x, y, width, top) })
    }

    /// The end of a turn, in which anything can have happened that a bar comes or goes for.
    pub(crate) fn follow_hiding(&mut self) {
        // On the way in it goes where the desktop's motion has it.
        if self.is_locked() || self.is_passing() || !self.bar_hides() && self.bar.there.is_empty() {
            return;
        }
        let hides = self.bar_hides();
        let all: Vec<_> = self.outputs.ids().into_iter().filter(|output| hides && self.bar_belongs(*output)).collect();
        let over: Vec<_> = self.bar.there.keys().filter(|output| !all.contains(output)).copied().collect();
        for output in over {
            if let Some(timer) = self.bar.there.remove(&output).flatten() {
                self.cancel(timer);
            }
            self.put_bar(output, Motion::at(0.));
        }
        for output in all {
            let there = self.bar.there.get(&output).copied();
            match (self.bar_is_wanted(output), there) {
                // It slides in once it has a current picture.
                (true, None) => {
                    self.bar.there.insert(output, None);
                    self.follow_bars();
                }
                (true, Some(Some(timer))) => {
                    self.cancel(timer);
                    self.bar.there.insert(output, None);
                    self.slide_bar(output, 0.);
                }
                (false, Some(None)) => {
                    let gone = self.slide_bar(output, self.bar_away(output));
                    let timer = self.at(gone, move |state| {
                        state.bar.there.remove(&output);
                        state.follow_bars();
                    });
                    self.bar.there.insert(output, Some(timer));
                    self.keep_signs(output);
                }
                _ => {}
            }
        }
    }

    /// A bar is shown from now on.
    pub(crate) fn bar_comes(&mut self, output: OutputId) {
        if self.bar_hides() {
            self.put_bar(output, Motion::at(self.bar_away(output)));
            let there = self.slide_bar(output, 0.);
            // It comes in under a pointer that may not move any more.
            self.at(there, Self::refresh_pointer);
        }
    }

    fn bar_is_wanted(&mut self, output: OutputId) -> bool {
        let is_there = self.bar.there.get(&output) == Some(&None);
        let is_called = self.bar.called == Some(output);
        let is_under = self.bar_rect(output).is_some_and(|bar| bar.contains(self.pointer()));
        if is_called && is_there && !is_under {
            self.bar.called = None;
        }
        self.desktop.view() != View::Desktop
            || self.desktop.has_overview()
            || self.bar_is_used(output)
            || self.is_sharing()
            || is_under && (is_there || is_called)
            || self.settings.bar.hide == BarHide::Windows && !self.has_window_at_bar(output)
    }

    fn has_window_at_bar(&self, output: OutputId) -> bool {
        let Some(bar) = self.bar_rect(output) else { return false };
        let layout = self.desktop.layout();
        let active: Vec<_> = self.outputs.ids().into_iter().filter_map(|id| layout.active_workspace(id)).collect();
        let is_seen = |id, workspace| layout.is_shown(id) && (active.contains(&workspace) || layout.stays(id));
        layout.all_windows().any(|window| is_seen(window.id, window.workspace) && window.rect.meets(bar))
    }

    /// Slides a bar until it is this far down from its place, and says when it is there.
    fn slide_bar(&mut self, output: OutputId, to: f64) -> Time {
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let layer = self.desktop.layer(output, Layer::Panel).and_then(|layer| self.scene.node(layer));
        let mut motion = match layer.map(|layer| &layer.transform.y) {
            Some(Value::Own(motion)) if !still => *motion,
            _ => Motion::at(to),
        };
        motion.to(now, to, SLIDES);
        self.put_bar(output, motion);
        rests_at(now, |time| motion.is_settled(time))
    }

    pub(crate) fn put_bar(&mut self, output: OutputId, down: Motion) {
        let layer = self.desktop.layer(output, Layer::Panel);
        if let Some(layer) = layer.and_then(|layer| self.scene.node_mut(layer)) {
            layer.transform.y = Value::Own(down);
        }
        self.keep_signs(output);
        self.redraw(output);
    }

    /// The pointer is at a place now after it was to move by this much, and so much of that was stopped at an edge.
    pub(crate) fn push_bar(&mut self, at: Point, by: Point, stopped: Point) {
        if !self.bar_hides() {
            return;
        }
        let output = self.output_at(at).filter(|output| self.bar_belongs(*output));
        let Some((output, rect)) = output.and_then(|output| Some((output, self.outputs.rect(output)?))) else { return };
        let (away, against) = match self.settings.bar.edge {
            BarEdge::Top => (at.y - rect.y, -by.y),
            BarEdge::Bottom => (rect.y + rect.height - 1. - at.y, by.y),
        };
        if away > 0. {
            return self.bar.pushed = Pushed::default();
        }
        let game = self.desktop.view() == View::Desktop && self.has_fullscreen(output);
        // Along the edge more than against it is a way to somewhere else.
        if against <= 0. || against < by.x.abs() || self.has_button_down() || game || self.is_locked() {
            return;
        }
        let now = self.now();
        if self.bar.pushed.push(now, stopped.y.abs()) {
            self.bar.pushed = Pushed::default();
            self.bar.called = Some(output);
        }
    }
}

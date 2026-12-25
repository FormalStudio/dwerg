//! The overview's one progress: who sends it where, and what is told and tidied up when it rests.
//!
//! A motion begins with [`State::show`] or with a finger ([`super::hands`]). The shell hears `overview` each time it goes
//! another way, and `overview_settled` once at the end.

use std::collections::BTreeMap;

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::{OutputId, Rect, View};
use dwerg_scene::{Color, Content, Node, NodeId};

use super::Layer;
use crate::{State, TimerId, shell::rests_at};

/// With reduced motion nothing travels. A plain cover fades in over the windows, everything goes to its next place
/// beneath it, and it fades out.
#[derive(Debug, Default)]
pub(super) struct Cover {
    nodes: BTreeMap<OutputId, NodeId>,
    timer: Option<TimerId>,
}

const COVERS: Style = Style::new(100, Curve::EaseOutQuad);
const UNCOVERS: Style = Style::new(150, Curve::EaseOutQuad);

fn opens(from: f64, to: View) -> Style {
    Style::new(250, if to as u8 as f64 > from { Curve::EaseOutSine } else { Curve::EaseOutQuad })
}

impl State {
    /// Opens, changes or closes the overview.
    pub fn show(&mut self, view: View) {
        if self.desktop.view == view && !self.desktop.hands.has_overview() {
            return;
        }
        if view != View::Desktop {
            self.all_are_used();
        }
        self.desktop.hands.let_go();
        self.go(view, |motion, now| {
            let style = opens(motion.sample(now).value, view);
            motion.to(now, f64::from(view as u8), style);
        });
    }

    /// The first frame shows the overview already.
    pub(crate) fn begin_in_overview(&mut self) {
        self.head_for(View::Windows);
        self.send(|motion, _| *motion = Motion::at(f64::from(View::Windows as u8)));
    }

    /// Sends the overview to a view, on the way that `how` gives its progress.
    pub(super) fn go(&mut self, view: View, how: impl FnOnce(&mut Motion, Time)) {
        let still = self.settings.motion.reduced;
        // Fingers may have left it part of the way before motion was reduced, with no cover on its way to hide the rest.
        let covers = still && self.desktop.cover.timer.is_some();
        if self.desktop.view == view && (covers || !self.desktop.goes) {
            if !self.desktop.goes {
                self.stay();
            }
            return;
        }
        self.head_for(view);
        if still {
            let outputs = self.outputs.ids();
            return self.cover(&outputs);
        }
        self.send(how);
    }

    /// Gives the progress its way, when the shell knows already where to.
    fn send(&mut self, how: impl FnOnce(&mut Motion, Time)) {
        let now = self.moment();
        self.scene.turn(self.desktop.overview, now, Some(f64::from(self.desktop.view as u8)));
        if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
            how(progress, now);
        }
        self.overview_rests_later();
        self.redraw_all();
    }

    /// The overview goes another way from now on, by itself or under a finger.
    pub(super) fn head_for(&mut self, view: View) {
        self.begin_overview();
        if let Some(timer) = self.desktop.rests.take() {
            self.cancel(timer);
        }
        if self.desktop.goes && self.desktop.view == view {
            return;
        }
        // It goes back to its place, which is on the desktop or a smaller one now.
        self.set_preview_down(false);
        (self.desktop.view, self.desktop.goes) = (view, true);
        self.follow_switch();
        self.overview_begins();
        self.refresh_focus();
        self.redraw_all();
    }

    /// Gives every node its places in the overview.
    pub(super) fn begin_overview(&mut self) {
        if !std::mem::replace(&mut self.desktop.play, true) {
            self.arrange();
            self.place_overview();
        }
    }

    /// Lays out the desktop again when something else than the layout has changed.
    pub(crate) fn arrange(&mut self) {
        let now = self.moment();
        self.desktop.still = self.settings.motion.reduced;
        self.desktop.arrange(&mut self.scene, now);
        self.arranged();
        if self.desktop.play {
            self.lay_labels();
        }
    }

    /// Everything has a place again, and some of it may be on its way there.
    pub(super) fn arranged(&mut self) {
        self.switches_begin();
        self.strips_begin();
        if self.desktop.rests.is_some() {
            self.overview_rests_later();
        }
    }

    /// Another window's preview is pointed at, or none, and it is a little larger than the others.
    pub(crate) fn hover_preview(&mut self, window: Option<dwerg_layout::WindowId>) {
        if std::mem::replace(&mut self.desktop.hovered, window) != window && self.desktop.play {
            self.arrange();
        }
    }

    /// Has the end of the motion told and tidied up when it is there.
    fn overview_rests_later(&mut self) {
        let now = self.now();
        let Some(motion) = self.scene.progress(self.desktop.overview).copied() else { return };
        let there = rests_at(now, |time| motion.is_settled(time) && self.desktop.is_settled(time));
        let timer = self.at(there, State::overview_is_there);
        if let Some(before) = self.desktop.rests.replace(timer) {
            self.cancel(before);
        }
    }

    fn overview_is_there(&mut self) {
        (self.desktop.rests, self.desktop.goes) = (None, false);
        self.stay();
        self.overview_rests();
        self.refresh_focus();
    }

    /// Tidies up where it is.
    fn stay(&mut self) {
        self.scene.end_turn(self.desktop.overview);
        self.desktop.rested = self.desktop.view;
        self.desktop.play = self.desktop.view != View::Desktop;
        self.arrange();
        self.place_overview();
        self.redraw_all();
    }

    /// After a change of the layout: outputs on which another workspace comes to the front tidy up when it is there.
    pub(super) fn switches_begin(&mut self) {
        let now = self.now();
        let slides = self.desktop.screens.iter().filter(|(_, screen)| !screen.held);
        let slides = slides.filter_map(|(output, screen)| {
            let slide = *self.scene.progress(screen.slide)?;
            (!slide.is_settled(now)).then(|| (*output, rests_at(now, |time| slide.is_settled(time))))
        });
        for (output, there) in slides.collect::<Vec<_>>() {
            let timer = self.at(there, move |state| state.switch_is_there(output));
            let screen = self.desktop.screens.get_mut(&output);
            if let Some(before) = screen.and_then(|screen| screen.rests.replace(timer)) {
                self.cancel(before);
            }
        }
        let behind = self.desktop.behind(&self.scene);
        if !behind.is_empty() {
            self.cover(&behind);
        }
    }

    fn switch_is_there(&mut self, output: OutputId) {
        if let Some(screen) = self.desktop.screens.get_mut(&output) {
            screen.rests = None;
        }
        self.arrange();
        self.refresh_pointer();
        self.redraw_all();
    }

    /// Fades a plain cover in, and calls [`State::covered`] when nothing is seen behind it.
    fn cover(&mut self, outputs: &[OutputId]) {
        let now = self.moment();
        for output in outputs {
            let layer = self.desktop.layer(*output, Layer::OverFullscreen);
            let (Some(layer), Some(rect)) = (layer, self.outputs.rect(*output)) else { continue };
            if self.desktop.cover.nodes.get(output).is_some_and(|node| self.scene.node(*node).is_some()) {
                continue;
            }
            let area = self.desktop.layout.work_area(*output).unwrap_or(rect);
            let area = Rect { x: area.x - rect.x, y: area.y - rect.y, ..area };
            let color = Content::Color(Color::from_argb(super::nodes::OVERVIEW_COLOR).into());
            let node = Node { opacity: 0.0.into(), ..Node::new(area, color) };
            if let Some(node) = self.scene.insert(layer, node) {
                self.desktop.cover.nodes.insert(*output, node);
            }
        }
        let there = self.fade_cover(now, 1., COVERS);
        self.cover_then(there, State::covered);
        self.redraw_all();
    }

    fn covered(&mut self) {
        self.desktop.covered = true;
        let view = f64::from(self.desktop.view as u8);
        self.scene.end_turn(self.desktop.overview);
        if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
            progress.jump(view);
        }
        self.arrange();
        self.desktop.covered = false;
        let there = self.fade_cover(self.now(), 0., UNCOVERS);
        self.cover_then(there, State::uncovered);
        self.redraw_all();
    }

    fn uncovered(&mut self) {
        std::mem::take(&mut self.desktop.cover.nodes).into_values().for_each(|node| self.scene.remove(node));
        if self.desktop.goes {
            self.overview_is_there();
        } else {
            self.arrange();
        }
        self.redraw_all();
    }

    fn fade_cover(&mut self, now: Time, to: f64, style: Style) -> Time {
        let mut there = now;
        for node in self.desktop.cover.nodes.values() {
            if let Some(dwerg_scene::Value::Own(opacity)) = self.scene.node_mut(*node).map(|node| &mut node.opacity) {
                opacity.to(now, to, style);
                there = there.max(rests_at(now, |time| opacity.is_settled(time)));
            }
        }
        there
    }

    fn cover_then(&mut self, there: Time, then: fn(&mut Self)) {
        let timer = self.at(there, move |state| {
            state.desktop.cover.timer = None;
            then(state);
        });
        if let Some(before) = self.desktop.cover.timer.replace(timer) {
            self.cancel(before);
        }
    }

    /// Holds the overview between two places of rest, as a finger does.
    #[cfg(feature = "test-control")]
    pub(crate) fn hold_overview(&mut self, at: f64) {
        self.begin_overview();
        self.scene.end_turn(self.desktop.overview);
        if let Some(progress) = self.scene.progress_mut(self.desktop.overview) {
            progress.jump(at);
        }
        self.desktop.view = if at > 1. { View::Apps } else { View::Windows };
        self.overview_begins();
        self.redraw_all();
    }

    /// The same for the switch between the workspaces of an output.
    #[cfg(feature = "test-control")]
    pub(crate) fn hold_switch(&mut self, output: OutputId, at: f64) {
        let Some(screen) = self.desktop.screens.get(&output) else { return };
        for progress in [screen.slide, screen.dots] {
            if let Some(progress) = self.scene.progress_mut(progress) {
                progress.jump(at);
            }
        }
        self.redraw_all();
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use dwerg_layout::View;

    use crate::{ClockKind, Compositor, Options, backend::headless::Headless};

    /// The view of the first frame, and how far the overview is open in it.
    fn begins_in(folder: &Path, text: &str) -> (View, Option<f64>) {
        let file = folder.join("settings.toml");
        fs::write(&file, text).unwrap();
        let options = Options { settings: Some(file), clock: ClockKind::Virtual, ..Options::default() };
        let outputs = ["640x480".parse().unwrap()];
        let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Virtual)).unwrap();
        let state = compositor.state();
        let now = state.now();
        let progress = state.scene.progress_mut(state.desktop.overview).map(|motion| motion.sample(now).value);
        (state.desktop.view(), progress)
    }

    #[test]
    fn a_session_begins_on_the_desktop_unless_it_is_to_begin_in_the_overview() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: no other thread of this process runs yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        assert_eq!(begins_in(dir.path(), ""), (View::Desktop, Some(0.)));
        assert_eq!(begins_in(dir.path(), "overview.at-login = true"), (View::Windows, Some(1.)));
    }
}

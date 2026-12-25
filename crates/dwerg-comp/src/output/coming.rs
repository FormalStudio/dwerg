//! A display on its way: what is made for it while it is dark, and its first picture.
//!
//! Only the shell and the lock see it until it is lit. The layout has it from then on, unless it is one that is held.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::{Insets, OutputId};
use dwerg_scene::{Color, Frame};

use dwerg_protocol::server::dwerg_shell_v1::Role;

use super::Reserver;
use crate::{State, TimerId, backend::OutputInfo, desktop::Layer};

/// How long a display waits for its wallpaper and its panel, from when it was named.
const WAIT: Duration = Duration::from_millis(500);
/// How long it waits at least when it gets another mode, for the kernel can take most of [`WAIT`] to refuse the last one.
const AGAIN: Duration = Duration::from_millis(150);
/// The same for the first display of a session. The shell has only just been started, and there is nothing else to look at.
const FIRST: Duration = Duration::from_secs(5);
/// The height of a panel that nobody has seen yet.
const PANEL: f64 = 32.;

const BLACK: Color = Color { r: 0., g: 0., b: 0., a: 1. };

/// What there is to know of a display until it is lit.
#[derive(Default)]
pub(super) struct Coming {
    /// It is lit then with what there is.
    until: Time,
    timer: Option<TimerId>,
    /// The backend has its first picture.
    pub(super) told: bool,
    /// Its panel was in that.
    whole: bool,
    /// It is looked at in this turn of the event loop.
    asked: bool,
}

impl State {
    /// A display is ready to be lit in this mode, and waits for its first picture. For the backend, before the display is one of
    /// [`Backend::outputs`](crate::backend::Backend::outputs), and again when it gets another mode, which makes void what was
    /// drawn for the last one. The answer is [`Backend::light`](crate::backend::Backend::light), at once or later.
    ///
    /// It ends with [`set_outputs`](Self::set_outputs), where the display is lit, or with
    /// [`output_stays_away`](Self::output_stays_away).
    pub fn output_comes(&mut self, info: OutputInfo) {
        let (now, id) = (self.now(), info.id);
        let first = self.outputs.held.is_new();
        let before = self.outputs.entries.get_mut(&id).and_then(|entry| entry.coming.take());
        let until = match &before {
            Some(coming) => coming.until.max(now + self.outputs.held.wait(AGAIN)),
            None => now + self.outputs.held.wait(if first { FIRST } else { WAIT }),
        };
        if let Some(timer) = before.and_then(|coming| coming.timer) {
            self.cancel(timer);
        }
        self.comes_until(info, until);
    }

    /// The same for one that was held until now, which had come so far already.
    pub(super) fn comes_as_new(&mut self, info: OutputInfo, before: Coming) {
        if let Some(timer) = before.timer {
            self.cancel(timer);
        }
        let id = info.id;
        self.comes_until(info, before.until);
        if before.told
            && let Some(coming) = self.outputs.entries.get_mut(&id).and_then(|entry| entry.coming.as_mut())
        {
            coming.told = true;
        }
    }

    /// Makes what a display needs that is not lit, and waits for the rest of it.
    pub(super) fn comes_until(&mut self, info: OutputInfo, until: Time) {
        let id = info.id;
        tracing::info!(?id, size = ?info.size, scale = info.scale, "a display comes");
        self.put_output(info);
        self.place_outputs(&self.outputs.ids());
        let timer = self.at(until, move |state| {
            if state.outputs.is_waiting(id) {
                state.light(id);
            }
        });
        if let Some(entry) = self.outputs.entries.get_mut(&id) {
            entry.coming = Some(Coming { until, timer: Some(timer), ..Coming::default() });
        }
        self.want_wallpaper();
        self.look_soon(id);
    }

    /// A display that was to come does not: it takes no mode, its cable was pulled, or another session has the card. For the
    /// backend. Nothing is left of what was made for it, and nothing is owed to it.
    pub fn output_stays_away(&mut self, output: OutputId) {
        let Some(coming) = self.outputs.entries.get_mut(&output).and_then(|entry| entry.coming.take()) else { return };
        tracing::info!(?output, "it does not come");
        if let Some(timer) = coming.timer {
            self.cancel(timer);
        }
        if self.outputs.held.holds(output) {
            return self.sync.drop_buffers(output);
        }
        if let Some(entry) = self.outputs.entries.remove(&output) {
            self.take_apart(output);
            self.retire(entry.output, entry.globals);
        }
    }

    /// Something is different that a display on its way may have waited for.
    pub(crate) fn look_soon(&mut self, output: OutputId) {
        let entry = self.outputs.entries.get_mut(&output);
        let coming = entry.and_then(|entry| entry.coming.as_mut()).filter(|coming| !coming.told);
        if coming.is_some_and(|coming| !std::mem::replace(&mut coming.asked, true)) {
            self.at(self.now(), move |state| {
                let entry = state.outputs.entries.get_mut(&output);
                let Some(coming) = entry.and_then(|entry| entry.coming.as_mut()) else { return };
                coming.asked = false;
                if !coming.told && state.is_prepared(output) {
                    state.light(output);
                }
            });
        }
    }

    pub(crate) fn look_at_all_soon(&mut self) {
        let coming = self.outputs.entries.iter().filter(|(_, entry)| entry.coming.is_some()).map(|(id, _)| *id);
        coming.collect::<Vec<_>>().into_iter().for_each(|id| self.look_soon(id));
    }

    /// Whether the first picture of a display would have all that belongs in it.
    fn is_prepared(&self, output: OutputId) -> bool {
        if self.outputs.locked {
            return self.shell_has(Role::Lock, output);
        }
        self.has_wallpaper(output) && (!self.has_shell() || self.shell_has(Role::Panel, output))
    }

    /// Gives the backend the first picture of a display.
    fn light(&mut self, output: OutputId) {
        let whole = !self.has_shell() || self.shell_has(Role::Panel, output);
        // The timer of one that was locked meanwhile may go on.
        let entry = self.outputs.entries.get_mut(&output);
        let Some(coming) = entry.and_then(|entry| entry.coming.as_mut()) else { return };
        (coming.told, coming.whole) = (true, whole);
        if let Some(timer) = coming.timer.take() {
            self.cancel(timer);
        }
        self.lay_committed();
        let first = self.first_picture(output);
        self.backend.light(output, first.as_ref());
        if let Some(frame) = &first {
            self.keep_buffers(frame);
        }
    }

    /// Wallpaper and panel, or the lock. Never a window, also of a display that is held and has some.
    fn first_picture(&mut self, output: OutputId) -> Option<Frame> {
        let locked = self.outputs.locked;
        let keeps: &[Layer] = if locked { &[Layer::Lock] } else { &[Layer::Background, Layer::Panel] };
        let mut hidden = Vec::new();
        for layer in Layer::ALL.into_iter().filter(|layer| !keeps.contains(layer)) {
            let node = self.desktop.layer(output, layer);
            if let Some((id, node)) = node.and_then(|id| Some((id, self.scene.node_mut(id)?)))
                && std::mem::replace(&mut node.visible, false)
            {
                hidden.push(id);
            }
        }
        let frame = self.scene.sample(output, self.now());
        for id in hidden {
            if let Some(node) = self.scene.node_mut(id) {
                node.visible = true;
            }
        }
        frame.map(|frame| if locked { Frame { background: BLACK, ..frame } } else { frame })
    }

    /// A display is lit. What was not in its first picture comes in from now on.
    pub(super) fn is_lit(&mut self, output: OutputId, coming: Coming) {
        if let Some(timer) = coming.timer {
            self.cancel(timer);
        }
        self.want_wallpaper();
        if !coming.told || coming.whole || !self.has_shell() {
            return;
        }
        // Another display says how high it is.
        let known = self.outputs.entries.values().filter_map(|entry| entry.reserved.0.get(&Reserver::Panel));
        let height = known.map(|insets| insets.top).fold(0., f64::max);
        let top = if height > 0. { height } else { PANEL };
        if let Some(entry) = self.outputs.entries.get_mut(&output) {
            entry.reserved.0.entry(Reserver::Panel).or_insert(Insets { top, ..Insets::default() });
        }
        self.panel_comes_late(output);
    }

    /// The session is locked, or is not any more. Displays that were ready to be lit get a picture without anything of the
    /// session, and losses are only noted. Once somebody is there again, what is still missing is taken for gone.
    pub fn lock_outputs(&mut self, locked: bool) {
        if std::mem::replace(&mut self.outputs.locked, locked) == locked {
            return;
        }
        if locked {
            self.backend.lock();
        }
        self.screens_are_watched();
        if !locked {
            self.give_up_lost();
        }
        let told = self.outputs.entries.iter().filter(|(_, entry)| entry.coming.as_ref().is_some_and(|c| c.told));
        let told: Vec<_> = told.map(|(id, _)| *id).filter(|_| locked).collect();
        told.into_iter().for_each(|id| self.light(id));
        self.look_at_all_soon();
    }
}

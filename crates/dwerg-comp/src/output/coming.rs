//! A display on its way: what is made for it while it is dark, and its first picture.
//!
//! Only the shell and the lock see it until it is lit. The layout has it from then on, unless it is one that is held.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_scene::Frame;

use dwerg_protocol::server::dwerg_shell_v1::Role;

use super::{Entry, Reserver};
use crate::{State, TimerId, backend::OutputInfo, desktop::Layer};

/// How long a display waits for its wallpaper and its panel, from when it was named.
pub(super) const WAIT: Duration = Duration::from_millis(500);
/// How long it waits at least when it gets another mode, for the kernel can take most of [`WAIT`] to refuse the last one.
const AGAIN: Duration = Duration::from_millis(150);
/// The same for the first display of a session, whose bar or lock is in its first picture. The shell has only just been
/// started, and there is nothing else to look at. A login waits for its bar in the light.
const FIRST: Duration = Duration::from_secs(5);
/// The same for the clock that was at the login screen, whose last picture stays meanwhile.
const CLOCK: Duration = Duration::from_secs(1);
/// How long a first picture waits at most for the next frame of a display that is lit.
pub(super) const BEHIND: Duration = Duration::from_millis(50);
/// The height of a panel that nobody has seen yet.
const PANEL: f64 = 32.;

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
    /// What the lock's process draws was in that.
    has_lock: bool,
    /// Its first picture is drawn right after the next frame of another display.
    behind: bool,
    /// It is looked at in this turn of the event loop.
    asked: bool,
    /// The shell ended meanwhile, and the next one is not waited for.
    alone: bool,
    /// What it is when it is lit. The layout and the clients have one that is held as it was until then, for it may still stay
    /// away. None for one that they do not have.
    pub(super) info: Option<OutputInfo>,
}

impl State {
    /// A display is ready to be lit in this mode, and waits for its first picture. For the backend, before the display is one of
    /// [`Backend::outputs`](crate::backend::Backend::outputs), and again when it gets another mode, which makes void what was
    /// drawn for the last one. The answer is [`Backend::light`](crate::backend::Backend::light), at once or later.
    ///
    /// It ends with [`set_outputs`](Self::set_outputs), where the display is lit, or with
    /// [`output_stays_away`](Self::output_stays_away).
    pub fn output_comes(&mut self, mut info: OutputInfo) {
        self.say_of(std::slice::from_mut(&mut info));
        if self.comes_as_mirror(&info) {
            return;
        }
        let (now, id) = (self.now(), info.id);
        let is_plain = self.ready.at_login() && !self.is_locked();
        let first = self.outputs.held.is_new() && self.outputs.entries.is_empty() && !is_plain;
        let before = self.outputs.entries.get_mut(&id).and_then(|entry| entry.coming.take());
        let until = match &before {
            Some(coming) => coming.until.max(now + self.outputs.held.wait(AGAIN)),
            None if is_plain && self.brings_clock() => now + self.outputs.held.wait(CLOCK),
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
        let held = self.outputs.held.holds(id).then(|| info.clone());
        if held.is_none() {
            self.put_output(info);
        }
        let timer = self.at(until, move |state| {
            if state.outputs.is_waiting(id) {
                state.light_soon(id);
            }
        });
        if let Some(entry) = self.outputs.entries.get_mut(&id) {
            entry.coming = Some(Coming { until, timer: Some(timer), info: held, ..Coming::default() });
        }
        self.follow_bars();
        self.want_wallpaper();
        self.look_soon(id);
        self.share_lid();
    }

    /// A display that was to come does not: it takes no mode, its cable was pulled, or another session has the card. For the
    /// backend. Nothing is left of what was made for it, and nothing is owed to it.
    pub fn output_stays_away(&mut self, output: OutputId) {
        let Some(coming) = self.outputs.entries.get_mut(&output).and_then(|entry| entry.coming.take()) else {
            return self.mirror_stays_away(output);
        };
        tracing::info!(?output, "it does not come");
        if let Some(timer) = coming.timer {
            self.cancel(timer);
        }
        if self.outputs.held.holds(output) {
            self.sync.drop_buffers(output);
        } else if let Some(entry) = self.outputs.entries.remove(&output) {
            self.take_apart(output);
            self.retire(entry.output, entry.globals.all());
        }
        self.look_at_start();
        self.follow_bars();
        self.share_lid();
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
                    state.light_soon(output);
                }
            });
        }
    }

    pub(crate) fn look_at_all_soon(&mut self) {
        let coming = self.outputs.entries.iter().filter(|(_, entry)| entry.coming.is_some()).map(|(id, _)| *id);
        coming.collect::<Vec<_>>().into_iter().for_each(|id| self.look_soon(id));
    }

    /// The shell's process ended. No display waits in the dark for what the next one draws.
    pub(crate) fn no_shell_draws(&mut self) {
        self.outputs
            .entries
            .values_mut()
            .filter_map(|entry| entry.coming.as_mut())
            .for_each(|coming| coming.alone = true);
        self.look_at_all_soon();
    }

    /// Whether the first picture of a display would have all that belongs in it.
    fn is_prepared(&self, output: OutputId) -> bool {
        if self.is_locked() {
            return self.shell_has(Role::Lock, output);
        }
        // The first picture of a session has no bar. It waits for the bar in the light.
        if self.ready.at_login() {
            return self.has_wallpaper(output) && (!self.brings_clock() || self.shell_has(Role::Lock, output));
        }
        let alone =
            self.outputs.entries.get(&output).and_then(|entry| entry.coming.as_ref()).is_some_and(|it| it.alone);
        let no_bar = alone || !self.has_shell() || !self.bar_belongs(output) || !self.bar_is_there(output);
        self.has_wallpaper(output) && (no_bar || self.shell_has(Role::Panel, output))
    }

    /// Gives the backend the first picture of a display. While a lit one has a frame coming, that goes first: there is no more
    /// room on this thread than right after a frame.
    fn light_soon(&mut self, output: OutputId) {
        let waits = self.has_planned();
        let entry = self.outputs.entries.get_mut(&output);
        let Some(coming) = entry.and_then(|entry| entry.coming.as_mut()) else { return };
        if !waits {
            return self.light_now(output);
        }
        if std::mem::replace(&mut coming.behind, true) {
            return;
        }
        let before = coming.timer.take();
        let timer = self.after(BEHIND, move |state| state.light_now(output));
        if let Some(coming) = self.outputs.entries.get_mut(&output).and_then(|entry| entry.coming.as_mut()) {
            coming.timer = Some(timer);
        }
        if let Some(timer) = before {
            self.cancel(timer);
        }
    }

    /// A lit display has its frame. One that comes is next, and another one after the next frame.
    pub(crate) fn light_behind(&mut self) {
        let behind = |entry: &Entry| entry.coming.as_ref().is_some_and(|coming| coming.behind);
        let next = self.outputs.entries.iter().find(|(_, entry)| behind(entry)).map(|(id, _)| *id);
        match next {
            Some(output) => self.light_now(output),
            None => self.light_mirrors(),
        }
    }

    fn light_now(&mut self, output: OutputId) {
        if self.brings_clock() && self.ready.at_login() && !self.has_lock_picture(output) {
            tracing::warn!("the clock of the login screen comes too late");
            self.give_up_clock();
        }
        let there = self.shell_has(Role::Panel, output) && self.other_mode(output).is_none();
        let whole = !self.has_shell() || there;
        let has_lock = self.has_lock_picture(output);
        // The timer of one that was locked meanwhile may go on.
        let entry = self.outputs.entries.get_mut(&output);
        let Some(coming) = entry.and_then(|entry| entry.coming.as_mut()) else { return };
        (coming.told, coming.whole, coming.has_lock, coming.behind) = (true, whole, has_lock, false);
        if let Some(timer) = coming.timer.take() {
            self.cancel(timer);
        }
        if self.ends_mirror(output) {
            return;
        }
        self.lay_committed();
        let first = match self.other_mode(output) {
            Some((was, will)) => {
                self.resize_output_nodes(output, will.size, will.scale);
                let first = self.first_picture(output, output, false);
                self.resize_output_nodes(output, was.size, was.scale);
                first
            }
            None => self.first_picture(output, output, true),
        };
        self.backend.light(output, first.as_ref());
        if let Some(frame) = &first {
            self.keep_buffers(frame);
        }
    }

    /// What a display that is held was and will be, if it comes back in another mode.
    fn other_mode(&self, output: OutputId) -> Option<(OutputInfo, OutputInfo)> {
        let entry = self.outputs.entries.get(&output)?;
        let will = entry.coming.as_ref()?.info.as_ref().filter(|info| !info.is_like(&entry.info))?;
        Some((entry.info.clone(), will.clone()))
    }

    /// Wallpaper and panel, or the lock. Never a window, also of a display that is held and has some.
    /// It is for that display itself or for a mirror of it.
    pub(super) fn first_picture(&mut self, output: OutputId, onto: OutputId, panel: bool) -> Option<Frame> {
        if self.ready.at_login() {
            let frame = self.login_picture(output, onto, self.now());
            frame.iter().for_each(|frame| self.bring_pictures(frame));
            return frame;
        }
        if let Some(nodes) = self.locked_nodes(output) {
            let frame = self.sample(onto, self.now(), Some(&nodes));
            frame.iter().for_each(|frame| self.bring_pictures(frame));
            return frame;
        }
        let mut hidden = Vec::new();
        let is_shown = |layer: &Layer| *layer == Layer::Background || panel && *layer == Layer::Panel;
        for layer in Layer::ALL.into_iter().filter(|layer| !is_shown(layer)) {
            let node = self.desktop.layer(output, layer);
            if let Some((id, node)) = node.and_then(|id| Some((id, self.scene.node_mut(id)?)))
                && std::mem::replace(&mut node.visible, false)
            {
                hidden.push(id);
            }
        }
        let frame = self.sample(onto, self.now(), None);
        frame.iter().for_each(|frame| self.bring_pictures(frame));
        for id in hidden {
            if let Some(node) = self.scene.node_mut(id) {
                node.visible = true;
            }
        }
        frame
    }

    /// A display is lit. What was not in its first picture comes in from now on.
    pub(super) fn is_lit(&mut self, output: OutputId, coming: Coming) {
        if let Some(timer) = coming.timer {
            self.cancel(timer);
        }
        // The greeter is locked for its whole lifetime. Black is not enough: the display may take no frame after it.
        if coming.has_lock && self.is_login_screen() {
            self.lock_shown(output);
        }
        self.want_wallpaper();
        if self.ready.at_login()
            || !coming.told
            || coming.whole
            || !self.has_shell()
            || !self.bar_belongs(output)
            || self.bar_hides()
        {
            return;
        }
        // Another display says how high it is.
        let known = self.outputs.entries.values().filter_map(|entry| entry.reserved.0.get(&Reserver::Panel));
        let height = known.map(|insets| insets.top + insets.bottom).fold(0., f64::max);
        let insets = self.bar_insets(if height > 0. { height } else { PANEL });
        if let Some(entry) = self.outputs.entries.get_mut(&output) {
            entry.bar = *entry.reserved.0.entry(Reserver::Panel).or_insert(insets);
        }
        self.panel_comes_late(output);
    }

    /// The session is locked. Displays that were ready to be lit get a picture without anything of the session, and losses are
    /// only noted.
    pub(crate) fn lock_outputs(&mut self) {
        self.backend.lock();
        self.screens_are_watched();
        let told = self.outputs.with_coming().into_iter().filter(|id| self.outputs.has_first(*id));
        told.collect::<Vec<_>>().into_iter().for_each(|id| self.light_soon(id));
        self.light_mirrors_again();
        self.look_at_all_soon();
    }

    /// It is not locked any more. What is still missing is taken for gone, for somebody is there again.
    pub(crate) fn unlock_outputs(&mut self) {
        self.screens_are_watched();
        self.give_up_lost();
        self.look_at_all_soon();
    }
}

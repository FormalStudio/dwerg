//! When each output is drawn, and what clients hear of it.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect, WindowId};
use dwerg_render::Counters;
use dwerg_scene::{Frame, NodeId};
use smithay::{
    desktop::utils::{OutputPresentationFeedback, send_frames_surface_tree, take_presentation_feedback_surface_tree},
    reexports::{
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::Monotonic,
    wayland::{compositor::is_sync_subsurface, presentation::Refresh},
};

use crate::{
    State, TimerId,
    backend::{BackendError, Begins, Schedule, Submission, Submitted, Wanted},
    fifo::may_tear,
    latch::Kind as Cost,
    ring::{Record, Ring, Timings, nanos},
    scanout::Scanout,
    surface::{root_of, wants_frame},
};

/// A frame that was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presented {
    /// When.
    pub at: Time,
    /// The display's own count, or 0 without one.
    pub sequence: u64,
    /// What `wp_presentation` tells clients about it.
    pub kind: Kind,
    /// Whether it was seen at all. Otherwise it is only no longer waited for.
    pub seen: bool,
    /// When it was handed over, and when the GPU was done with it, as far as the backend knows.
    pub made: Option<(Time, Time)>,
}

/// What a frame was and cost, for tests and for the report.
#[derive(Clone, Debug)]
pub struct FrameRecord {
    /// Where.
    pub output: OutputId,
    /// When it was begun.
    pub drawn_at: Time,
    /// The time it shows.
    pub shown_at: Time,
    /// When it was seen, as far as that is known when it is drawn. Else the same.
    pub seen_at: Time,
    /// Whether it was different from the one before.
    pub changed: bool,
    /// What it cost.
    pub counters: Counters,
    /// Whether it is a window's own buffer that is shown, and what kept it from that.
    pub scanout: Scanout,
    /// What the pictures cost that programs took of it.
    pub captured: Counters,
    /// The shell's surfaces in it whose picture is older than an update they were sent.
    pub stale: u32,
    /// The surfaces seen in it that committed since the frame before: role and name of one of the shell's, no role and the app
    /// id of a window, neither of anything else.
    pub commits: Vec<(Option<u32>, String)>,
    /// Where each window is drawn in it, in logical pixels of the output.
    pub places: Vec<(WindowId, Rect)>,
}

/// What happened since the control socket forgot what was before.
#[derive(Default)]
#[cfg_attr(not(feature = "test-control"), allow(dead_code))]
pub(crate) struct Log {
    /// The frames of all outputs.
    pub frames: Vec<FrameRecord>,
    /// Each commit of a surface of the shell: its role, its name and the output it was on.
    pub commits: Vec<(u32, String, OutputId)>,
    #[cfg(feature = "test-control")]
    pub game_graph_commits: u32,
    #[cfg(feature = "test-control")]
    pub game_wakeups: u32,
    #[cfg(feature = "test-control")]
    pub first_buffers: Vec<(usize, Time)>,
    #[cfg(feature = "test-control")]
    pub drawn: Vec<(String, (u32, u32), bool)>,
    /// The keys a screen reader heard of, and whether each went up.
    #[cfg(feature = "test-control")]
    pub heard_keys: Vec<(u32, bool)>,
    /// How many updates the shell was sent.
    pub updates: u32,
    /// Rectangles that were gone through in the regions that apps want blurred, once for each time.
    pub rectangles: Cell<usize>,
    /// Bytes of the compositor's own pictures that went to GPUs: in this turn of the event loop, in the turn with the most
    /// of them, and in all.
    pub sent: [usize; 3],
}

impl Log {
    /// A turn of the event loop is over.
    pub fn turn_ends(&mut self) {
        let [now, most, _] = &mut self.sent;
        *most = (*most).max(std::mem::take(now));
    }
}

/// What an output's next frame is doing.
#[derive(Clone, Copy, Default)]
enum Stage {
    /// There is none, or the backend cannot say yet when.
    #[default]
    None,
    /// It waits for its time to be drawn, which can still change.
    Planned(Schedule, TimerId),
    /// It waits to be seen.
    Drawn,
    /// The last one could not be drawn or shown, and it is not tried again before a [`pause`] is over.
    Failed(TimerId),
}

#[derive(Default)]
struct Progress {
    stage: Stage,
    /// Something is different since the last frame was drawn.
    dirty: bool,
    /// The last frame said that the next one looks different.
    moving: bool,
    /// What the next one is, as far as is known.
    kind: Cost,
    /// The overview was on its way in the last one.
    overview: bool,
    /// The last one had a window that hands may play in with a gamepad, of which nothing is known here: one that fills the
    /// output, a game, or one that tears.
    played: bool,
    /// It was one of the last two.
    game: bool,
    /// The display is switched off.
    off: bool,
    /// Something of it is captured then all the same.
    captures: Option<TimerId>,
    /// How many frames in a row could not be drawn or shown.
    failed: u32,
    /// When the first change came in that no frame shows yet.
    changed: Option<Time>,
    /// The fullscreen window in the last one, and whether it has committed since.
    window: Option<WlSurface>,
    since_window: u64,
    click: Option<Time>,
    fresh: bool,
    /// What the ring gets of the last one when it is seen.
    record: Option<Record>,
    ring: Ring,
    feedback: Option<OutputPresentationFeedback>,
    /// When a frame was last seen, by the display's own count of its refreshes.
    count: Option<(Time, u64)>,
    /// The last frame shows the lock, and the display did not keep an older one instead.
    under_lock: bool,
    /// It can be the last one of a session that ends, and whether the clock is in it.
    last_picture: Option<bool>,
    /// The time that the last frame shows.
    shown_at: Time,
    /// The nodes that something is seen of in the last frame.
    shown: BTreeSet<NodeId>,
    /// The roots of the trees that committed since the last frame, wherever they are. Only with a log.
    committed: Vec<WlSurface>,
}

/// The frames of all outputs.
#[derive(Default)]
pub(crate) struct Frames {
    outputs: BTreeMap<OutputId, Progress>,
    /// How many frames of an output came to the screen in each way.
    pub(crate) scanouts: BTreeMap<(OutputId, Scanout), u64>,
    /// When a tree of surfaces that is in no frame may draw all the same.
    unseen: HashMap<WlSurface, (Time, TimerId)>,
    /// Kept only while the control socket is open.
    pub(crate) log: Option<Log>,
}

/// How long after a change something is captured of an output that is off, which is as often as a display of 60 Hz.
const OFF: Duration = Duration::from_micros(16_667);

/// How often a frame that could not be drawn or shown is tried again. After that the output waits for something new.
const TRIES: u32 = 8;

/// How long an output rests after so many frames in a row that could not be drawn, when memory ran out for example, or that
/// the display did not take: 20 ms after the first and 2.5 s after the last that is tried again, or 5 s for all of them.
fn pause(failed: u32) -> Duration {
    Duration::from_millis(10) * 2_u32.pow(failed.min(TRIES))
}

impl Frames {
    pub(crate) fn game_history(&self, output: OutputId, root: &WlSurface) -> (Option<&Ring>, u64) {
        let Some(p) = self.outputs.get(&output).filter(|p| p.window.as_ref() == Some(root)) else {
            return (None, 0);
        };
        (Some(&p.ring), p.since_window)
    }

    pub(crate) fn game_press(&mut self, root: &WlSurface, now: Time) {
        for p in self.outputs.values_mut().filter(|p| p.window.as_ref() == Some(root)) {
            p.click.get_or_insert(now);
        }
    }

    fn shows(&self, nodes: &[NodeId]) -> bool {
        self.outputs.values().any(|progress| progress.shows(nodes))
    }
}

impl Progress {
    fn shows_again(&mut self, output: OutputId) {
        if std::mem::take(&mut self.failed) > 0 {
            tracing::warn!(?output, "frames are shown again");
        }
    }

    fn shows(&self, nodes: &[NodeId]) -> bool {
        nodes.iter().any(|node| self.shown.contains(node))
    }

    /// Whether the backend is to keep room for its next frame.
    fn wants(&self) -> bool {
        (self.dirty || self.moving) && !matches!(self.stage, Stage::Failed(_))
    }

    /// A redraw can already be planned for an unrelated commit. The first new picture of the fullscreen
    /// window changes its priority even if nothing else in that plan changed.
    fn fullscreen_commit(&mut self) -> bool {
        !std::mem::replace(&mut self.fresh, true) && self.wants()
    }

    /// The next one for the backend. `waits` says that a hand waits for it.
    fn wanted(&self, output: OutputId, waits: bool) -> Wanted {
        let moves = self.moving || matches!(self.kind, Cost::Opens | Cost::Starts);
        let begins = match () {
            () if waits || self.played => Begins::Late,
            () if moves => Begins::AtOnce,
            () => Begins::Ahead,
        };
        // Of what moves there is something new from the last frame on, whatever else changes meanwhile.
        let since = self.changed.filter(|_| !self.moving).unwrap_or(self.shown_at);
        Wanted { output, begins, since, fresh: self.fresh, video: !waits && !moves && !self.game, kind: self.kind }
    }
}

impl State {
    /// The time that a change of a motion counts from: that of the picture drawn last when things move, which can be ahead
    /// of the clock. From an earlier one they would seem to jump by what they moved since.
    pub(crate) fn moment(&self) -> Time {
        let moving = self.frames.outputs.values().filter(|progress| progress.moving);
        moving.map(|progress| progress.shown_at).min().unwrap_or_default().max(self.now())
    }

    /// Whether the last frame of a display said that its next one looks different.
    pub(crate) fn is_moving(&self) -> bool {
        self.frames.outputs.values().any(|progress| progress.moving)
    }

    /// Has an output drawn again. Call it after every change of the scene; several before the same frame are one.
    pub fn redraw(&mut self, output: OutputId) {
        self.look_soon(output);
        let mut shown = self.outputs.mirrors_of(output);
        if !self.outputs.is_new(output) || self.outputs.shown_by(output) != output {
            shown.push(output);
        }
        if shown.into_iter().filter(|output| self.mark(*output)).count() > 0 {
            self.replan();
        }
    }

    /// Has all outputs drawn again.
    pub fn redraw_all(&mut self) {
        self.look_at_all_soon();
        let marked = self.outputs.lit().into_iter().filter(|output| self.mark(*output)).count();
        if marked > 0 {
            self.replan();
        }
    }

    /// Notes that an output is different, and says whether that is news. An overview that opens or closes is, also when the
    /// next frame has its time already: it has to be begun earlier. Whether anything else moves is only looked for once for
    /// each frame, since that goes through the whole scene, and a client may commit a thousand times before the next one.
    fn mark(&mut self, output: OutputId) -> bool {
        self.capture_soon(output);
        let (now, overview) = (self.now(), self.desktop.overview_moves());
        let progress = self.frames.outputs.entry(output).or_default();
        let known = std::mem::replace(&mut progress.dirty, true);
        progress.changed.get_or_insert(now);
        let before = progress.kind;
        if overview && !progress.overview {
            progress.kind = Cost::Opens;
        } else if !known && !progress.moving {
            let frame = self.scene.sample(self.outputs.shown_by(output), now);
            if frame.is_some_and(|frame| frame.moving) {
                progress.kind = Cost::Starts;
            }
        }
        !known && !progress.moving || progress.kind != before
    }

    /// Plans the next frame of every output that has something new to show, together, and moves the ones that have not
    /// begun. For the backend, when it can say more than at the last plan: a GPU is free again, or frames cost something
    /// else.
    pub fn replan(&mut self) {
        self.art_follows_seat();
        let now = self.now();
        let wants = self.frames.outputs.iter().filter(|(_, progress)| progress.wants());
        let waits = self.input.waiting.waits(now);
        let wanted: Vec<_> = wants.map(|(output, progress)| progress.wanted(*output, waits)).collect();
        let plans = self.backend.plan(&wanted, now);
        for Wanted { output, .. } in wanted {
            let stage = self.frames.outputs.get(&output).map(|progress| progress.stage).unwrap_or_default();
            let plan = plans.iter().find(|plan| plan.output == output).copied();
            let next = match (stage, plan) {
                (Stage::Drawn, _) => continue,
                (Stage::Planned(old, _), Some(new)) if old == new => continue,
                (_, None) => Stage::None,
                // Always through a timer: what asked for the frame may be in the middle of a change.
                (_, Some(new)) => Stage::Planned(new, self.at(new.draw_at, move |state| state.draw(new))),
            };
            if let Stage::Planned(_, timer) = stage {
                self.cancel(timer);
            }
            if let Some(progress) = self.frames.outputs.get_mut(&output) {
                progress.stage = next;
            }
        }
    }

    /// Whether an output has something to show that no frame was drawn for yet.
    pub fn owes_frame(&self, output: OutputId) -> bool {
        self.frames.outputs.get(&output).is_some_and(Progress::wants)
    }

    /// Whether any output has a frame that is still to be drawn.
    pub(crate) fn has_planned(&self) -> bool {
        self.frames.outputs.values().any(|progress| matches!(progress.stage, Stage::Planned(..)))
    }

    /// Whether an output shows a game, or a window that tears.
    fn shows_game(&self, output: OutputId) -> bool {
        let plays = |root: &WlSurface| self.xdg.window(root).is_some() && (self.is_game(root) || may_tear(root));
        self.shown(output).any(plays)
    }

    fn draw(&mut self, Schedule { output, shown_at, .. }: Schedule) {
        let drawn_at = self.now();
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        // What is let go of now belongs to this frame, and plans no other one.
        progress.stage = Stage::Drawn;
        self.release_due(output, shown_at);
        self.pull_with_frame();
        let drifts = self.drift_with_frame(output, shown_at);
        self.lay_committed();
        self.look_for_desktop();
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.stage = Stage::None;
        progress.dirty = false;
        progress.kind = Cost::Follows;
        progress.overview = self.desktop.overview_moves();
        let carried = self.pose_drag(shown_at);
        self.preview_frame(shown_at);
        let shows = self.outputs.shown_by(output);
        let locked = self.locked_nodes(shows).filter(|_| !self.leaves(shows));
        let frame = if self.ready.at_login() {
            self.login_picture(shows, output, shown_at)
        } else {
            self.sample(output, shown_at, locked.as_deref())
        };
        let Some(mut frame) = frame else { return };
        if !self.ready.at_login() && !self.is_ending() {
            frame.cursor = self.cursor_node(shows);
        }
        let (fullscreen, window) =
            if locked.is_some() { (None, None) } else { self.fullscreen_in(output, &frame).unzip() };
        frame.fullscreen = fullscreen;
        frame.moving |= self.panel_frame(output, shown_at);
        let window = window.flatten().or_else(|| {
            let id = self.desktop.layout().focus()?;
            let root = self.xdg.surface(id)?;
            (self.window_output(id) == Some(output) && self.is_game(root)).then(|| root.clone())
        });
        self.bring_pictures(&frame);
        let since_input = self.input.waiting.since(drawn_at);
        let owes_lock = self.owes_lock(output);
        let last_picture = self.last_picture(shows, shown_at);
        let magnified = self.magnified(shows, &frame);
        let shown = magnified.as_ref().unwrap_or(&frame);
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        let Submitted { submission, counters, way } = match self.backend.submit(shown) {
            Ok(done) => done,
            Err(error) => {
                if let BackendError::Render(_) = error {
                    self.free_caches(output, drawn_at);
                }
                return self.refused(output, &error);
            }
        };
        // One that is queued can still be refused.
        if submission != Submission::Queued {
            progress.shows_again(output);
        }
        progress.stage = Stage::Drawn;
        // The first one after the lock always looks different. What is not shown now is held back behind an older one.
        let changed = matches!(submission, Submission::Timed(_) | Submission::Queued);
        progress.last_picture = last_picture.filter(|_| submission != Submission::Held);
        progress.under_lock = locked.is_some() && (changed || !owes_lock);
        progress.shown_at = shown_at;
        let moves = std::mem::replace(&mut progress.moving, frame.moving || carried || drifts) || progress.moving;
        let device = self.outputs.info(output).map(|info| info.device);
        // The clients draw for the output, and no more often for one that mirrors it.
        let renderer = device.filter(|_| shows == output).and_then(|device| self.backend.renderer(device));
        progress.shown = renderer.map(|renderer| renderer.shown(output).clone()).unwrap_or_default();
        if submission != Submission::Held {
            self.check_obstruction(shown);
        }
        let game = self.shows_game(output);
        if let Some(progress) = self.frames.outputs.get_mut(&output) {
            (progress.played, progress.game) = (game || frame.fullscreen.is_some(), game);
        }
        let presented = match submission {
            Submission::Timed(presented) => presented,
            _ => {
                let sequence = self.count_at(output, shown_at);
                Presented { at: shown_at, sequence, kind: Kind::Vsync, seen: true, made: None }
            }
        };
        let seen_at = presented.at;
        let captured = self.capture(output, &frame, locked.is_some());
        let scanout = self.scanout(output, shown, way);
        *self.frames.scanouts.entry((output, scanout)).or_default() += u64::from(changed);
        if let Some(progress) = self.frames.outputs.get_mut(&output) {
            let fresh = std::mem::take(&mut progress.fresh) || window != progress.window;
            if window != progress.window {
                progress.since_window = nanos(drawn_at);
                progress.click = None;
            }
            progress.window = window;
            let before = progress.ring.last().map(|last| last.seen).filter(|_| moves);
            let since = progress.changed.take().map(nanos).or(before);
            progress.record = changed.then(|| {
                let [began, planned] = [drawn_at, shown_at].map(nanos);
                let (changed, fresh) = (since.unwrap_or(began), fresh && progress.window.is_some());
                let [handed, drawn, seen] = [began; 3];
                let panel = self.game_panel.active();
                Record {
                    changed,
                    began,
                    handed,
                    drawn,
                    planned,
                    seen,
                    since_input,
                    scanout,
                    fresh,
                    panel,
                    tore: false,
                    click_us: 0,
                }
            });
        }
        if self.frames.log.is_some() {
            let (stale, commits, places) = (self.stale(output), self.new_in(output), self.places(shown));
            let record = FrameRecord {
                output,
                drawn_at,
                shown_at,
                seen_at,
                changed,
                counters,
                scanout,
                captured,
                stale,
                commits,
                places,
            };
            if let Some(log) = &mut self.frames.log {
                log.frames.push(record);
            }
        }
        // A picture without a difference is seen in the frame that is there. One that is held back is not.
        if submission != Submission::Held {
            self.take_feedback(output);
        }
        self.keep_buffers(&frame);
        let trees: Vec<_> = self.surfaces.trees().map(|(root, nodes)| (root.clone(), nodes)).collect();
        for (root, nodes) in trees {
            self.frame_unseen(&root, &nodes, self.unseen_wait(&root));
        }
        if submission != Submission::Queued {
            self.at(seen_at, move |state| state.presented(output, presented));
        }
        if moves {
            self.refresh_pointer();
            // It shows a later moment than this one, and after the last one that moves nothing asks again.
            if !(frame.moving || carried) {
                self.at(shown_at, Self::refresh_pointer);
            }
        }
        let shown: Vec<_> = self.shown(output).cloned().collect();
        self.end_turns(&shown);
        self.look_when_due();
        self.light_behind();
    }

    /// Where the time of the last frames of each output went, for the backend's report.
    pub fn timings(&self) -> impl Iterator<Item = (OutputId, Timings)> {
        self.frames.outputs.iter().map(|(output, progress)| (*output, progress.ring.timings(self.now())))
    }

    /// The shell is sent an update. Without this a test cannot tell a run without a stale picture from one in which no
    /// picture was asked for.
    pub(crate) fn note_update(&mut self) {
        self.frames.log.iter_mut().for_each(|log| log.updates += 1);
    }

    /// The rectangles of a region are gone through.
    pub(crate) fn note_rectangles(&self, count: usize) {
        self.frames.log.iter().for_each(|log| log.rectangles.set(log.rectangles.get() + count));
    }

    /// A part of a picture goes to a GPU.
    pub(crate) fn note_sent(&mut self, bytes: usize) {
        self.frames.log.iter_mut().for_each(|log| [0, 2].iter().for_each(|i| log.sent[*i] += bytes));
    }

    /// The shell's surfaces that an output shows although they owe a newer picture.
    fn stale(&self, output: OutputId) -> u32 {
        self.shown(output).filter(|root| self.shell_waits_for(root) == Some(true)).count() as u32
    }

    /// The outputs with a surface of a tree in their last frame.
    pub(crate) fn shown_on(&self, root: &WlSurface) -> Vec<OutputId> {
        let nodes = self.surfaces.trees().find(|(other, _)| *other == root).map(|(_, nodes)| nodes).unwrap_or_default();
        self.frames.outputs.iter().filter(|(_, progress)| progress.shows(&nodes)).map(|(output, _)| *output).collect()
    }

    /// The roots of the trees in the last frame of an output.
    pub(crate) fn shown(&self, output: OutputId) -> impl Iterator<Item = &WlSurface> {
        let progress = self.frames.outputs.get(&output);
        let trees = progress.into_iter().flat_map(|progress| self.surfaces.trees().map(move |tree| (progress, tree)));
        trees.filter(|(progress, (_, nodes))| progress.shows(nodes)).map(|(_, (root, _))| root)
    }

    /// A surface was committed, which a frame shows from now on.
    pub(crate) fn note_commit(&mut self, surface: &WlSurface) {
        if is_sync_subsurface(surface) {
            return;
        }
        let (root, logs) = (root_of(surface), self.frames.log.is_some());
        #[cfg(feature = "test-control")]
        if root != *surface
            && self.shell_name(&root).is_some_and(|(_, name)| name == "game")
            && let Some(log) = &mut self.frames.log
        {
            log.game_graph_commits += 1;
        }
        let mut replan = false;
        for progress in self.frames.outputs.values_mut() {
            if progress.window.as_ref() == Some(&root) {
                replan |= progress.fullscreen_commit();
            }
            if logs && !progress.committed.contains(&root) {
                progress.committed.push(root.clone());
            }
        }
        if replan {
            self.replan();
        }
    }

    /// What the last frame of an output shows a commit of for the first time.
    fn new_in(&mut self, output: OutputId) -> Vec<(Option<u32>, String)> {
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return Vec::new() };
        let committed = std::mem::take(&mut progress.committed);
        let name = |root: &WlSurface| match (self.shell_name(root), self.xdg.window(root)) {
            (Some((role, name)), _) => (Some(role), name),
            (None, Some(window)) => (None, self.xdg.info(window).app_id),
            (None, None) => (None, String::new()),
        };
        self.shown(output).filter(|root| committed.contains(*root)).map(name).collect()
    }

    /// Where a frame has each window.
    fn places(&self, frame: &Frame) -> Vec<(WindowId, Rect)> {
        let one = frame.scale;
        let logical = |r: Rect| Rect::new(r.x / one, r.y / one, r.width / one, r.height / one);
        let place = |root: &WlSurface| {
            let (pictures, own) = self.surfaces.laid(root);
            let node = pictures[own?].node;
            frame.quads.iter().find(|quad| quad.node == node).map(|quad| logical(quad.rect))
        };
        let windows = self.desktop.layout().windows();
        windows.filter_map(|window| Some((window.id, place(self.xdg.surface(window.id)?)?))).collect()
    }

    /// The last frame of an output was not drawn, or the display did not take it. For the backend, when that comes out after it
    /// has answered [`Submission::Queued`]: the next frame it is given shows the same and has to be drawn whole.
    pub fn refused(&mut self, output: OutputId, error: &dyn std::fmt::Display) {
        self.obstruction_presented(output, false);
        if let Some(on) = self.backend.extra_brightness_failed(output) {
            self.panel_refused(output, on);
        }
        // It may have the session on it still.
        let has_to = self.owes_lock(output);
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.failed = progress.failed.saturating_add(1);
        // The next frame shows what this one would have.
        if let Some(record) = progress.record.take() {
            progress.changed = Some(Time::from_start(Duration::from_nanos(record.changed)));
            progress.fresh |= record.fresh;
        }
        if progress.failed == 1 {
            tracing::error!(%error, ?output, "a frame was not shown, and is tried again");
        }
        progress.dirty = has_to || progress.failed <= TRIES;
        progress.moving &= progress.dirty;
        let wait = pause(progress.failed);
        let before = progress.stage;
        let again = self.after(wait, move |state| state.try_again(output));
        if let Some(progress) = self.frames.outputs.get_mut(&output) {
            progress.stage = Stage::Failed(again);
        }
        if let Stage::Planned(_, timer) | Stage::Failed(timer) = before {
            self.cancel(timer);
        }
        // Another output may have waited for this one.
        self.replan();
    }

    /// Memory may have run out, so what can be made again goes from the GPU of an output before its next frame.
    fn free_caches(&mut self, output: OutputId, now: Time) {
        let device = self.outputs.info(output).map(|info| info.device);
        if let Some(renderer) = device.and_then(|device| self.backend.renderer(device))
            && let Err(error) = renderer.trim(now, Duration::ZERO)
        {
            tracing::warn!(%error, "no memory of the GPU could be freed");
        }
    }

    fn try_again(&mut self, output: OutputId) {
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.stage = Stage::None;
        if progress.dirty {
            return self.replan();
        }
        if progress.failed == TRIES + 1 {
            tracing::error!(?output, "it shows an old picture until something is different");
        }
        // Its clients still wait to hear that they may draw, and would show nothing different otherwise.
        self.presented(output, Presented { at: self.now(), sequence: 0, kind: Kind::empty(), seen: false, made: None });
    }

    /// An output is gone. The others may have waited for its frames, and a surface that only it showed is owed its
    /// callback, also when there is no other output.
    pub(crate) fn remove_frames(&mut self, output: OutputId) {
        self.obstruction_presented(output, false);
        if let Some(progress) = self.frames.outputs.remove(&output) {
            progress.captures.into_iter().for_each(|timer| self.cancel(timer));
            if let Stage::Planned(_, timer) | Stage::Failed(timer) = progress.stage {
                self.cancel(timer);
            }
        }
        self.frames.scanouts.retain(|(other, _), _| *other != output);
        self.fifo.drop_output(output);
        self.shows_nothing(output);
    }

    /// Whether a display is to be lit. What becomes of it is heard later.
    pub fn power(&mut self, output: OutputId, on: bool) {
        self.backend.power(output, on);
        self.outputs.mirrors_of(output).into_iter().for_each(|mirror| self.backend.power(mirror, on));
        self.note_power();
    }

    /// Whether displays that come from now on are lit.
    pub fn power_new(&mut self, on: bool) {
        self.backend.power_new(on);
        self.note_power();
        self.outputs.dark = !on;
        self.screens_are_watched();
    }

    /// Hears which outputs went on or off. For the backend, when it has news of that, or of a pipe that
    /// [`shows_gone`](crate::backend::Backend::shows_gone) spoke of.
    pub fn note_power(&mut self) {
        for (output, on) in self.backend.take_powered() {
            self.powered(output, on);
        }
        self.cover_changed();
    }

    /// An output has gone on, or its pipe is off now. The surfaces on one that is off are not seen, and their clients draw no
    /// more often than those of hidden ones.
    fn powered(&mut self, output: OutputId, on: bool) {
        tracing::info!(?output, on, "a display was switched");
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.off = !on;
        // Its count can begin anew with the next pipe.
        (progress.changed, progress.record, progress.count) = (None, None, None);
        if on {
            progress.dirty = true;
            self.sight_changed();
            return self.replan();
        }
        progress.shown.clear();
        progress.feedback = None;
        self.obstruction_presented(output, false);
        self.sight_changed();
        self.lock_dark(output);
        self.shows_nothing(output);
        self.capture_soon(output);
    }

    /// An output is held: it has no pipe, and counts as there. The clients on it go on at its rate.
    pub(crate) fn hold_frames(&mut self, output: OutputId) {
        if let Some(Stage::Planned(_, timer) | Stage::Failed(timer)) =
            self.frames.outputs.get(&output).map(|progress| progress.stage)
        {
            self.cancel(timer);
        }
        if let Some(progress) = self.frames.outputs.get_mut(&output) {
            (progress.stage, progress.failed) = (Stage::None, 0);
        }
        self.powered(output, false);
    }

    /// It has one again.
    pub(crate) fn go_on_with_frames(&mut self, output: OutputId) {
        self.powered(output, true);
    }

    /// Whether the pipe of an output is off, as the backend has told.
    pub(crate) fn is_off(&self, output: OutputId) -> bool {
        self.frames.outputs.get(&output).is_some_and(|progress| progress.off)
    }

    /// Has pictures made that programs wait for of an output that is off, or of a window on it. It has no frames that they
    /// could follow.
    fn capture_soon(&mut self, output: OutputId) {
        let waits = |progress: &Progress| progress.off && progress.captures.is_none();
        if self.frames.outputs.get(&output).is_some_and(waits) && self.wants_capture(output) {
            let timer = self.after(OFF, move |state| state.capture_unlit(output));
            if let Some(progress) = self.frames.outputs.get_mut(&output) {
                progress.captures = Some(timer);
            }
        }
    }

    fn capture_unlit(&mut self, output: OutputId) {
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.captures = None;
        if !progress.off {
            return;
        }
        self.fail_captures(output);
        self.lay_committed();
        if let Some(mut frame) = self.scene.sample(output, self.now()) {
            frame.cursor = self.cursor_node(output);
            self.capture(output, &frame, false);
        }
    }

    /// The last frame of an output is not seen any more, and there is no next one for now.
    fn shows_nothing(&mut self, output: OutputId) {
        self.sync.drop_buffers(output);
        let trees: Vec<_> = self.surfaces.trees().map(|(root, nodes)| (root.clone(), nodes)).collect();
        for (root, nodes) in trees {
            self.frame_unseen(&root, &nodes, self.unseen_wait(&root));
        }
        self.look_when_due();
        self.replan();
    }

    /// The trees that an output shows a part of and whose own output has the rest. That one gives them their pace.
    fn paced_elsewhere(&self, output: OutputId) -> Vec<WlSurface> {
        let guests = self.desktop.guests(output).filter_map(|id| {
            let (root, home) = (self.xdg.surface(id)?, self.frames.outputs.get(&self.window_output(id)?)?);
            let (_, nodes) = self.surfaces.trees().find(|(other, _)| *other == root)?;
            home.shows(&nodes).then(|| root.clone())
        });
        guests.collect()
    }

    fn take_feedback(&mut self, output: OutputId) {
        let elsewhere = self.paced_elsewhere(output);
        let (Some(on), Some(progress)) = (self.outputs.output(output), self.frames.outputs.get_mut(&output)) else {
            return;
        };
        let mut feedback = OutputPresentationFeedback::new(on);
        let shown = self.surfaces.trees().filter(|(root, nodes)| progress.shows(nodes) && !elsewhere.contains(root));
        for (surface, _) in shown {
            take_presentation_feedback_surface_tree(
                surface,
                &mut feedback,
                |_, _| Some(on.clone()),
                |_, _| Kind::Vsync,
            );
        }
        progress.feedback = Some(feedback);
    }

    /// The display's own count at a refresh for which it was given nothing, or 0 without one. With a variable rate nobody
    /// knows how often it has shown the last frame again.
    fn count_at(&self, output: OutputId, at: Time) -> u64 {
        let Some((seen, count)) = self.frames.outputs.get(&output).and_then(|progress| progress.count) else {
            return 0;
        };
        match self.backend.refresh(output) {
            Refresh::Fixed(period) if !period.is_zero() => {
                let since = at.since_start().saturating_sub(seen.since_start());
                count + (since.as_secs_f64() / period.as_secs_f64()).round() as u64
            }
            _ => count,
        }
    }

    /// The last submitted frame of an output is seen now. For the backend, when it answered
    /// [`Submission::Queued`]. Clients may draw their next picture.
    pub fn presented(&mut self, output: OutputId, presented: Presented) {
        self.obstruction_presented(output, presented.seen);
        let refresh = self.backend.refresh(output);
        let elsewhere = self.paced_elsewhere(output);
        if let Some(Stage::Failed(again) | Stage::Planned(_, again)) =
            self.frames.outputs.get(&output).map(|progress| progress.stage)
        {
            self.cancel(again);
        }
        // A mirror has none.
        let on = self.outputs.output(output);
        let Some(progress) = self.frames.outputs.get_mut(&output) else { return };
        progress.stage = Stage::None;
        let last = std::mem::take(&mut progress.last_picture);
        let locked = presented.seen && std::mem::take(&mut progress.under_lock);
        let record = progress.record.take();
        if presented.seen {
            progress.shows_again(output);
            if let Some(record) = record {
                let (handed, drawn) =
                    presented.made.map_or((record.began, record.began), |(a, b)| (nanos(a), nanos(b)));
                let mut click_us = 0;
                if record.fresh
                    && let Some(at) = progress.click.take()
                {
                    click_us = ((presented.at - at).as_micros().min(u32::MAX as u128) as u32).max(1);
                }
                // A host's window has no count of refreshes, and its flags say nothing of tearing.
                let is_known = presented.sequence > 0;
                let tore = self.surfaces.faults.tears || is_known && !presented.kind.contains(Kind::Vsync);
                progress.ring.push(Record { handed, drawn, seen: nanos(presented.at), click_us, tore, ..record });
            }
        }
        if presented.sequence > 0 {
            progress.count = Some((presented.at, presented.sequence));
        }
        self.sync.release_buffers(output);
        self.fifo.note_seen(output, presented.at);
        let at = presented.at.since_start();
        if let Some(mut feedback) = progress.feedback.take() {
            feedback.presented::<_, Monotonic>(at, refresh, presented.sequence, presented.kind);
        }
        let shown = self.surfaces.trees().filter(|(root, nodes)| progress.shows(nodes) && !elsewhere.contains(root));
        for ((surface, _), on) in shown.filter_map(|tree| Some((tree, on?))) {
            send_frames_surface_tree(surface, on, at, None, |_, _| Some(on.clone()));
        }
        if locked {
            self.lock_shown(output);
        }
        if presented.seen {
            self.is_ready();
            self.look_for_first_picture();
            if let Some(is_whole) = last {
                self.last_picture_seen(output, is_whole);
            }
        }
        self.art_seen(output);
        // Another output may have waited for this one, when the GPU had no room for both.
        self.replan();
    }

    /// Has every output drawn as soon as it can be, also one that waits because its last frames failed. For the lock.
    pub(crate) fn restart_frames(&mut self) {
        for output in self.outputs.lit() {
            let progress = self.frames.outputs.entry(output).or_default();
            (progress.dirty, progress.failed, progress.under_lock) = (true, 0, false);
            progress.last_picture = None;
            if let Stage::Failed(again) = progress.stage {
                progress.stage = Stage::None;
                self.cancel(again);
            }
        }
        self.replan();
    }

    /// Lets a tree of surfaces that asked for a frame callback draw after this wait when no output shows it. Without that
    /// the client would wait until it is seen again, and show an old picture then. A later call can only shorten the wait,
    /// so a client that commits all the time still draws no more often.
    pub(crate) fn frame_unseen(&mut self, root: &WlSurface, nodes: &[NodeId], wait: Duration) {
        let (shown, now) = (self.frames.shows(nodes), self.now());
        let watched = shown || self.is_captured(root);
        if self.fifo.note_shown(root, watched, now) {
            self.window_in_sight(root, watched);
        }
        if shown || !wants_frame(root) {
            return self.forget_unseen(root);
        }
        let due = now + wait;
        if self.frames.unseen.get(root).is_some_and(|(running, _)| *running <= due) {
            return;
        }
        self.forget_unseen(root);
        let surface = root.clone();
        let timer = self.at(due, move |state| state.let_draw_unseen(&surface));
        self.frames.unseen.insert(root.clone(), (due, timer));
    }

    fn let_draw_unseen(&mut self, root: &WlSurface) {
        self.frames.unseen.remove(root);
        let first = self.outputs.ids().first().and_then(|id| self.outputs.output(*id));
        let Some(on) = first.or_else(|| self.outputs.last()) else { return };
        let now = self.now().since_start();
        send_frames_surface_tree(root, on, now, None, |_, _| Some(on.clone()));
        self.end_turns([root]);
    }

    /// A tree that is in no frame can be in one soon, and need not wait any longer to draw.
    pub(crate) fn wake_unseen(&mut self, root: &WlSurface) {
        if let Some((_, timer)) = self.frames.unseen.get(root) {
            self.cancel(*timer);
            self.let_draw_unseen(root);
        }
    }

    /// The tree is seen, or gone.
    pub(crate) fn forget_unseen(&mut self, root: &WlSurface) {
        if let Some((_, timer)) = self.frames.unseen.remove(root) {
            self.cancel(timer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_that_fills_the_output_is_a_video_and_a_game_is_none() {
        let wanted = |progress: Progress, waits| {
            let wanted = progress.wanted(OutputId::new(1).unwrap(), waits);
            (wanted.begins, wanted.video)
        };
        let film = || Progress { played: true, ..Progress::default() };
        assert_eq!(wanted(Progress::default(), false), (Begins::Ahead, true));
        assert_eq!(wanted(film(), false), (Begins::Late, true));
        assert_eq!(wanted(film(), true), (Begins::Late, false));
        assert_eq!(wanted(Progress { game: true, ..film() }, false), (Begins::Late, false));
        assert_eq!(wanted(Progress { moving: true, ..film() }, false), (Begins::Late, false));
        assert_eq!(wanted(Progress { kind: Cost::Starts, ..Progress::default() }, false), (Begins::AtOnce, false));
    }

    #[test]
    fn a_redraw_beside_a_paused_game_is_not_a_fresh_game_frame() {
        let output = OutputId::new(1).unwrap();
        let mut game = Progress { dirty: true, played: true, game: true, ..Progress::default() };
        assert!(!game.wanted(output, false).fresh);
        assert!(game.fullscreen_commit(), "the pending redraw needs a new plan");
        assert!(game.wanted(output, false).fresh);
        assert!(!game.fullscreen_commit(), "one new plan covers further commits");
        assert!(!Progress::default().fullscreen_commit(), "the first redraw will plan it");
    }

    #[test]
    fn what_moves_waits_from_the_last_frame_on_whatever_changes_meanwhile() {
        let at = |millis| Time::ZERO + Duration::from_millis(millis);
        let since = |moving, changed| {
            let progress = Progress { moving, changed, shown_at: at(10), ..Progress::default() };
            progress.wanted(OutputId::new(1).unwrap(), false).since
        };
        assert_eq!(since(false, Some(at(17))), at(17));
        assert_eq!([None, Some(at(17))].map(|changed| since(true, changed)), [at(10); 2]);
    }
}

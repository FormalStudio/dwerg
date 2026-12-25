//! Commits that wait for their turn: `fifo-v1` and `commit-timing-v1`, the tearing hint, and how often a window that nobody
//! sees may draw.

mod tearing;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use smithay::{
    reexports::{
        rustix::time::Timespec,
        wayland_server::{Client, DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    },
    utils::Monotonic,
    wayland::{
        commit_timing::{CommitTimerStateUserData, CommitTimingManagerState},
        compositor::{Barrier, SurfaceData, TraversalAction, add_blocker, with_states, with_surface_tree_upward},
        fifo::{FifoBarrierCachedState, FifoManagerState},
        presentation::Refresh,
    },
};

use self::tearing::TearingControl;
pub(crate) use self::tearing::may_tear;
use crate::{State, TimerId, latch, surface::root_of};

/// When a frame is seen is a prediction, and what a client computes from the last one is off by as much.
const EARLY: Duration = Duration::from_micros(100);

/// How many refreshes after the last frame the time of one can be told from it. The rate is known to a thousandth of a hertz
/// only.
const KNOWN_AHEAD: u128 = 100;

/// How long a hidden game goes on as if it were seen, and how often it draws after that.
const GAME_GOES_ON: Duration = Duration::from_secs(30);
const GAME_AT_REST: Duration = Duration::from_millis(100);

/// A commit that is not to be seen before a time.
struct Due {
    at: Time,
    surface: WlSurface,
    client: Client,
    barrier: Barrier,
}

/// What is waiting.
pub struct Fifo {
    _turns: FifoManagerState,
    _timing: CommitTimingManagerState,
    _tearing: TearingControl,
    due: Vec<Due>,
    /// When the next of them has to be looked at.
    timer: Option<(Time, TimerId)>,
    /// When the last frame of an output was seen, from which its next refreshes are known.
    seen: BTreeMap<OutputId, Time>,
    /// Since when trees of surfaces are in no frame.
    hidden: HashMap<WlSurface, Time>,
}

impl Fifo {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            _turns: FifoManagerState::new::<State>(display),
            // Without its own blockers, which nothing says the time of.
            _timing: CommitTimingManagerState::unmanaged::<State>(display),
            _tearing: TearingControl::new(display),
            due: Vec::new(),
            timer: None,
            seen: BTreeMap::new(),
            hidden: HashMap::new(),
        }
    }

    /// How many commits of a client wait for a time. Those of a synchronized subsurface are no part of a held commit before
    /// its parent has one.
    pub(crate) fn waits_of(&self, client: &Client) -> usize {
        self.due.iter().filter(|due| due.client == *client).count()
    }

    /// A frame of an output was seen.
    pub(crate) fn note_seen(&mut self, output: OutputId, at: Time) {
        self.seen.insert(output, at);
    }

    /// An output is gone.
    pub(crate) fn drop_output(&mut self, output: OutputId) {
        self.seen.remove(&output);
    }

    /// Whether somebody sees a tree of surfaces. Says whether that is news.
    pub(crate) fn note_shown(&mut self, root: &WlSurface, shown: bool, now: Time) -> bool {
        if shown {
            return self.hidden.remove(root).is_some();
        }
        let news = !self.hidden.contains_key(root);
        if news {
            self.hidden.insert(root.clone(), now);
        }
        news
    }
}

/// Whether later commits of a surface wait until this one had its turn on the screen.
pub(crate) fn has_turn(states: &SurfaceData) -> bool {
    let cached = states.cached_state.has::<FifoBarrierCachedState>();
    cached && states.cached_state.get::<FifoBarrierCachedState>().current().barrier.is_some()
}

impl State {
    /// Holds a commit back that is to be seen later.
    pub(crate) fn hold_until_due(&mut self, surface: &WlSurface, client: &Client) {
        let timestamp = with_states(surface, |states| {
            let timer = states.data_map.get::<CommitTimerStateUserData>()?;
            timer.borrow_mut().timestamp.take()
        });
        let Some(timestamp) = timestamp else { return };
        let Timespec { tv_sec, tv_nsec } = smithay::utils::Time::<Monotonic>::from(timestamp).into();
        // Before the clock began is past.
        let Ok(seconds) = u64::try_from(tv_sec) else { return };
        let at = Time::from_start(Duration::new(seconds, tv_nsec as u32));
        if at <= self.now() {
            return;
        }
        let barrier = Barrier::new(false);
        add_blocker(surface, barrier.clone());
        let due = Due { at, surface: surface.clone(), client: client.clone(), barrier };
        let next = self.look_at(&due).0;
        self.fifo.due.push(due);
        if self.fifo.timer.as_ref().is_none_or(|(at, _)| next < *at) {
            self.look_at_due_from(next);
        }
    }

    /// Lets go of the commits that a frame seen at a time is to show. Those of surfaces that no output shows have to be
    /// past, since there is no refresh to meet.
    pub(crate) fn release_due(&mut self, output: OutputId, shown_at: Time) {
        if self.fifo.due.is_empty() {
            return;
        }
        #[allow(clippy::mutable_key_type, reason = "its hash is made of its number")]
        let shown: std::collections::HashSet<_> = self.shown(output).cloned().collect();
        self.release(|due| due.at <= shown_at + EARLY && shown.contains(&root_of(&due.surface)));
    }

    fn release(&mut self, ready: impl Fn(&Due) -> bool) {
        let ready: Vec<_> = self.fifo.due.extract_if(.., |due| ready(due)).collect();
        ready.iter().for_each(|due| due.barrier.signal());
        self.apply_all(ready.into_iter().map(|due| due.client));
    }

    /// Applies what is ready of some clients.
    fn apply_all(&mut self, clients: impl Iterator<Item = Client>) {
        let mut done = Vec::new();
        for client in clients {
            if !done.contains(&client) {
                self.apply_ready(&client);
                done.push(client);
            }
        }
    }

    /// Sets the timer for the next commit that is due.
    pub(crate) fn look_when_due(&mut self) {
        if let Some((_, timer)) = self.fifo.timer.take() {
            self.cancel(timer);
        }
        let next = self.fifo.due.iter().map(|due| self.look_at(due).0).min();
        if let Some(next) = next {
            self.look_at_due_from(next);
        }
    }

    fn look_at_due_from(&mut self, at: Time) {
        let timer = self.at(at, Self::look_at_due);
        if let Some((_, before)) = self.fifo.timer.replace((at, timer)) {
            self.cancel(before);
        }
    }

    /// When something has to be done for a commit, and the outputs whose next frame from then on may show it.
    fn look_at(&self, due: &Due) -> (Time, Vec<OutputId>) {
        let outputs = self.shown_on(&root_of(&due.surface));
        let begin = outputs.iter().map(|output| self.frame_before(*output, due.at)).min();
        (begin.unwrap_or(due.at), outputs)
    }

    /// The moment after which the next frame of an output is the first one that is seen at a time or later.
    fn frame_before(&self, output: OutputId, at: Time) -> Time {
        let at = at.since_start();
        let Refresh::Fixed(period) = self.backend.refresh(output) else {
            // It shows a frame whenever there is one.
            return Time::from_start(at.saturating_sub(latch::MARGIN));
        };
        let at = at.saturating_sub(EARLY);
        let seen = self.fifo.seen.get(&output).map_or(Duration::ZERO, |seen| seen.since_start());
        let periods = at.saturating_sub(seen).as_nanos().div_ceil(period.as_nanos().max(1)).saturating_sub(1);
        if periods > KNOWN_AHEAD {
            // A frame before it tells where the refreshes are by then.
            return Time::from_start(at.saturating_sub(period * 2));
        }
        let wait = period.as_nanos().saturating_mul(periods);
        Time::from_start(seen.saturating_add(Duration::from_nanos(u64::try_from(wait).unwrap_or(u64::MAX))))
    }

    fn look_at_due(&mut self) {
        self.fifo.timer = None;
        let now = self.now();
        let mut outputs = BTreeSet::new();
        for due in &self.fifo.due {
            let (at, on) = self.look_at(due);
            if at <= now {
                outputs.extend(on);
            }
        }
        let hidden = |state: &Self, due: &Due| state.shown_on(&root_of(&due.surface)).is_empty();
        let past: Vec<_> = self.fifo.due.iter().map(|due| due.at <= now && hidden(self, due)).collect();
        let mut past = past.into_iter();
        let ready: Vec<_> = self.fifo.due.extract_if(.., |_| past.next() == Some(true)).collect();
        ready.iter().for_each(|due| due.barrier.signal());
        self.apply_all(ready.into_iter().map(|due| due.client));
        if outputs.is_empty() {
            self.look_when_due();
        }
        // The frame looks again when it is drawn.
        outputs.into_iter().for_each(|output| self.redraw(output));
    }

    /// The trees with these roots had their turn, so what waits for that in them goes on.
    pub(crate) fn end_turns<'a>(&mut self, roots: impl IntoIterator<Item = &'a WlSurface>) {
        let clients = roots.into_iter().filter(|root| end_turn(root)).filter_map(Resource::client);
        self.apply_all(clients.collect::<Vec<_>>().into_iter());
    }

    /// A surface is gone.
    pub(crate) fn forget_turns(&mut self, surface: &WlSurface) {
        self.fifo.hidden.remove(surface);
        // A parent's commit may wait for a time that this one set.
        self.release(|due| due.surface == *surface);
    }

    /// How long a game that is in no frame waits for its next callback.
    pub(crate) fn hidden_game_waits(&self, root: &WlSurface) -> Duration {
        let hidden = self.fifo.hidden.get(root).map_or(Duration::ZERO, |since| self.now() - *since);
        if hidden >= GAME_GOES_ON {
            return GAME_AT_REST;
        }
        match self.output_of(root).map(|output| self.backend.refresh(output)) {
            Some(Refresh::Fixed(period) | Refresh::Variable(period)) => period,
            _ => GAME_AT_REST,
        }
    }
}

/// Ends the turn of every surface of a tree, and says whether one had it.
fn end_turn(root: &WlSurface) -> bool {
    let mut had = false;
    with_surface_tree_upward(
        root,
        (),
        |_, _, ()| TraversalAction::DoChildren(()),
        |_, states, ()| {
            if has_turn(states)
                && let Some(barrier) = states.cached_state.get::<FifoBarrierCachedState>().current().barrier.take()
            {
                barrier.signal();
                had = true;
            }
        },
        |_, _, ()| true,
    );
    had
}

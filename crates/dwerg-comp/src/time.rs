use std::{collections::BTreeMap, rc::Rc, time::Duration};

use chrono::{DateTime, FixedOffset, Local};
use dwerg_anim::{Clock, Time, VirtualClock};
use smithay::{
    reexports::calloop::{
        LoopHandle, RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
    utils::Monotonic,
};

use crate::State;

/// Where the compositor's time comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockKind {
    /// `CLOCK_MONOTONIC`.
    #[default]
    Real,
    /// It stands still until the control socket moves it, so a test gets the same frame at 83 ms every time.
    Virtual,
}

/// `CLOCK_MONOTONIC`, which input events and `wp_presentation` use as well.
struct RealClock(smithay::utils::Clock<Monotonic>);

impl Clock for RealClock {
    fn now(&self) -> Time {
        Time::from_start(self.0.now().into())
    }
}

/// Something that was to happen later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(u64);

type Action = Box<dyn FnOnce(&mut State)>;

/// The clock, and everything that waits for it.
pub(crate) struct Timers {
    clock: Rc<dyn Clock>,
    /// Set when the clock is virtual, and then no source of the event loop waits.
    by_hand: Option<Rc<VirtualClock>>,
    /// What the clock on the wall showed at the start.
    began: DateTime<FixedOffset>,
    waiting: BTreeMap<(Time, TimerId), Action>,
    sources: BTreeMap<TimerId, RegistrationToken>,
    last: u64,
    handle: LoopHandle<'static, State>,
}

impl Timers {
    pub fn new(kind: ClockKind, handle: LoopHandle<'static, State>) -> Self {
        let by_hand = (kind == ClockKind::Virtual).then(|| Rc::new(VirtualClock::default()));
        let clock: Rc<dyn Clock> = match &by_hand {
            Some(clock) => clock.clone(),
            None => Rc::new(RealClock(smithay::utils::Clock::new())),
        };
        let began = Local::now().fixed_offset();
        Self { clock, by_hand, began, waiting: BTreeMap::new(), sources: BTreeMap::new(), last: 0, handle }
    }
}

/// Time. Every module takes it from here and sets its timers here, never on the event loop, so that all of them stand
/// still when a test's clock does.
impl State {
    /// The time now.
    pub fn now(&self) -> Time {
        self.timers.clock.now()
    }

    /// The clock on the wall, in the machine's zone. The user can set it, so nothing waits for a time of it alone.
    pub fn wall(&self) -> DateTime<FixedOffset> {
        match self.timers.by_hand {
            Some(_) => self.timers.began + self.now().since_start(),
            None => Local::now().fixed_offset(),
        }
    }

    /// Now, in the milliseconds of `wl_surface.frame` and `wl_keyboard`.
    pub fn milliseconds(&self) -> u32 {
        self.now().since_start().as_millis() as u32
    }

    /// Does something at a time, or on the next turn of the event loop when that is past.
    pub fn at(&mut self, when: Time, action: impl FnOnce(&mut Self) + 'static) -> TimerId {
        self.timers.last += 1;
        let id = TimerId(self.timers.last);
        self.timers.waiting.insert((when, id), Box::new(action));
        if self.timers.by_hand.is_none() {
            let wait = Timer::from_duration(when - self.now());
            let source = self.timers.handle.insert_source(wait, move |_, _, state| {
                state.timers.sources.remove(&id);
                state.fire((when, id));
                TimeoutAction::Drop
            });
            match source {
                Ok(token) => drop(self.timers.sources.insert(id, token)),
                Err(error) => tracing::error!(%error, "a timer could not be set"),
            }
        }
        id
    }

    /// Does something after a while.
    pub fn after(&mut self, wait: Duration, action: impl FnOnce(&mut Self) + 'static) -> TimerId {
        self.at(self.now() + wait, action)
    }

    /// Forgets a timer. One that is over is ignored.
    pub fn cancel(&mut self, id: TimerId) {
        let Some(key) = self.timers.waiting.keys().find(|(_, other)| *other == id).copied() else { return };
        self.timers.waiting.remove(&key);
        // One that is due may be in the turn of the event loop that runs now, which warns when its source is gone. It
        // finds nothing to do and drops itself.
        if key.0 > self.now()
            && let Some(token) = self.timers.sources.remove(&id)
        {
            self.timers.handle.remove(token);
        }
    }

    fn fire(&mut self, key: (Time, TimerId)) {
        if let Some(action) = self.timers.waiting.remove(&key) {
            action(self);
        }
    }

    /// Moves a virtual clock on to the next moment something is due at, by this much at most, and does all that is due then.
    /// Says how much is left. Clients are to answer before the clock goes on, or they would seem slower than they are. A
    /// real clock ignores it.
    #[cfg_attr(not(feature = "test-control"), allow(dead_code))]
    pub(crate) fn advance(&mut self, by: Duration) -> Duration {
        let Some(clock) = self.timers.by_hand.clone() else { return Duration::ZERO };
        let end = clock.now() + by;
        let next = |state: &Self| state.timers.waiting.keys().next().copied();
        let stop = next(self).map_or(end, |(when, _)| when.clamp(clock.now(), end));
        clock.advance_to(stop);
        while let Some(key) = next(self).filter(|(when, _)| *when <= stop) {
            self.fire(key);
        }
        end - stop
    }
}

//! The windows at a border that is pulled, whose pictures have to fit each other at every moment. Knows no clock: it is
//! told the time.

use std::{collections::BTreeMap, time::Duration};

use crate::{Point, WindowId};

/// Windows that resize together while a border is pulled ([`Desktop::pulled`](crate::Desktop::pulled) names them).
///
/// They get one place of the border and no other until all have answered, and then the newest. What is shown is the last
/// one that all have answered. One that takes longer than [`Together::LIMIT`] is waited for no longer, until it answers in
/// time once. No window ever has more than one size to answer.
#[derive(Clone, Debug)]
pub struct Together {
    windows: BTreeMap<WindowId, Member>,
    /// Where the pointer is.
    wanted: Point,
    /// What the windows were asked for last.
    asked: Point,
    shown: Point,
}

#[derive(Clone, Copy, Debug)]
struct Member {
    /// What it has a picture for.
    has: Point,
    /// What it was asked for and has not answered, and when.
    owes: Option<(Point, Duration)>,
    late: bool,
}

impl Together {
    /// How long the others wait for one.
    pub const LIMIT: Duration = Duration::from_millis(100);

    /// These windows, which have answered their sizes with the border at a place.
    pub fn new(windows: impl IntoIterator<Item = WindowId>, at: Point) -> Self {
        let member = Member { has: at, owes: None, late: false };
        let windows = windows.into_iter().map(|id| (id, member)).collect();
        Self { windows, wanted: at, asked: at, shown: at }
    }

    /// The pointer pulls the border to a place.
    pub fn pull(&mut self, to: Point) {
        self.wanted = to;
    }

    /// A window has a picture of the size it was asked for last. Says how long that took, or nothing when it was not asked.
    pub fn answered(&mut self, id: WindowId, now: Duration) -> Option<Duration> {
        let member = self.windows.get_mut(&id)?;
        let (what, since) = member.owes.take()?;
        let took = now.saturating_sub(since);
        (member.has, member.late) = (what, took > Self::LIMIT);
        Some(took)
    }

    /// A window is gone.
    pub fn remove(&mut self, id: WindowId) {
        self.windows.remove(&id);
    }

    /// What is to be done by now: the windows that get their size for a place of the border. To be called after each of the
    /// above, and at [`Together::due`].
    pub fn next(&mut self, now: Duration) -> Vec<(WindowId, Point)> {
        for member in self.windows.values_mut() {
            member.late |= member.owes.is_some_and(|(_, since)| now.saturating_sub(since) >= Self::LIMIT);
        }
        // Twice, for when nobody has to be waited for.
        for _ in 0..2 {
            if self.windows.values().all(|member| member.late || member.has == self.asked) {
                self.shown = self.asked;
                self.asked = self.wanted;
            }
        }
        let mut ask = Vec::new();
        for (id, member) in &mut self.windows {
            if member.owes.is_none() && member.has != self.asked {
                member.owes = Some((self.asked, now));
                ask.push((*id, self.asked));
            }
        }
        ask
    }

    /// When to call [`Together::next`] again if nothing else happens before.
    pub fn due(&self) -> Option<Duration> {
        let waits = self.windows.values().filter(|member| !member.late);
        waits.filter_map(|member| Some(member.owes?.1 + Self::LIMIT)).min()
    }

    /// The place of the border that is on the screen. A window with a picture for another one is stretched to it.
    pub fn shown(&self) -> Point {
        self.shown
    }

    /// The place of the border that the windows got their sizes for last.
    pub fn asked(&self) -> Point {
        self.asked
    }

    /// Whether a window is one of these and has not answered its size.
    pub fn owes(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|member| member.owes.is_some())
    }

    /// Whether a window has a picture for the place of the border that is on the screen.
    pub fn fits(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|member| member.has == self.shown)
    }

    /// Whether a window has a picture that the others are waited for with.
    pub fn is_early(&self, id: WindowId) -> bool {
        self.shown != self.asked && self.windows.get(&id).is_some_and(|member| member.has == self.asked)
    }

    /// Whether the newest place is on the screen, and every window has a picture for it or is waited for no longer. Then
    /// the pull can end.
    pub fn is_settled(&self, now: Duration) -> bool {
        let late = |member: &Member| {
            member.late || member.owes.is_some_and(|(_, since)| now.saturating_sub(since) >= Self::LIMIT)
        };
        let done = |member: &Member| member.has == self.wanted || late(member);
        self.shown == self.wanted && self.windows.values().all(done)
    }
}

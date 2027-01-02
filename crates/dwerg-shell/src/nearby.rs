//! AirDrop and Quick Share for the quick settings, and the lock that hides the computer from the devices near it.

use std::time::{SystemTime, UNIX_EPOCH};

use dwerg_services::{
    agents::Asker,
    bus,
    nearby::{self, Now, Order, Ordered, Orders, Protocol, Seen},
};
use dwerg_ui::gpui::{AppContext, Context, Entity, SharedString};

use crate::{model::Desktop, words};

/// What PolyDrop does, and what it is to do.
pub struct Nearby {
    now: Now,
    orders: Orders,
    /// Until there is somebody to ask about what comes.
    waits: Option<Ordered>,
}

/// How one of the two does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The user has switched it off, or the computer cannot do it.
    Off,
    Missing,
    Hidden,
    Starting,
    /// For so many more minutes.
    Visible(u32),
}

impl State {
    fn is_seen(self) -> bool {
        matches!(self, Self::Starting | Self::Visible(_))
    }

    /// The same for the user.
    pub fn says(self) -> SharedString {
        match self {
            Self::Off => words::LIGHTS[0].into(),
            Self::Missing => words::UNAVAILABLE.into(),
            Self::Hidden => words::HIDDEN.into(),
            Self::Starting => words::STARTING.into(),
            Self::Visible(minutes) => words::visible(minutes),
        }
    }
}

/// One of them, with what went wrong when the computer was to be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub protocol: Protocol,
    pub state: State,
    pub trouble: Option<String>,
}

/// What the quick settings show. Without sides PolyDrop does not run yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sides(pub Vec<Side>);

impl Sides {
    /// What the tile says: the start before a time, and the longest of two.
    pub fn sum(&self) -> State {
        let states = || self.0.iter().map(|side| side.state);
        if states().any(|state| state == State::Starting) {
            return State::Starting;
        }
        states()
            .filter(|state| state.is_seen())
            .max_by_key(|state| match state {
                State::Visible(minutes) => *minutes,
                _ => 0,
            })
            .unwrap_or(State::Hidden)
    }

    /// What a press on the tile does, or nothing where there is only something to read.
    pub fn turned(&self) -> Option<Order> {
        if self.sum().is_seen() {
            return Some(Order::Hide(None));
        }
        let can = self.0.is_empty() || self.0.iter().any(|side| side.state == State::Hidden);
        can.then_some(Order::Show(None))
    }

    /// The same of one of them. Nothing where that is for the settings.
    pub fn turned_one(&self, protocol: Protocol) -> Option<Order> {
        let side = self.0.iter().find(|side| side.protocol == protocol)?;
        match side.state {
            State::Off | State::Missing => None,
            State::Hidden => Some(Order::Show(Some(protocol))),
            State::Starting | State::Visible(_) => Some(Order::Hide(Some(protocol))),
        }
    }
}

fn sides(now: &Now, time: u64) -> Option<Sides> {
    let sharing = match now {
        Now::Absent | Now::Unsupported => return None,
        Now::Rests => return Some(Sides::default()),
        Now::Runs(sharing) => sharing,
    };
    let sides = Protocol::ALL.map(|protocol| {
        let side = sharing.of(protocol);
        let state = match side.seen {
            Seen::Starting => State::Starting,
            Seen::Until(until) if until > time => {
                State::Visible((until - time).div_ceil(60).try_into().unwrap_or(u32::MAX))
            }
            _ if side.lacks.is_some() => State::Missing,
            _ if !side.is_on => State::Off,
            _ => State::Hidden,
        };
        Side { protocol, state, trouble: side.trouble.clone() }
    });
    Some(Sides(sides.into()))
}

impl Nearby {
    /// Without any. It follows the lock from the start, and the session's PolyDrop from [`Self::start`].
    pub fn new(desktop: &Entity<Desktop>, cx: &mut Context<Self>) -> Self {
        let (orders, waits) = nearby::orders();
        orders.locks(desktop.read(cx).locked);
        cx.observe(desktop, |this: &mut Self, desktop, cx| this.orders.locks(desktop.read(cx).locked)).detach();
        Self { now: Now::Absent, orders, waits: Some(waits) }
    }

    /// Follows the session's, which asks the user with this.
    pub fn start(&mut self, asker: Asker, cx: &mut Context<Self>) {
        let Some(orders) = self.waits.take() else { return };
        let (tells, told) = async_channel::unbounded();
        cx.background_spawn(async move {
            let follows = async {
                let session = bus::session().await?;
                // Without the machine's bus nobody says when it goes to sleep, and the rest works.
                let system = bus::system().await.ok();
                nearby::follow(&session, system.as_ref(), &asker, orders, tells).await
            };
            if let Err(error) = follows.await {
                tracing::warn!("nobody follows PolyDrop: {}", bus::name_of(&error));
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(now) = told.recv().await {
                if this.update(cx, |this, cx| this.hear(now, cx)).is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.hear(Now::Absent, cx)).ok();
        })
        .detach();
    }

    /// Takes in how it does now.
    pub fn hear(&mut self, now: Now, cx: &mut Context<Self>) {
        if self.now != now {
            self.now = now;
            cx.notify();
        }
    }

    pub(crate) fn order(&self, order: Order) {
        self.orders.give(order, &self.now);
    }

    pub(crate) fn sides(&self) -> Option<Sides> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        sides(&self.now, time)
    }
}

#[cfg(test)]
mod tests {
    use dwerg_services::nearby::{Sharing, Side as Told};

    use super::*;

    fn told(seen: [Seen; 2]) -> Now {
        let side = |seen| Told { is_on: true, seen, ..Told::default() };
        Now::Runs(Box::new(Sharing { airdrop: side(seen[0]), quick_share: side(seen[1]), ..Sharing::default() }))
    }

    #[test]
    fn the_tile_says_the_start_first_and_then_how_long_the_computer_is_seen() {
        let sum = |seen| sides(&told(seen), 1000).unwrap().sum();
        assert_eq!(sum([Seen::Hidden, Seen::Hidden]), State::Hidden);
        assert_eq!(sum([Seen::Starting, Seen::Until(1600)]), State::Starting);
        assert_eq!(sum([Seen::Until(1061), Seen::Until(1480)]), State::Visible(8));
        assert_eq!(sum([Seen::Until(1001), Seen::Hidden]), State::Visible(1));
        // PolyDrop says the end of it a moment later.
        assert_eq!(sum([Seen::Until(1000), Seen::Hidden]), State::Hidden);
    }

    #[test]
    fn a_press_shows_the_computer_or_hides_it_where_either_can_be() {
        let turned = |now: &Now| sides(now, 1000).unwrap().turned();
        assert_eq!(turned(&Now::Rests), Some(Order::Show(None)));
        assert_eq!(turned(&told([Seen::Hidden; 2])), Some(Order::Show(None)));
        assert_eq!(turned(&told([Seen::Hidden, Seen::Starting])), Some(Order::Hide(None)));
        let off = Now::Runs(Box::new(Sharing {
            airdrop: Told { is_on: true, lacks: Some("No Wi-Fi card.".into()), ..Told::default() },
            ..Sharing::default()
        }));
        assert_eq!(turned(&off), None);
        let sides = sides(&off, 1000).unwrap();
        assert_eq!(sides.0.iter().map(|side| side.state).collect::<Vec<_>>(), [State::Missing, State::Off]);
        assert_eq!(Protocol::ALL.map(|one| sides.turned_one(one)), [None, None]);
    }

    #[test]
    fn without_polydrop_or_with_one_that_is_not_known_there_is_nothing() {
        assert_eq!([Now::Absent, Now::Unsupported].map(|now| sides(&now, 1000)), [None, None]);
    }
}

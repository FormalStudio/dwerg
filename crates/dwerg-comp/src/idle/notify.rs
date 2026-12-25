//! `ext-idle-notify-v1`: a program hears that nobody was there for as long as it says, and that somebody is again.
//!
//! Input comes a thousand times a second and there can be many who listen, so a touch only looks at those that were told.
//! The others are found by one timer, that of the shortest wait.

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use smithay::{
    reexports::{
        wayland_protocols::ext::idle_notify::v1::server::{
            ext_idle_notification_v1::{self, ExtIdleNotificationV1},
            ext_idle_notifier_v1::{self, ExtIdleNotifierV1},
        },
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, backend::ClientId},
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{State, TimerId};

/// The second has the wait for the hands alone.
pub(super) const VERSION: u32 = 2;

/// How many a client can have.
const MOST: usize = 256;

/// The shortest wait. With none at all each move of the pointer would be the end of one.
const LEAST: Duration = Duration::from_millis(100);

/// Those that wait and those that were told, by how long and which.
#[derive(Default)]
struct Listeners {
    waiting: BTreeMap<(Duration, u64), ExtIdleNotificationV1>,
    told: BTreeMap<(Duration, u64), ExtIdleNotificationV1>,
    /// From when on they count.
    since: Time,
}

#[derive(Default)]
pub(super) struct Notify {
    /// Those that hear nothing while something holds the displays, and those that listen for the hands alone.
    held: Listeners,
    hands: Listeners,
    is_held: bool,
    last: u64,
    timer: Option<TimerId>,
}

/// Which list a notification is in, and under what.
pub(crate) struct Listener {
    hands: bool,
    key: (Duration, u64),
}

impl Listeners {
    fn resume(&mut self, now: Time) {
        self.since = now;
        while let Some((key, listener)) = self.told.pop_first() {
            listener.resumed();
            self.waiting.insert(key, listener);
        }
    }

    /// Tells all that have waited for long enough, and says when the next one has.
    fn tell(&mut self, now: Time) -> Option<Time> {
        loop {
            let first = self.waiting.first_entry()?;
            let at = self.since + first.key().0;
            if at > now {
                return Some(at);
            }
            let (key, listener) = first.remove_entry();
            listener.idled();
            self.told.insert(key, listener);
        }
    }
}

impl State {
    pub(super) fn tell_activity(&mut self) {
        let now = self.now();
        let notify = &mut self.idle.notify;
        notify.hands.resume(now);
        notify.held.resume(now);
        if notify.timer.is_none() {
            self.look_at_listeners();
        }
    }

    /// Something holds the displays, or nothing does any more.
    pub(super) fn set_notify_held(&mut self, held: bool) {
        let now = self.now();
        let notify = &mut self.idle.notify;
        if std::mem::replace(&mut notify.is_held, held) != held {
            notify.held.resume(now);
            self.look_at_listeners();
        }
    }

    fn look_at_listeners(&mut self) {
        let now = self.now();
        let notify = &mut self.idle.notify;
        let held = if notify.is_held { None } else { notify.held.tell(now) };
        let next = [held, notify.hands.tell(now)].into_iter().flatten().min();
        if let Some(timer) = notify.timer.take() {
            self.cancel(timer);
        }
        let look = |state: &mut Self| {
            state.idle.notify.timer = None;
            state.look_at_listeners();
        };
        self.idle.notify.timer = next.map(|next| self.at(next, look));
    }
}

impl GlobalDispatch2<ExtIdleNotifierV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtIdleNotifierV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Global);
    }
}

pub(super) struct Global;

impl Dispatch2<ExtIdleNotifierV1, State> for Global {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        notifier: &ExtIdleNotifierV1,
        request: ext_idle_notifier_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let (id, timeout, hands) = match request {
            ext_idle_notifier_v1::Request::GetIdleNotification { id, timeout, .. } => (id, timeout, false),
            ext_idle_notifier_v1::Request::GetInputIdleNotification { id, timeout, .. } => (id, timeout, true),
            _ => return,
        };
        let notify = &mut state.idle.notify;
        notify.last += 1;
        let key = (Duration::from_millis(timeout.into()).max(LEAST), notify.last);
        let listener = init.init(id, Listener { hands, key });
        let all = [&notify.held, &notify.hands].into_iter().flat_map(|it| it.waiting.values().chain(it.told.values()));
        if all.filter(|other| other.client().as_ref() == Some(client)).count() >= MOST {
            // The protocol has no error for it.
            return notifier.post_error(0u32, format!("over {MOST} notifications"));
        }
        let list = if hands { &mut notify.hands } else { &mut notify.held };
        list.waiting.insert(key, listener);
        state.look_at_listeners();
    }
}

impl Dispatch2<ExtIdleNotificationV1, State> for Listener {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &ExtIdleNotificationV1,
        _: ext_idle_notification_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }

    fn destroyed(&self, state: &mut State, _: ClientId, _: &ExtIdleNotificationV1) {
        let notify = &mut state.idle.notify;
        let list = if self.hands { &mut notify.hands } else { &mut notify.held };
        list.waiting.remove(&self.key);
        list.told.remove(&self.key);
    }
}

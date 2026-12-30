//! Notifications that the services of this process show the user, over the bus like those of any app: the shell shows them,
//! or whatever else the user has for that.

use std::collections::{HashMap, VecDeque};

use zbus::{Connection, MatchRule, Message, message::Type, zvariant::Value};

use crate::bus::{self, Heard, Inbox, hear};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// A notification.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Notification<'a> {
    /// The number of the one that it takes the place of, or 0.
    pub replaces: u32,
    pub icon: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// A key and a label each.
    pub buttons: &'a [[&'a str; 2]],
    /// Whether it is still there after a button of it was pressed.
    pub stays: bool,
    /// How much of something is done, out of 100. One that has it changes often, so it is shown without a banner.
    pub progress: Option<u8>,
    /// The app that a click opens, by the name of its desktop file.
    pub app: Option<&'a str>,
}

/// Shows one and returns its number, or 0 when nobody shows any.
pub(crate) async fn show(user: &Connection, what: Notification<'_>) -> u32 {
    let Notification { replaces, icon, title, body, buttons, stays, progress, app } = what;
    let mut hints = HashMap::<&str, Value<'_>>::new();
    if let Some(progress) = progress {
        hints.insert("value", i32::from(progress).into());
        hints.insert("urgency", 0_u8.into());
        hints.insert("suppress-sound", true.into());
    }
    if let Some(app) = app {
        hints.insert("desktop-entry", app.into());
    }
    if stays || progress.is_some() {
        hints.insert("resident", true.into());
    }
    let what = &("Dwerg", replaces, icon, title, body, buttons.concat(), hints, -1);
    let said = user.call_method(Some(NAME), PATH, Some(NAME), "Notify", what).await;
    said.and_then(|said| said.body().deserialize()).unwrap_or_else(|error| {
        tracing::warn!("the user is not told of something: {}", bus::name_of(&error));
        0
    })
}

/// Takes one away. The user may have done it.
pub(crate) async fn close(user: &Connection, notice: u32) {
    if notice != 0 {
        user.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &notice).await.ok();
    }
}

/// A button that the user has pressed.
#[derive(Debug)]
pub(crate) struct Press {
    pub notice: u32,
    pub action: String,
    /// What lets an app come to the front.
    pub token: String,
}

/// Presses that wait. Whoever has them reads them between two answers, and a user presses one at a time.
const MAX_WAITING: usize = 256;
const MAX_ACTION: usize = 255;
const MAX_TOKEN: usize = 1024;

enum Said {
    Pressed(Press),
    Closed(u32),
}

/// What a press comes with, the press and the end of the notification, in one order: the end follows the press at once.
#[derive(Default)]
struct Waiting {
    said: VecDeque<Said>,
    /// The notification that it is for, and what lets an app come to the front.
    token: Option<(u32, String)>,
    /// Whether anybody wants to know of the ends.
    has_ends: bool,
    /// The only notification that matters, once that has its number.
    only: Option<u32>,
    /// There was no room for something.
    is_missed: bool,
}

impl Inbox for Waiting {
    fn put(&mut self, message: &Message) {
        let (header, body) = (message.header(), message.body());
        let read =
            || body.deserialize::<(u32, String)>().ok().filter(|(id, _)| self.only.is_none_or(|only| only == *id));
        let said = match header.member().map(|member| member.as_str()) {
            Some("ActivationToken") => {
                self.token = read().filter(|(_, token)| token.len() <= MAX_TOKEN);
                return;
            }
            Some("ActionInvoked") => {
                let Some((notice, action)) = read().filter(|(_, action)| action.len() <= MAX_ACTION) else { return };
                let token = self.token.take_if(|(of, _)| *of == notice).map(|(_, token)| token).unwrap_or_default();
                Said::Pressed(Press { notice, action, token })
            }
            Some("NotificationClosed") if self.has_ends => {
                let Ok((id, _)) = body.deserialize::<(u32, u32)>() else { return };
                if self.only.is_some_and(|only| only != id) {
                    return;
                }
                Said::Closed(id)
            }
            _ => return,
        };
        if self.said.len() == MAX_WAITING {
            // Any app can end as many of its own as it likes, and only the user presses.
            let end = self.said.iter().position(|said| matches!(said, Said::Closed(_)));
            self.said.remove(end.unwrap_or(0));
            self.is_missed = true;
        }
        self.said.push_back(said);
    }
}

/// What the user has done with a notification.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// A button of it, and what lets an app come to the front.
    Pressed(String),
    /// It is gone.
    Closed,
    /// More came than there was room for, so it can be gone.
    Unknown,
}

/// The buttons that are pressed, of every notification there is.
pub(crate) struct Presses(Heard<Waiting>);

impl Presses {
    pub(crate) async fn new(user: &Connection) -> zbus::Result<Self> {
        Self::hear(user, false).await
    }

    /// With the ends of notifications, for [`Self::outcome`].
    pub(crate) async fn with_ends(user: &Connection) -> zbus::Result<Self> {
        Self::hear(user, true).await
    }

    async fn hear(user: &Connection, has_ends: bool) -> zbus::Result<Self> {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.interface(NAME)?.build();
        Ok(Self(hear(user, [rule], Waiting { has_ends, ..Waiting::default() }).await?))
    }

    /// The next one, or nothing once the bus has gone. It loses none when it is dropped before that.
    pub(crate) async fn next(&mut self) -> Option<Press> {
        let next = |waiting: &mut Waiting| {
            if std::mem::take(&mut waiting.is_missed) {
                tracing::warn!("more buttons of notifications were pressed than could be followed");
            }
            while let Some(said) = waiting.said.pop_front() {
                if let Said::Pressed(press) = said {
                    return Some(press);
                }
            }
            None
        };
        self.0.next_of(next).await
    }

    /// What comes first of a notification: a press or its end. From here on nothing else is heard.
    pub(crate) async fn outcome(mut self, notice: u32) -> Option<Outcome> {
        self.0.with(|waiting| {
            waiting.only = Some(notice);
            waiting.said.retain(|said| match said {
                Said::Pressed(press) => press.notice == notice,
                Said::Closed(id) => *id == notice,
            });
        });
        let first = |waiting: &mut Waiting| match waiting.said.pop_front() {
            Some(Said::Pressed(press)) => Some(Outcome::Pressed(press.token)),
            Some(Said::Closed(_)) => Some(Outcome::Closed),
            None => waiting.is_missed.then_some(Outcome::Unknown),
        };
        self.0.next_of(first).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;
    use crate::bus::tests::{answer, ask, flooded, signal};

    #[test]
    fn many_presses_hold_up_no_answer() {
        let answers = |call: &Message| answer(call, &7_u32);
        flooded(NAME, [PATH, NAME, "ActionInvoked"], &(7_u32, "open"), answers, async |user| {
            let mut presses = Presses::new(user).await.unwrap();
            assert_eq!(show(user, Notification::default()).await, 7);
            for _ in 0..200 {
                assert_eq!(presses.next().await.unwrap().notice, 7);
            }
        });
    }

    #[test]
    fn many_ends_hold_up_no_answer() {
        let answers = |call: &Message| answer(call, &7_u32);
        flooded(NAME, [PATH, NAME, "NotificationClosed"], &(7_u32, 2_u32), answers, async |user| {
            let presses = Presses::with_ends(user).await.unwrap();
            ask(user, NAME).await;
            assert_eq!(presses.outcome(7).await, Some(Outcome::Closed));
        });
    }

    fn said(member: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> Message {
        signal(":1.1", [PATH, NAME, member], body)
    }

    #[test]
    fn the_ends_of_others_take_no_press_away() {
        let mut waiting = Waiting { has_ends: true, ..Waiting::default() };
        waiting.put(&said("ActivationToken", &(7_u32, "token")));
        waiting.put(&said("ActionInvoked", &(7_u32, "show")));
        for id in 100..5000_u32 {
            waiting.put(&said("NotificationClosed", &(id, 2_u32)));
            waiting.put(&said("ActionInvoked", &(id, &*"x".repeat(MAX_ACTION + 1))));
        }
        assert_eq!(waiting.said.len(), MAX_WAITING);
        assert!(waiting.is_missed);
        assert!(matches!(&waiting.said[0], Said::Pressed(press) if press.notice == 7 && press.token == "token"));
    }

    #[test]
    fn a_token_is_only_for_its_own_notification() {
        let mut waiting = Waiting::default();
        waiting.put(&said("ActivationToken", &(7_u32, "token")));
        waiting.put(&said("ActionInvoked", &(8_u32, "show")));
        waiting.put(&said("NotificationClosed", &(8_u32, 2_u32)));
        assert!(matches!(&waiting.said[0], Said::Pressed(press) if press.token.is_empty()));
        assert_eq!(waiting.said.len(), 1, "nobody asked for the ends");
    }
}

//! Notifications that the services of this process show the user, over the bus like those of any app: the shell shows them,
//! or whatever else the user has for that.

use std::{
    collections::{HashMap, VecDeque},
    num::NonZeroU32,
};

use futures_lite::future;
use zbus::{
    Connection, MatchRule, Message,
    message::Type,
    zvariant::{DynamicType, Value},
};

use crate::bus::{self, Heard, Inbox, PATIENCE, hear, owner, owners};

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

/// The arguments of `Notify`.
fn arguments(what: Notification<'_>) -> impl serde::Serialize + DynamicType {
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
    ("Dwerg", replaces, icon, title, body, buttons.concat(), hints, -1)
}

fn is_not_told(error: &zbus::Error) {
    tracing::warn!("the user is not told of something: {}", bus::name_of(error));
}

/// Shows one and returns its number, or 0 when nobody shows any.
pub(crate) async fn show(user: &Connection, what: Notification<'_>) -> u32 {
    let said = user.call_method(Some(NAME), PATH, Some(NAME), "Notify", &arguments(what)).await;
    said.and_then(|said| said.body().deserialize()).unwrap_or_else(|error| {
        is_not_told(&error);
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

/// Whoever shows the notifications. Any program can send a signal to one connection alone, which no rule keeps out, so what
/// is pressed counts only from here.
#[derive(Default)]
struct Shower(Option<String>);

impl Shower {
    /// Takes in who it is now, when this says that.
    fn changes(&mut self, message: &Message) -> bool {
        let new = owner(message).filter(|(name, _)| name == NAME).map(|(_, new)| new);
        let is_new = new.is_some();
        self.0 = new.or(self.0.take());
        is_new
    }

    fn has_sent(&self, message: &Message) -> bool {
        message.header().sender().is_some_and(|sender| Some(sender.as_str()) == self.0.as_deref())
    }
}

/// An inbox for what the user does with notifications.
trait OfUser: Inbox {
    fn shower(&mut self) -> &mut Shower;
}

/// Hears what the user does with notifications, and what `more` brings.
async fn hear_user<I: OfUser>(user: &Connection, more: Vec<MatchRule<'static>>, inbox: I) -> zbus::Result<Heard<I>> {
    let mut rules = more;
    let says = MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.interface(NAME)?.build();
    rules.extend([owners(NAME)?, says]);
    let heard = hear(user, rules, inbox).await?;
    let now = zbus::fdo::DBusProxy::new(user).await?.get_name_owner(NAME.try_into()?).await;
    // A change that was heard is at least as new.
    heard.with(|inbox| {
        inbox.shower().0.get_or_insert_with(|| now.map(|name| name.to_string()).unwrap_or_default());
    });
    Ok(heard)
}

/// Presses that wait, each of another button. Whoever has them reads them between two answers, and only the user presses.
const MAX_WAITING: usize = 256;
const MAX_ACTION: usize = 255;
const MAX_TOKEN: usize = 1024;

/// The last token that was given, with the notification that it is of. It comes right before the press.
#[derive(Default)]
struct Token(Option<(u32, String)>);

impl Token {
    fn put(&mut self, message: &Message) {
        self.0 = message.body().deserialize().ok().filter(|(_, token): &(_, String)| token.len() <= MAX_TOKEN);
    }

    fn take(&mut self, notice: u32) -> String {
        self.0.take_if(|(of, _)| *of == notice).map(|(_, token)| token).unwrap_or_default()
    }
}

/// The buttons that were pressed.
#[derive(Default)]
struct Waiting {
    shower: Shower,
    token: Token,
    pressed: VecDeque<Press>,
    /// There was no room for one.
    is_missed: bool,
}

impl OfUser for Waiting {
    fn shower(&mut self) -> &mut Shower {
        &mut self.shower
    }
}

impl Inbox for Waiting {
    fn put(&mut self, message: &Message) {
        if self.shower.changes(message) || !self.shower.has_sent(message) {
            return;
        }
        match message.header().member().map(|member| member.as_str()) {
            Some("ActivationToken") => self.token.put(message),
            Some("ActionInvoked") => {
                let Ok((notice, action)) = message.body().deserialize::<(u32, String)>() else { return };
                // Those of this process are shorter.
                if action.len() > MAX_ACTION {
                    return;
                }
                let token = self.token.take(notice);
                // One that is pressed again before anybody has looked is pressed.
                if let Some(press) = self.pressed.iter_mut().find(|it| it.notice == notice && it.action == action) {
                    press.token = token;
                    return;
                }
                if self.pressed.len() == MAX_WAITING {
                    self.pressed.pop_front();
                    self.is_missed = true;
                }
                self.pressed.push_back(Press { notice, action, token });
            }
            _ => {}
        }
    }
}

/// The buttons that are pressed, of every notification there is.
pub(crate) struct Presses(Heard<Waiting>);

impl Presses {
    pub(crate) async fn new(user: &Connection) -> zbus::Result<Self> {
        hear_user(user, Vec::new(), Waiting::default()).await.map(Self)
    }

    /// The next one, or nothing once the bus has gone. It loses none when it is dropped before that.
    pub(crate) async fn next(&mut self) -> Option<Press> {
        let next = |waiting: &mut Waiting| {
            if std::mem::take(&mut waiting.is_missed) {
                tracing::warn!("more buttons of notifications were pressed than could be followed");
            }
            waiting.pressed.pop_front()
        };
        self.0.next_of(next).await
    }
}

/// What the user has done with a notification.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// A button of it, and what lets an app come to the front.
    Pressed(String),
    /// It is gone.
    Closed,
}

/// What is said of notifications while the number of the one that matters is not known yet.
const MAX_EARLY: usize = 4096;
/// How often one is shown again because more was said before its number than there is room for.
const SHOWN: usize = 3;

/// What happens to one notification, from before it has its number. The answer that brings the number has its place among
/// the signals, so what comes after it is known to be of that one or of another.
#[derive(Default)]
struct Asked {
    shower: Shower,
    token: Token,
    keys: Vec<String>,
    /// The call that is not answered yet.
    call: Option<NonZeroU32>,
    /// The one that it takes the place of, whose end is not its own.
    replaces: u32,
    pressed: VecDeque<(u32, String)>,
    closed: VecDeque<u32>,
    is_missed: bool,
    answer: Option<Message>,
    notice: Option<u32>,
    outcome: Option<Outcome>,
}

/// Keeps the last, and says whether one had to go for it.
fn keep<T>(all: &mut VecDeque<T>, one: T) -> bool {
    let is_full = all.len() == MAX_EARLY;
    if is_full {
        all.pop_front();
    }
    all.push_back(one);
    is_full
}

impl Asked {
    /// Whether to show it with this call: for the first time, or again when it can have ended unheard.
    fn asks(&mut self, call: NonZeroU32, replaces: u32) -> bool {
        let is_needed = self.outcome.is_none() && (self.notice.is_none() || self.is_missed);
        if is_needed {
            (self.call, self.replaces, self.notice, self.is_missed) = (Some(call), replaces, None, false);
        }
        is_needed
    }

    fn has_number(&mut self, notice: u32) {
        let pressed = std::mem::take(&mut self.pressed).into_iter().find(|(of, _)| *of == notice);
        let is_closed = std::mem::take(&mut self.closed).contains(&notice);
        self.notice = Some(notice);
        self.outcome = pressed.map(|(_, token)| Outcome::Pressed(token)).or(is_closed.then_some(Outcome::Closed));
    }
}

impl OfUser for Asked {
    fn shower(&mut self) -> &mut Shower {
        &mut self.shower
    }
}

impl Inbox for Asked {
    fn put(&mut self, message: &Message) {
        if self.shower.changes(message) {
            // It went with whoever showed it.
            if self.notice.is_some() {
                self.outcome.get_or_insert(Outcome::Closed);
            }
            return;
        }
        let (header, body) = (message.header(), message.body());
        if message.message_type() != Type::Signal {
            if self.call.is_some() && header.reply_serial() == self.call {
                self.call = None;
                if let Ok(notice) = body.deserialize()
                    && message.message_type() == Type::MethodReturn
                {
                    self.has_number(notice);
                }
                self.answer = Some(message.clone());
            }
            return;
        }
        if !self.shower.has_sent(message) {
            return;
        }
        match header.member().map(|member| member.as_str()) {
            Some("ActivationToken") => self.token.put(message),
            Some("ActionInvoked") => {
                let Ok((of, key)) = body.deserialize::<(u32, String)>() else { return };
                if !self.keys.contains(&key) {
                    return;
                }
                let token = self.token.take(of);
                match self.notice {
                    None => self.is_missed |= keep(&mut self.pressed, (of, token)),
                    Some(notice) if notice == of => _ = self.outcome.get_or_insert(Outcome::Pressed(token)),
                    Some(_) => {}
                }
            }
            Some("NotificationClosed") => {
                let Ok((of, _)) = body.deserialize::<(u32, u32)>() else { return };
                match self.notice {
                    None if of != self.replaces => self.is_missed |= keep(&mut self.closed, of),
                    Some(notice) if notice == of => _ = self.outcome.get_or_insert(Outcome::Closed),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// A notification that is shown for what the user does with it.
pub(crate) struct Offer(Heard<Asked>);

impl Offer {
    /// Shows it, or says in the log why nobody does.
    pub(crate) async fn new(user: &Connection, what: Notification<'_>) -> Option<Self> {
        Self::shown(user, what).await.inspect_err(is_not_told).ok()
    }

    async fn shown(user: &Connection, what: Notification<'_>) -> zbus::Result<Self> {
        let answers = [Type::MethodReturn, Type::Error].map(|kind| MatchRule::builder().msg_type(kind).build());
        let keys = what.buttons.iter().map(|[key, _]| (*key).to_owned()).collect();
        let inbox = Asked { keys, ..Asked::default() };
        let mut heard = hear_user(user, answers.into(), inbox).await?;
        let mut replaces = what.replaces;
        for _ in 0..SHOWN {
            let call = Message::method_call(PATH, "Notify")?.destination(NAME)?.interface(NAME)?;
            let call = call.build(&arguments(Notification { replaces, ..what }))?;
            if !heard.with(|asked| asked.asks(call.primary_header().serial_num(), replaces)) {
                return Ok(Self(heard));
            }
            user.send(&call).await?;
            let late = async {
                async_io::Timer::after(PATIENCE).await;
                None
            };
            let answer = future::or(heard.next_of(|asked| asked.answer.take()), late).await;
            let answer = answer.ok_or_else(|| zbus::Error::Failure("nobody answers".into()))?;
            if answer.message_type() == Type::Error {
                return Err(answer.into());
            }
            replaces = answer.body().deserialize()?;
        }
        if heard.with(|asked| asked.is_missed) {
            tracing::warn!("too much is said of notifications to know whether one is still there");
        }
        Ok(Self(heard))
    }

    /// What comes first: a press or its end. Nothing once the bus has gone.
    pub(crate) async fn outcome(mut self) -> Option<Outcome> {
        self.0.next_of(|asked| asked.outcome.take()).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::{cell::Cell, time::Duration};

    use futures_lite::StreamExt;
    use zbus::{MessageStream, connection::Builder};

    use super::*;
    use crate::bus::tests::{answer, flooded, owned, private, signal};

    #[test]
    fn many_presses_hold_up_no_answer() {
        let answers = |call: &Message| answer(call, &7_u32);
        flooded(NAME, [PATH, NAME, "ActionInvoked"], &(7_u32, "open"), answers, async |user| {
            let mut presses = Presses::new(user).await.unwrap();
            assert_eq!(show(user, Notification::default()).await, 7);
            assert_eq!(presses.next().await.unwrap().notice, 7);
        });
    }

    fn said(member: &str, body: &(impl serde::Serialize + DynamicType)) -> Message {
        signal(":1.1", [PATH, NAME, member], body)
    }

    fn waiting() -> Waiting {
        let mut waiting = Waiting::default();
        waiting.put(&owned(NAME, ":1.1"));
        waiting
    }

    #[test]
    fn nothing_but_another_press_takes_one_away() {
        let mut waiting = waiting();
        waiting.put(&said("ActivationToken", &(7_u32, "token")));
        waiting.put(&said("ActionInvoked", &(7_u32, "show")));
        for id in 100..5000_u32 {
            waiting.put(&said("NotificationClosed", &(id, 2_u32)));
            waiting.put(&said("ActionInvoked", &(id, &*"x".repeat(MAX_ACTION + 1))));
            waiting.put(&said("ActionInvoked", &(8_u32, "again")));
        }
        assert_eq!(waiting.pressed.len(), 2);
        assert!(!waiting.is_missed);
        assert!(waiting.pressed[0].notice == 7 && waiting.pressed[0].token == "token");
    }

    #[test]
    fn a_token_is_only_for_its_own_notification() {
        let mut waiting = waiting();
        waiting.put(&said("ActivationToken", &(7_u32, "token")));
        waiting.put(&said("ActionInvoked", &(8_u32, "show")));
        waiting.put(&said("ActivationToken", &(9_u32, &*"x".repeat(MAX_TOKEN + 1))));
        waiting.put(&said("ActionInvoked", &(9_u32, "show")));
        let tokens: Vec<_> = waiting.pressed.iter().map(|press| (press.notice, &*press.token)).collect();
        assert_eq!(tokens, [(8, ""), (9, "")]);
    }

    #[test]
    fn only_who_shows_notifications_can_say_that_one_is_pressed() {
        let mut waiting = waiting();
        waiting.put(&signal(":1.9", [PATH, NAME, "ActionInvoked"], &(7_u32, "show")));
        waiting.put(&signal(":1.9", ["/org/freedesktop/DBus", NAME, "NameOwnerChanged"], &(NAME, "", ":1.9")));
        waiting.put(&signal(":1.9", [PATH, NAME, "ActionInvoked"], &(7_u32, "show")));
        assert!(waiting.pressed.is_empty());
    }

    /// What is said of a notification, by its number.
    type Says = (&'static str, u32);

    const CLOSED: &str = "NotificationClosed";
    const PRESSED: &str = "ActionInvoked";

    fn ends(ids: std::ops::Range<u32>) -> impl Iterator<Item = Says> {
        ids.map(|id| (CLOSED, id))
    }

    /// What becomes of an offer that has the number 7, and how often it was shown. `early` is said before the first answer,
    /// and `late` right after the last.
    fn offered(replaces: u32, early: &[Says], late: &[Says]) -> (Option<Outcome>, usize) {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (shell, user) = (connect().await, connect().await);
            shell.request_name(NAME).await.unwrap();
            let mut calls = MessageStream::from(&shell);
            let says = async |all: &[Says]| {
                for (member, id) in all {
                    let said = match *member {
                        CLOSED => shell.emit_signal(None::<()>, PATH, NAME, CLOSED, &(*id, 2_u32)).await,
                        _ => shell.emit_signal(None::<()>, PATH, NAME, *member, &(*id, "show")).await,
                    };
                    said.unwrap();
                }
            };
            let shown = Cell::new(0);
            let serves = async {
                while let Some(Ok(call)) = calls.next().await {
                    if call.message_type() == Type::MethodCall {
                        if shown.replace(shown.get() + 1) == 0 {
                            says(early).await;
                        }
                        shell.send(&answer(&call, &7_u32)).await.unwrap();
                        says(late).await;
                    }
                }
                panic!("the bus is gone");
            };
            let asks = async {
                let what = Notification { replaces, buttons: &[["show", "Show"]], ..Notification::default() };
                let offer = Offer::new(&user, what).await.unwrap();
                let quiet = async {
                    async_io::Timer::after(Duration::from_millis(300)).await;
                    None
                };
                future::or(offer.outcome(), quiet).await
            };
            let outcome = future::or(asks, serves).await;
            (outcome, shown.get())
        })
    }

    #[test]
    fn what_is_said_of_others_ends_no_offer() {
        let others: Vec<_> = ends(100..1100).chain([(PRESSED, 99)]).collect();
        assert_eq!(offered(0, &others, &others), (None, 1));
        // The end of the one that it takes the place of is not its own.
        assert_eq!(offered(7, &[(CLOSED, 7)], &[]), (None, 1));
    }

    #[test]
    fn what_is_said_of_others_takes_nothing_of_an_offer_away() {
        let pressed = || Some(Outcome::Pressed(String::new()));
        let with = |first| [(first, 7)].into_iter().chain(ends(100..1100)).collect::<Vec<_>>();
        assert_eq!(offered(0, &with(CLOSED), &[]), (Some(Outcome::Closed), 1));
        assert_eq!(offered(0, &with(PRESSED), &[]), (pressed(), 1));
        // The end follows a press at once.
        assert_eq!(offered(0, &[(PRESSED, 7), (CLOSED, 7)], &[]), (pressed(), 1));
        assert_eq!(offered(0, &[], &[(PRESSED, 7), (CLOSED, 7)]), (pressed(), 1));
        assert_eq!(offered(0, &[], &with(CLOSED)), (Some(Outcome::Closed), 1));
        assert_eq!(offered(0, &[], &with(PRESSED)), (pressed(), 1));
        let presses: Vec<_> = [(PRESSED, 7)].into_iter().chain((100..355).map(|id| (PRESSED, id))).collect();
        assert_eq!(offered(0, &presses.into_iter().chain(ends(400..600)).collect::<Vec<_>>(), &[]), (pressed(), 1));
    }

    #[test]
    fn an_offer_whose_end_can_be_missed_is_shown_again() {
        let many: Vec<_> = [(CLOSED, 7)].into_iter().chain(ends(100..100 + MAX_EARLY as u32)).collect();
        assert_eq!(offered(0, &many, &[]), (None, 2));
    }

    #[test]
    fn an_offer_goes_with_who_showed_it() {
        let mut asked = Asked { keys: vec!["show".into()], ..Asked::default() };
        asked.put(&owned(NAME, ":1.1"));
        asked.has_number(7);
        asked.put(&owned(NAME, ":1.2"));
        assert_eq!(asked.outcome, Some(Outcome::Closed));
    }
}

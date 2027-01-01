//! Notifications that the services of this process show the user, over the bus like those of any app: the shell shows them,
//! or whatever else the user has for that.

use std::{
    collections::{HashMap, VecDeque},
    num::NonZeroU32,
};

pub(crate) use dwerg_calls::notices::Shown;
use dwerg_calls::notices::{Early, NAME, News, PATH, Reader, Said};
use futures_lite::future;
use zbus::{
    Connection, MatchRule, Message,
    message::Type,
    zvariant::{DynamicType, Value},
};

use crate::bus::{self, Heard, Inbox, PATIENCE, hear_from};

/// A notification.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Notification<'a> {
    /// The one that it takes the place of.
    pub replaces: Option<&'a Shown>,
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

/// The arguments of `Notify` for this connection.
fn arguments(what: Notification<'_>, to: &str) -> impl serde::Serialize + DynamicType {
    let Notification { replaces, icon, title, body, buttons, stays, progress, app } = what;
    let replaces = replaces.map_or(0, |shown| shown.number_at(to));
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

/// Whether it is the bus that says why there is no answer: whoever was asked has gone.
fn has_gone(error: &Message) -> bool {
    error.message_type() == Type::Error
        && error.header().sender().is_some_and(|sender| sender.as_str() == "org.freedesktop.DBus")
}

/// Shows one and returns which it is, or none when nobody shows any.
pub(crate) async fn show(user: &Connection, what: Notification<'_>) -> Shown {
    let shows = async || {
        let to = dwerg_calls::owner_or_start(user, NAME).await?;
        dwerg_calls::ask(user, &to, [PATH, NAME, "Notify"], &arguments(what, &to)).await
    };
    let mut answer = shows().await;
    if let Err(zbus::Error::MethodError(_, _, error)) = &answer
        && has_gone(error)
    {
        // Somebody else can show it now.
        answer = shows().await;
    }
    answer.and_then(|answer| Shown::answered(&answer)).unwrap_or_else(|error| {
        is_not_told(&error);
        Shown::default()
    })
}

/// Takes one away. The user may have done it.
pub(crate) async fn close(user: &Connection, notice: &Shown) {
    if !notice.is_none() {
        user.call_method(Some(notice.by()), PATH, Some(NAME), "CloseNotification", &notice.number()).await.ok();
    }
}

/// A button that the user has pressed.
#[derive(Debug)]
pub(crate) struct Press {
    pub notice: Shown,
    pub action: String,
    /// What lets an app come to the front.
    pub token: String,
}

/// What whoever shows notifications says of them.
fn says() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.interface(NAME)?.build())
}

/// Presses that wait, each of another button. Whoever has them reads them between two answers, and only the user presses.
const MAX_WAITING: usize = 256;

/// The buttons that were pressed.
#[derive(Default)]
struct Waiting {
    reader: Reader,
    pressed: VecDeque<Press>,
    /// There was no room for one.
    is_missed: bool,
}

impl Inbox for Waiting {
    fn put(&mut self, message: &Message) {
        let Some(News::Of(number, Said::Pressed { key, token })) = self.reader.read(message) else { return };
        let header = message.header();
        let Some(by) = header.sender() else { return };
        let notice = Shown::new(by, number);
        // One that is pressed again before anybody has looked is pressed.
        if let Some(press) = self.pressed.iter_mut().find(|it| it.notice == notice && it.action == key) {
            press.token = token;
            return;
        }
        if self.pressed.len() == MAX_WAITING {
            self.pressed.pop_front();
            self.is_missed = true;
        }
        self.pressed.push_back(Press { notice, action: key, token });
    }
}

/// The buttons that are pressed, of every notification there is.
pub(crate) struct Presses(Heard<Waiting>);

impl Presses {
    pub(crate) async fn new(user: &Connection) -> zbus::Result<Self> {
        hear_from(user, NAME, [says()?], Waiting::default()).await.map(Self)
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

impl From<Said> for Outcome {
    fn from(said: Said) -> Self {
        match said {
            Said::Pressed { token, .. } => Self::Pressed(token),
            Said::Closed => Self::Closed,
        }
    }
}

/// How often one is shown at most: again when whoever was asked has gone, or when more was said before its number than there
/// is room for.
const SHOWN: usize = 3;

/// What became of the question to show one.
enum Answer {
    Said(Message),
    /// Whoever was asked shows none any more.
    Gone,
}

/// What happens to one notification, from before it has its number. The answer that brings the number has its place among
/// the signals, so what comes after it is known to be of that one or of another.
#[derive(Default)]
struct Asked {
    reader: Reader,
    keys: Vec<String>,
    /// The call that is not answered yet, and who has it.
    call: Option<(NonZeroU32, String)>,
    /// The one that it takes the place of, whose end is not its own.
    replaces: u32,
    early: Early,
    /// Its number, once that is known. It stays known while it is shown again.
    notice: Option<u32>,
    /// It can have ended unheard.
    is_missed: bool,
    answer: Option<Answer>,
    outcome: Option<Outcome>,
}

impl Asked {
    /// Whether to show it: for the first time, or again when it can have ended unheard.
    fn is_due(&self) -> bool {
        self.outcome.is_none() && (self.notice.is_none() || self.is_missed)
    }

    /// It is shown with this call.
    fn asks(&mut self, call: NonZeroU32, to: &str, replaces: u32) {
        (self.call, self.answer, self.is_missed) = (Some((call, to.to_owned())), None, false);
        (self.replaces, self.early) = (replaces, Early::expecting(replaces));
    }

    fn has_number(&mut self, number: u32) {
        let early = std::mem::take(&mut self.early).of(number);
        let before = self.notice.replace(number);
        // What was said of a number that was known already has counted.
        if before == Some(number) {
            return;
        }
        let Some(early) = early else {
            self.is_missed = true;
            return;
        };
        // The one before it ends with the first, unless a button of this one was pressed before that.
        let ends_other = number == self.replaces && early.first() == Some(&Said::Closed);
        // With nothing after it, it can be the end of this one as well. Shown once more under its number, it is there.
        if ends_other && early.len() == 1 {
            self.is_missed = true;
            return;
        }
        if let Some(first) = early.into_iter().nth(usize::from(ends_other)) {
            self.outcome.get_or_insert(first.into());
        }
    }

    fn answered(&mut self, message: &Message) {
        let is_answer = self.call.as_ref().is_some_and(|(call, _)| message.header().reply_serial() == Some(*call));
        if !is_answer {
            return;
        }
        self.call = None;
        self.answer = Some(if has_gone(message) { Answer::Gone } else { Answer::Said(message.clone()) });
        if message.message_type() == Type::MethodReturn
            && let Ok(number) = message.body().deserialize()
        {
            self.has_number(number);
        }
    }
}

impl Inbox for Asked {
    fn put(&mut self, message: &Message) {
        if message.message_type() != Type::Signal {
            return self.answered(message);
        }
        match self.reader.read(message) {
            Some(News::Another(now)) => {
                self.early = Early::default();
                // It went with whoever showed it.
                if self.notice.is_some() {
                    self.outcome.get_or_insert(Outcome::Closed);
                }
                if self.call.take_if(|(_, to)| *to != now).is_some() {
                    self.answer = Some(Answer::Gone);
                }
            }
            Some(News::Of(_, Said::Pressed { key, .. })) if !self.keys.contains(&key) => {}
            Some(News::Of(of, said)) => {
                if self.notice == Some(of) {
                    self.outcome.get_or_insert(said.into());
                } else if self.call.is_some() {
                    self.early.put(of, said);
                }
            }
            None => {}
        }
    }
}

/// A notification that is shown for what the user does with it.
pub(crate) struct Offer(Heard<Asked>);

impl Offer {
    /// Shows it, or says in the log why nobody does. Where nobody can hear what becomes of it, it is shown without buttons.
    pub(crate) async fn new(user: &Connection, what: Notification<'_>) -> Option<Self> {
        match Self::hears(user, what).await {
            Ok(heard) => Self::shown(user, what, heard).await.inspect_err(is_not_told).ok(),
            Err(error) => {
                tracing::warn!("nobody hears the buttons of a notification: {}", bus::name_of(&error));
                show(user, Notification { buttons: &[], ..what }).await;
                None
            }
        }
    }

    async fn hears(user: &Connection, what: Notification<'_>) -> zbus::Result<Heard<Asked>> {
        let answers = [Type::MethodReturn, Type::Error].map(|kind| MatchRule::builder().msg_type(kind).build());
        let keys = what.buttons.iter().map(|[key, _]| (*key).to_owned()).collect();
        hear_from(user, NAME, answers.into_iter().chain([says()?]), Asked { keys, ..Asked::default() }).await
    }

    async fn shown(user: &Connection, what: Notification<'_>, mut heard: Heard<Asked>) -> zbus::Result<Self> {
        let mut now = what.replaces.cloned().unwrap_or_default();
        let mut is_there = false;
        for _ in 0..SHOWN {
            if !heard.with(|asked| asked.is_due()) {
                return Ok(Self(heard));
            }
            let to = dwerg_calls::owner_or_start(user, NAME).await?;
            let call = Message::method_call(PATH, "Notify")?.destination(to.as_str())?.interface(NAME)?;
            let call = call.build(&arguments(Notification { replaces: Some(&now), ..what }, &to))?;
            heard.with(|asked| asked.asks(call.primary_header().serial_num(), &to, now.number_at(&to)));
            user.send(&call).await?;
            let late = async {
                async_io::Timer::after(PATIENCE).await;
                None
            };
            let answer = future::or(heard.next_of(|asked| asked.answer.take()), late).await;
            match answer.ok_or_else(|| zbus::Error::Failure("nobody answers".into()))? {
                Answer::Gone => now = Shown::default(),
                Answer::Said(answer) if answer.message_type() == Type::Error => return Err(answer.into()),
                Answer::Said(answer) => {
                    now = Shown::answered(&answer)?;
                    // What it ended with came before it was shown once more.
                    if std::mem::replace(&mut is_there, true) && heard.with(|asked| asked.outcome.is_some()) {
                        close(user, &now).await;
                    }
                }
            }
        }
        if !is_there {
            return Err(zbus::Error::Failure("whoever shows notifications goes each time".into()));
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

    const MAX_OTHERS: u32 = 4096;

    #[test]
    fn many_presses_hold_up_no_answer() {
        let answers = |call: &Message| answer(call, &7_u32);
        flooded(NAME, [PATH, NAME, "ActionInvoked"], &(7_u32, "open"), answers, async |user| {
            let mut presses = Presses::new(user).await.unwrap();
            let shown = show(user, Notification::default()).await;
            assert_eq!(shown.number(), 7);
            assert_eq!(presses.next().await.unwrap().notice, shown);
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
            waiting.put(&said("ActionInvoked", &(id, &*"x".repeat(256))));
            waiting.put(&said("ActionInvoked", &(8_u32, "again")));
        }
        assert_eq!(waiting.pressed.len(), 2);
        assert!(!waiting.is_missed);
        assert!(waiting.pressed[0].notice == Shown::new(":1.1", 7) && waiting.pressed[0].token == "token");
    }

    #[test]
    fn a_token_is_only_for_its_own_notification() {
        let mut waiting = waiting();
        waiting.put(&said("ActivationToken", &(7_u32, "token")));
        waiting.put(&said("ActionInvoked", &(8_u32, "show")));
        waiting.put(&said("ActivationToken", &(9_u32, &*"x".repeat(1025))));
        waiting.put(&said("ActionInvoked", &(9_u32, "show")));
        let tokens: Vec<_> = waiting.pressed.iter().map(|press| (press.notice.number(), &*press.token)).collect();
        assert_eq!(tokens, [(8, ""), (9, "")]);
    }

    #[test]
    fn a_press_is_of_who_showed_the_notification_and_not_of_its_number() {
        let mut waiting = waiting();
        waiting.put(&said("ActionInvoked", &(7_u32, "show")));
        waiting.put(&said("ActivationToken", &(8_u32, "token")));
        waiting.put(&owned(NAME, ":1.2"));
        waiting.put(&signal(":1.2", [PATH, NAME, "ActionInvoked"], &(8_u32, "show")));
        let of: Vec<_> = waiting.pressed.iter().map(|press| (press.notice.clone(), &*press.token)).collect();
        assert_eq!(of, [(Shown::new(":1.1", 7), ""), (Shown::new(":1.2", 8), "")]);
        assert_ne!(of[0].0, Shown::new(":1.2", 7));
    }

    #[test]
    fn only_who_shows_notifications_can_say_that_one_is_pressed() {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (shell, stranger, user) = (connect().await, connect().await, connect().await);
            shell.request_name(NAME).await.unwrap();
            let mut presses = Presses::new(&user).await.unwrap();
            // One that is sent to a connection alone comes past every rule.
            for (from, number) in [(&stranger, 7_u32), (&shell, 8)] {
                let to = user.unique_name().unwrap().as_str();
                from.emit_signal(Some(to), PATH, NAME, PRESSED, &(number, "show")).await.unwrap();
                zbus::fdo::DBusProxy::new(from).await.unwrap().get_id().await.unwrap();
            }
            assert_eq!(presses.next().await.unwrap().notice.number(), 8);
        });
    }

    #[test]
    fn nothing_is_taken_away_or_replaced_that_somebody_else_shows() {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (one, two, user) = (connect().await, connect().await, connect().await);
            two.request_name(NAME).await.unwrap();
            let mut calls = MessageStream::from(&two);
            let old = Shown::new(one.unique_name().unwrap(), 7);
            one.close().await.unwrap();
            let asks = async {
                close(&user, &old).await;
                let what = Notification { replaces: Some(&old), ..Notification::default() };
                assert_eq!(show(&user, what).await, Shown::new(two.unique_name().unwrap(), 9));
            };
            let serves = async {
                while let Some(Ok(call)) = calls.next().await {
                    if call.message_type() == Type::MethodCall {
                        assert_eq!(call.header().member().unwrap().as_str(), "Notify");
                        let body = call.body();
                        let read: zbus::zvariant::Structure<'_> = body.deserialize().unwrap();
                        assert_eq!(read.fields()[1], Value::from(0_u32));
                        two.send(&answer(&call, &9_u32)).await.unwrap();
                    }
                }
                panic!("the bus is gone");
            };
            future::or(asks, serves).await;
        });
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
                let replaces = Shown::new(shell.unique_name().unwrap(), replaces);
                let what =
                    Notification { replaces: Some(&replaces), buttons: &[["show", "Show"]], ..Notification::default() };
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
    }

    #[test]
    fn an_offer_that_may_have_ended_before_it_has_its_number_is_shown_once_more() {
        assert_eq!(offered(7, &[(CLOSED, 7)], &[]), (None, 2));
        assert_eq!(offered(7, &[(CLOSED, 7)], &[(PRESSED, 7)]).0, Some(Outcome::Pressed(String::new())));
        assert_eq!(offered(7, &[(CLOSED, 7)], &[(CLOSED, 7)]).0, Some(Outcome::Closed));
        // With more after it, it was the end of the one that it takes the place of.
        assert_eq!(offered(7, &[(CLOSED, 7), (CLOSED, 7)], &[]), (Some(Outcome::Closed), 1));
        assert_eq!(offered(7, &[(CLOSED, 7), (PRESSED, 7)], &[]), (Some(Outcome::Pressed(String::new())), 1));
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
    fn what_is_said_first_of_an_offer_counts_however_much_is_said_of_others() {
        let many = || (100..200 + MAX_OTHERS).map(|id| (PRESSED, id));
        let pressed = Some(Outcome::Pressed(String::new()));
        let early: Vec<_> = [(PRESSED, 7), (CLOSED, 7)].into_iter().chain(many()).collect();
        assert_eq!(offered(0, &early, &[]), (pressed, 1));
        let early: Vec<_> = [(CLOSED, 7), (PRESSED, 7)].into_iter().chain(many()).collect();
        assert_eq!(offered(0, &early, &[]), (Some(Outcome::Closed), 1));
        // The number that it is to have keeps its place.
        let early: Vec<_> = many().chain([(CLOSED, 7), (PRESSED, 7)]).collect();
        assert_eq!(offered(7, &early, &[]), (Some(Outcome::Pressed(String::new())), 1));
    }

    #[test]
    fn an_offer_whose_end_can_be_missed_is_shown_again() {
        let many: Vec<_> = ends(100..100 + MAX_OTHERS).chain([(CLOSED, 7)]).collect();
        assert_eq!(offered(0, &many, &[]), (None, 2));
    }

    fn asked(call: u32, to: &str, replaces: u32) -> Asked {
        let mut asked = Asked { keys: vec!["show".into()], ..Asked::default() };
        asked.put(&owned(NAME, to));
        asked.asks(NonZeroU32::new(call).unwrap(), to, replaces);
        asked
    }

    #[test]
    fn an_offer_that_is_put_away_while_it_is_shown_again_has_ended() {
        let mut asked = asked(1, ":1.1", 0);
        for id in 100..101 + MAX_OTHERS {
            asked.put(&said(CLOSED, &(id, 2_u32)));
        }
        asked.has_number(7);
        assert!(asked.is_due());
        asked.asks(NonZeroU32::new(2).unwrap(), ":1.1", 7);
        asked.put(&said(CLOSED, &(7_u32, 2_u32)));
        asked.has_number(7);
        assert_eq!(asked.outcome, Some(Outcome::Closed));
    }

    #[test]
    fn what_somebody_else_said_before_is_of_no_offer() {
        let mut asked = asked(1, ":1.1", 0);
        asked.put(&said(PRESSED, &(7_u32, "show")));
        asked.put(&owned(NAME, ":1.2"));
        assert!(matches!(asked.answer.take(), Some(Answer::Gone)) && asked.is_due());
        asked.asks(NonZeroU32::new(2).unwrap(), ":1.2", 0);
        asked.has_number(7);
        assert_eq!(asked.outcome, None);
    }

    #[test]
    fn an_offer_whose_shower_goes_before_it_answers_is_shown_by_the_next() {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (one, two, user) = (connect().await, connect().await, connect().await);
            one.request_name(NAME).await.unwrap();
            // It gets the name in the moment that the first one gives it up.
            bus::wait_for(&two, NAME).await.unwrap();
            let (mut first, mut second) = (MessageStream::from(&one), MessageStream::from(&two));
            let asks = async {
                let what = Notification { buttons: &[["show", "Show"]], ..Notification::default() };
                Offer::new(&user, what).await.unwrap().outcome().await
            };
            let serves = async {
                while first.next().await.unwrap().unwrap().message_type() != Type::MethodCall {}
                one.emit_signal(None::<()>, PATH, NAME, PRESSED, &(7_u32, "show")).await.unwrap();
                one.release_name(NAME).await.unwrap();
                let call = loop {
                    let call = second.next().await.unwrap().unwrap();
                    if call.message_type() == Type::MethodCall {
                        break call;
                    }
                };
                two.send(&answer(&call, &7_u32)).await.unwrap();
                two.emit_signal(None::<()>, PATH, NAME, CLOSED, &(7_u32, 2_u32)).await.unwrap();
                future::pending().await
            };
            // By the press at the first one it would be another outcome.
            assert_eq!(future::or(asks, serves).await, Some(Outcome::Closed));
        });
    }

    #[test]
    fn an_offer_goes_with_who_showed_it() {
        let mut asked = asked(1, ":1.1", 0);
        asked.has_number(7);
        asked.put(&owned(NAME, ":1.2"));
        assert_eq!(asked.outcome, Some(Outcome::Closed));
    }
}

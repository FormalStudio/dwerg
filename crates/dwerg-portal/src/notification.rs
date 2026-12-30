//! `org.freedesktop.impl.portal.Notification`: what apps in a sandbox say. It goes to the shell the way of every other app's.
//! What the user does with it comes back here, and goes to the app itself when it is an action of that, or to the frontend.

use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::Read,
    num::NonZeroU32,
    os::fd::AsFd,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_channel::Sender;
use async_io::Timer;
use dwerg_calls::{
    notices::{self, Early, News, Reader, Said, Shown},
    signals::{Heard, Inbox, hear_from},
};
use futures_lite::future::or;
use zbus::{
    Connection, MatchRule, Message, fdo, interface,
    message::{Header, Type},
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedValue, Structure, Value},
};

use crate::{
    request::{only_frontend, option},
    settings::PATH,
    shell::text,
};

/// What an app says of one.
type Told = HashMap<String, OwnedValue>;

const SHELL: &str = notices::NAME;
/// How long the shell may take to answer.
const PATIENCE: Duration = Duration::from_secs(25);
/// How often one is shown at most: again when the shell has gone before its answer, or has said more than there is room for.
const SHOWN: usize = 3;
/// How many of an app are followed. The shell keeps fewer.
const PER_APP: usize = 64;

/// What is done with a press: the name of the action, and what it is of.
#[derive(Clone, Debug, Default)]
struct Action {
    name: String,
    target: Option<Arc<OwnedValue>>,
}

/// By the keys that the shell knows them by.
type Actions = Arc<HashMap<String, Action>>;

/// One that is there.
struct Notice {
    app_id: String,
    id: String,
    shown: Shown,
    actions: Actions,
}

/// One that the shell is asked to show.
struct Ask {
    call: NonZeroU32,
    /// The connection that was asked.
    to: String,
    app_id: String,
    id: String,
    /// The number of the one that it takes the place of, or its own when it is shown once more.
    replaces: u32,
    is_again: bool,
    actions: Actions,
    early: Early,
    done: Sender<Answer>,
}

enum Answer {
    /// It is there, or was already put away. One of the app that there is no room for is to go.
    Shown(Option<Shown>),
    /// It is there, and can have been pressed or put away unheard.
    Unknown(Shown),
    /// Whoever was asked shows none any more.
    Gone,
    Refused(zbus::Error),
}

/// What the user has pressed.
struct Press {
    app_id: String,
    id: String,
    action: Action,
    /// What lets the app bring up a window.
    token: String,
}

/// All that there are, and what the shell says of them.
#[derive(Default)]
struct All {
    notices: Vec<Notice>,
    ask: Option<Ask>,
    pressed: VecDeque<Press>,
}

impl All {
    fn at(&self, app_id: &str, id: &str) -> Option<usize> {
        self.notices.iter().position(|notice| notice.app_id == app_id && notice.id == id)
    }

    /// A signal of who shows notifications.
    fn hears(&mut self, by: &str, news: News) {
        match news {
            News::Another(now) => {
                self.notices.retain(|notice| notice.shown.by() == now);
                if let Some(ask) = self.ask.take_if(|ask| ask.to != now) {
                    let _ = ask.done.try_send(Answer::Gone);
                }
            }
            News::Of(number, said) => {
                let shown = Shown::new(by, number);
                let at = self.notices.iter().position(|notice| notice.shown == shown);
                // Only the answer tells whether it is this one or what takes its place.
                let is_replaced = self.ask.as_ref().is_some_and(|ask| ask.replaces == number);
                match (at, &said) {
                    // Each has names of its own for its buttons.
                    (Some(at), Said::Pressed { key, token })
                        if !(is_replaced && key == DEFAULT) && self.notices[at].actions.contains_key(key) =>
                    {
                        self.press(at, key, token);
                    }
                    (Some(at), Said::Closed) if !is_replaced => drop(self.notices.remove(at)),
                    _ => {
                        if let Some(ask) = &mut self.ask {
                            ask.early.put(number, said);
                        }
                    }
                }
            }
        }
    }

    fn press(&mut self, at: usize, key: &str, token: &str) {
        let Notice { app_id, id, actions, .. } = &self.notices[at];
        let Some(action) = actions.get(key).cloned() else { return };
        self.pressed.push_back(Press { app_id: app_id.clone(), id: id.clone(), action, token: token.to_owned() });
    }

    /// An answer, which has its place among the signals.
    fn answered(&mut self, message: &Message) {
        let header = message.header();
        let Some(ask) = self.ask.take_if(|ask| header.reply_serial() == Some(ask.call)) else { return };
        let done = ask.done.clone();
        let answer = match Shown::answered(message) {
            Ok(shown) if message.message_type() == Type::MethodReturn => self.is_shown(ask, shown),
            _ => {
                self.is_not_shown(ask);
                let is_gone = header.sender().is_some_and(|sender| sender.as_str() == "org.freedesktop.DBus");
                if is_gone { Answer::Gone } else { Answer::Refused(message.clone().into()) }
            }
        };
        let _ = done.try_send(answer);
    }

    /// The one before it is still there, and what was said meanwhile is of that.
    fn is_not_shown(&mut self, ask: Ask) {
        let before = Shown::new(&ask.to, ask.replaces);
        for said in ask.early.of(ask.replaces).unwrap_or_default() {
            let Some(at) = self.notices.iter().position(|notice| notice.shown == before) else { return };
            match said {
                Said::Pressed { key, token } => self.press(at, &key, &token),
                Said::Closed => drop(self.notices.remove(at)),
            }
        }
    }

    fn is_shown(&mut self, ask: Ask, shown: Shown) -> Answer {
        let Ask { app_id, id, replaces, is_again, actions, early, .. } = ask;
        let early = early.of(shown.number());
        let is_known = early.is_some();
        self.notices.retain(|notice| notice.shown != shown && (notice.app_id != app_id || notice.id != id));
        self.notices.push(Notice { app_id: app_id.clone(), id, shown: shown.clone(), actions });
        // The first end is that of the one before it, unless a button of this one was pressed before that.
        let mut is_own = is_again || shown.number() != replaces;
        for said in early.unwrap_or_default() {
            match said {
                Said::Pressed { key, token } => {
                    let at = self.notices.len() - 1;
                    is_own |= key != DEFAULT && self.notices[at].actions.contains_key(&key);
                    self.press(at, &key, &token);
                }
                Said::Closed if is_own => {
                    self.notices.pop();
                    // Shown once more, it would still be there.
                    return Answer::Shown(is_again.then_some(shown));
                }
                Said::Closed => is_own = true,
            }
        }
        if !is_known {
            return Answer::Unknown(shown);
        }
        let mut own = self.notices.iter().enumerate().filter(|(_, notice)| notice.app_id == app_id);
        let first = own.next().map(|(at, _)| at).filter(|_| own.count() >= PER_APP);
        Answer::Shown(first.map(|at| self.notices.remove(at).shown))
    }
}

/// What the reader of the shell's signals has.
pub(crate) struct Follows {
    all: Notification,
    reader: Reader,
}

impl Inbox for Follows {
    fn put(&mut self, message: &Message) {
        if message.message_type() != Type::Signal {
            return self.all.lock().answered(message);
        }
        let news = self.reader.read(message);
        if let Some((sender, news)) = message.header().sender().zip(news) {
            self.all.lock().hears(sender, news);
        }
    }
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct Notification {
    all: Arc<Mutex<All>>,
    /// One is shown or taken away after the other. It counts those that were shown.
    turn: Arc<async_lock::Mutex<u64>>,
}

/// The key of what a press on the notification itself does.
const DEFAULT: &str = "default";
/// The most that a picture can be.
const PICTURE: u64 = 4 << 20;

/// The part of a serialized icon or sound, by its kind.
fn part(value: &Value<'_>) -> Option<(String, OwnedValue)> {
    let value = match value {
        Value::Value(own) => own,
        own => own,
    };
    <(String, OwnedValue)>::try_from(Structure::try_from(value.try_clone().ok()?).ok()?).ok()
}

/// A picture in the way of `image-data`.
fn pixels(bytes: &[u8]) -> Option<Value<'static>> {
    let picture = image::load_from_memory(bytes).ok()?.thumbnail(256, 256).into_rgba8();
    let (width, height) = (picture.width().cast_signed(), picture.height().cast_signed());
    Some((width, height, width * 4, true, 8, 4, picture.into_raw()).into())
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The actions of a notification with the key and the label of each. No other notification has the same keys for its buttons,
/// so a press on what it takes the place of is never taken for another action.
fn actions(said: &Told, turn: u64) -> Vec<(String, String, Action)> {
    let target = |of: &Told, key: &str| of.get(key).and_then(|target| target.try_clone().ok()).map(Arc::new);
    let own = Action { name: text(said, "default-action"), target: target(said, "default-action-target") };
    let mut all = vec![(DEFAULT.to_owned(), String::new(), own)];
    let buttons = said.get("buttons").and_then(|buttons| buttons.try_clone().ok());
    let buttons = buttons.and_then(|buttons| Vec::<Told>::try_from(buttons).ok()).unwrap_or_default();
    for (at, button) in buttons.iter().enumerate() {
        let action = Action { name: text(button, "action"), target: target(button, "target") };
        all.push((format!("{turn}-{at}"), text(button, "label"), action));
    }
    all
}

impl Notification {
    fn lock(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hears what the shell says from now on. Nothing may be shown before that.
    pub async fn listen(&self, bus: &Connection) -> zbus::Result<Heard<Follows>> {
        let says = MatchRule::builder().msg_type(Type::Signal).sender(SHELL)?.interface(SHELL)?.build();
        let answers = [Type::MethodReturn, Type::Error].map(|kind| MatchRule::builder().msg_type(kind).build());
        let inbox = Follows { all: self.clone(), reader: Reader::default() };
        hear_from(bus, SHELL, answers.into_iter().chain([says]), inbox).await
    }

    /// Hands on what the user does with them. An app that does not answer holds up no other.
    pub async fn follow(bus: Connection, mut heard: Heard<Follows>) {
        while let Some(press) = heard.next_of(|follows| follows.all.lock().pressed.pop_front()).await {
            let own = bus.clone();
            let tells = async move {
                let app_id = press.app_id.clone();
                if let Err(error) = does(&own, press).await {
                    tracing::warn!("{app_id} does not hear of a press: {error}");
                }
            };
            bus.executor().spawn(tells, "a press").detach();
        }
    }

    /// Takes one away of the shell that shows it, and of no other. The user may have done it.
    async fn close(bus: &Connection, shown: &Shown) {
        let closes = async {
            let method = [notices::PATH, SHELL, "CloseNotification"];
            dwerg_calls::ask(bus, &shown.by().try_into()?, method, &(shown.number(),)).await
        };
        if let Err(error) = closes.await {
            tracing::debug!("a notification is not taken away: {error}");
        }
    }

    /// Takes away the one that an app has given this name.
    async fn removes(&self, bus: &Connection, app_id: &str, id: &str) {
        let gone = {
            let mut all = self.lock();
            all.at(app_id, id).map(|at| all.notices.remove(at))
        };
        if let Some(gone) = gone {
            Self::close(bus, &gone.shown).await;
        }
    }

    /// Has the shell show one. `body` has the arguments with the number that it takes the place of.
    async fn shows(
        &self,
        bus: &Connection,
        (app_id, id): (&str, &str),
        actions: &Actions,
        body: impl Fn(zbus::message::Builder<'_>, u32) -> zbus::Result<Message>,
    ) -> zbus::Result<()> {
        let before = {
            let all = self.lock();
            all.at(app_id, id).map(|at| all.notices[at].shown.clone())
        };
        let (mut before, mut is_again) = (before.unwrap_or_default(), false);
        for _ in 0..SHOWN {
            let to = dwerg_calls::owner_or_start(bus, SHELL).await?.to_string();
            let replaces = before.number_at(&to);
            let call = Message::method_call(notices::PATH, "Notify")?.interface(SHELL)?.destination(to.as_str())?;
            let call = body(call, replaces)?;
            let (done, answer) = async_channel::bounded(1);
            self.lock().ask = Some(Ask {
                call: call.primary_header().serial_num(),
                to,
                app_id: app_id.to_owned(),
                id: id.to_owned(),
                replaces,
                is_again,
                actions: actions.clone(),
                early: Early::expecting(replaces),
                done,
            });
            let answer = async {
                bus.send(&call).await?;
                answer.recv().await.map_err(|_| zbus::Error::Failure("the bus has gone".into()))
            };
            let late = async {
                Timer::after(PATIENCE).await;
                Err(zbus::Error::Failure("the shell does not answer".into()))
            };
            match or(answer, late).await {
                Ok(Answer::Shown(over)) => {
                    if let Some(over) = over {
                        Self::close(bus, &over).await;
                    }
                    return Ok(());
                }
                Ok(Answer::Unknown(shown)) => (before, is_again) = (shown, true),
                Ok(Answer::Gone) => (before, is_again) = (Shown::default(), false),
                Ok(Answer::Refused(error)) => return Err(error),
                Err(error) => {
                    let mut all = self.lock();
                    if let Some(ask) = all.ask.take() {
                        all.is_not_shown(ask);
                    }
                    return Err(error);
                }
            }
        }
        if is_again { Ok(()) } else { Err(zbus::Error::Failure("the shell goes each time".into())) }
    }
}

/// An action that the app has exported is called there, and the others the frontend tells it of.
async fn does(bus: &Connection, press: Press) -> zbus::Result<()> {
    let Press { app_id, id, action, token } = press;
    let (app_id, id) = (&*app_id, &*id);
    let platform =
        HashMap::from([("activation-token", Value::from(token.clone())), ("desktop-startup-id", token.into())]);
    let target = action.target.map(|target| target.try_clone()).transpose()?;
    let target: Vec<Value<'static>> = target.into_iter().map(Into::into).collect();
    let own = action.name.strip_prefix("app.");
    if own.is_some() || action.name.is_empty() {
        let path = ObjectPath::try_from(format!("/{}", app_id.replace('.', "/").replace('-', "_")))?;
        let method = |name| [path.as_str(), "org.freedesktop.Application", name];
        let called = match own {
            Some(name) => dwerg_calls::call(bus, app_id, method("ActivateAction"), &(name, &target, &platform)).await,
            None => dwerg_calls::call(bus, app_id, method("Activate"), &(&platform,)).await,
        };
        // One that is not on the bus hears of it as of any other.
        if called.is_ok() {
            return Ok(());
        }
    }
    let mut parameter = target;
    parameter.push(platform.into());
    let name = if action.name.is_empty() { DEFAULT } else { &action.name };
    Notification::action_invoked(&SignalEmitter::new(bus, PATH)?, app_id, id, name, parameter).await
}

#[interface(name = "org.freedesktop.impl.portal.Notification")]
impl Notification {
    async fn add_notification(
        &self,
        app_id: String,
        id: String,
        notification: Told,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        let mut turn = self.turn.lock().await;
        *turn += 1;
        let said = notification;
        let hinted = said.get("display-hint").and_then(|hints| hints.try_clone().ok());
        let hinted = hinted.and_then(|hints| Vec::<String>::try_from(hints).ok()).unwrap_or_default();
        let is_hinted = |hint: &str| hinted.iter().any(|one| one == hint);
        let urgency = match option(&said, "priority").unwrap_or("normal") {
            "low" => 0_u8,
            "urgent" => 2,
            _ => 1,
        };
        let mut hints = HashMap::from([
            ("desktop-entry", Value::from(app_id.clone())),
            ("urgency", urgency.into()),
            ("transient", is_hinted("transient").into()),
            ("resident", is_hinted("persistent").into()),
        ]);
        let category = text(&said, "category");
        if !category.is_empty() {
            hints.insert("category", category.into());
        }
        if option(&said, "sound") == Some("silent") {
            hints.insert("suppress-sound", true.into());
        }
        let mut icon = String::new();
        match said.get("icon").and_then(|icon| part(icon)) {
            Some((kind, names)) if kind == "themed" => {
                let names = Vec::<String>::try_from(names).unwrap_or_default();
                icon = names.into_iter().next().unwrap_or_default();
            }
            Some((kind, bytes)) if kind == "bytes" => {
                let picture = Vec::<u8>::try_from(bytes).ok().and_then(|bytes| pixels(&bytes));
                hints.extend(picture.map(|picture| ("image-data", picture)));
            }
            Some((kind, file)) if kind == "file-descriptor" => {
                let mut bytes = Vec::new();
                if let Value::Fd(file) = &*file
                    && let Ok(file) = file.as_fd().try_clone_to_owned()
                    && File::from(file).take(PICTURE).read_to_end(&mut bytes).is_ok()
                {
                    hints.extend(pixels(&bytes).map(|picture| ("image-data", picture)));
                }
            }
            _ => {}
        }
        let body = Some(text(&said, "markup-body")).filter(|body| !body.is_empty());
        let body = body.unwrap_or_else(|| escaped(&text(&said, "body")));
        let actions = actions(&said, *turn);
        let keys: Vec<_> = actions.iter().flat_map(|(key, label, _)| [key.as_str(), label.as_str()]).collect();
        let title = text(&said, "title");
        let own = Arc::new(actions.iter().map(|(key, _, action)| (key.clone(), action.clone())).collect());
        if is_hinted("show-as-new") {
            self.removes(bus, &app_id, &id).await;
        }
        let call = |to: zbus::message::Builder<'_>, replaces: u32| {
            to.build(&("", replaces, &*icon, &*title, &*body, &keys, &hints, -1))
        };
        self.shows(bus, (&app_id, &id), &own, call).await?;
        Ok(())
    }

    async fn remove_notification(
        &self,
        app_id: String,
        id: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        // One that is still to be shown is taken away after that.
        let _turn = self.turn.lock().await;
        self.removes(bus, &app_id, &id).await;
        Ok(())
    }

    #[zbus(signal)]
    async fn action_invoked(
        to: &SignalEmitter<'_>,
        app_id: &str,
        id: &str,
        action: &str,
        parameter: Vec<Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_options(&self) -> HashMap<&'static str, Value<'static>> {
        HashMap::from([("category", vec!["call.incoming", "call.ongoing", "call.unanswered"].into())])
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    const APP: &str = "org.example.App";

    fn actions_of(keys: &[(&str, &str)]) -> Actions {
        let action = |name: &str| Action { name: name.to_owned(), target: None };
        Arc::new(keys.iter().map(|(key, name)| ((*key).to_owned(), action(name))).collect())
    }

    /// The names of what was pressed.
    fn pressed(all: &mut All) -> Vec<String> {
        all.pressed.drain(..).map(|press| press.action.name).collect()
    }

    fn press(key: &str) -> Said {
        Said::Pressed { key: key.into(), token: String::new() }
    }

    /// One is asked for with this call, in the place of the number 7 if `replaces`.
    fn asks(all: &mut All, call: u32, replaces: bool, keys: &[(&str, &str)]) {
        let (done, _) = async_channel::bounded(1);
        let replaces = if replaces { 7 } else { 0 };
        all.ask = Some(Ask {
            call: NonZeroU32::new(call).unwrap(),
            to: ":1.1".into(),
            app_id: APP.into(),
            id: "one".into(),
            replaces,
            is_again: false,
            actions: actions_of(keys),
            early: Early::expecting(replaces),
            done,
        });
    }

    /// The shell gives it the number 7.
    fn answers(all: &mut All) -> Answer {
        let ask = all.ask.take().unwrap();
        all.is_shown(ask, Shown::new(":1.1", 7))
    }

    #[test]
    fn a_press_counts_only_from_who_shows_it_and_before_its_end() {
        let mut all = All::default();
        asks(&mut all, 1, false, &[(DEFAULT, "open")]);
        answers(&mut all);
        all.hears(":1.9", News::Of(7, press(DEFAULT)));
        assert!(pressed(&mut all).is_empty());
        all.hears(":1.1", News::Of(7, press(DEFAULT)));
        assert_eq!(pressed(&mut all), ["open"]);
        all.hears(":1.9", News::Of(7, Said::Closed));
        assert_eq!(all.notices.len(), 1);
        all.hears(":1.1", News::Of(7, Said::Closed));
        assert!(all.notices.is_empty());
        asks(&mut all, 2, false, &[(DEFAULT, "open")]);
        answers(&mut all);
        all.hears("org.freedesktop.DBus", News::Another(":1.2".into()));
        assert!(all.notices.is_empty(), "it went with whoever showed it");
    }

    #[test]
    fn what_is_pressed_before_the_answer_is_of_what_the_user_saw() {
        let mut all = All::default();
        asks(&mut all, 1, false, &[(DEFAULT, "open"), ("1-0", "reply")]);
        for number in 100..6000 {
            all.hears(":1.1", News::Of(number, Said::Closed));
        }
        assert!(matches!(answers(&mut all), Answer::Unknown(_)), "it is not known whether there was a press");
        // Another one takes its place, with another action at the first button.
        asks(&mut all, 2, true, &[(DEFAULT, "show"), ("2-0", "delete")]);
        for number in 100..6000 {
            all.hears(":1.1", News::Of(number, Said::Closed));
        }
        all.hears(":1.1", News::Of(7, press("1-0")));
        assert_eq!(pressed(&mut all), ["reply"]);
        all.hears(":1.1", News::Of(7, Said::Closed));
        all.hears(":1.1", News::Of(7, press(DEFAULT)));
        assert!(matches!(answers(&mut all), Answer::Shown(None)));
        assert_eq!((pressed(&mut all), all.notices.len()), (vec!["show".to_owned()], 1));
        asks(&mut all, 3, true, &[("3-0", "call")]);
        all.hears(":1.1", News::Of(7, press("3-0")));
        all.hears(":1.1", News::Of(7, Said::Closed));
        answers(&mut all);
        assert_eq!((pressed(&mut all), all.notices.len()), (vec!["call".to_owned()], 0));
    }

    #[test]
    fn what_is_not_shown_leaves_the_one_before_it() {
        let mut all = All::default();
        asks(&mut all, 1, false, &[(DEFAULT, "open")]);
        answers(&mut all);
        asks(&mut all, 2, true, &[(DEFAULT, "show")]);
        all.hears(":1.1", News::Of(7, press(DEFAULT)));
        let ask = all.ask.take().unwrap();
        all.is_not_shown(ask);
        assert_eq!((pressed(&mut all), all.notices.len()), (vec!["open".to_owned()], 1));
    }

    #[test]
    fn an_app_takes_no_room_of_another() {
        let mut all = All::default();
        for number in 1..500 {
            asks(&mut all, number, false, &[]);
            let mut ask = all.ask.take().unwrap();
            ask.id = number.to_string();
            if number == 1 {
                ask.app_id = "org.example.Other".into();
            }
            all.is_shown(ask, Shown::new(":1.1", number));
        }
        assert_eq!(all.notices.len(), PER_APP + 1);
        assert_eq!(all.notices[0].app_id, "org.example.Other");
    }

    #[test]
    fn what_can_be_pressed_has_a_key_and_an_action() {
        let owned = |value: Value<'_>| value.try_to_owned().unwrap();
        let button = HashMap::from([
            ("label".to_owned(), owned("Reply".into())),
            ("action".to_owned(), owned("app.reply".into())),
            ("target".to_owned(), owned(7_u32.into())),
        ]);
        let said = HashMap::from([
            ("default-action".to_owned(), owned("open".into())),
            ("buttons".to_owned(), owned(vec![button].into())),
        ]);
        let all: Vec<_> = actions(&said, 3).into_iter().map(|(key, label, of)| (key, label, of.name)).collect();
        let said = |key: &str, label: &str, name: &str| (key.to_owned(), label.to_owned(), name.to_owned());
        assert_eq!(all, [said(DEFAULT, "", "open"), said("3-0", "Reply", "app.reply")]);
        assert_eq!(escaped("a < b & c"), "a &lt; b &amp; c");
    }
}

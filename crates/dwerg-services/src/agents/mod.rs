//! The agents: what the system asks the user through the shell.
//!
//! [`polkit`] has a conversation of its own. The others put a [`Question`] to the shell with an [`Asker`] and wait for the
//! [`Answer`]. Both stay in this process: an answer can be a password, which is on no bus unless the caller's own protocol
//! has it there. Whoever asks can leave or take it back, and then the shell hears [`Event::Withdrawn`].

pub mod keyring;
pub mod mount;
pub mod polkit;
pub mod portal;
pub mod secrets;

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule, MessageStream,
    fdo::DBusProxy,
    message::Type,
    names::{BusName, UniqueName},
};
use zeroize::Zeroizing;

use crate::{bluetooth_agent, bus, drives, machine::bluetooth::Wants, network, obex};

pub(crate) const CANCEL: &str = "Cancel";
const PASSWORD: &str = "Password";

/// What a question is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// The password of a keyring or a key.
    Unlock,
    /// A password that is written twice.
    NewPassword,
    /// A yes or a no for the keyring.
    #[default]
    Confirm,
    /// The secrets of a network.
    Network,
    /// The secrets of a VPN.
    Vpn,
    /// The password of a drive or a server.
    Mount,
    /// A drive that programs still use.
    Busy,
    /// One of several choices about a drive or a server.
    Choose,
    /// What a Bluetooth device needs of the user, as [`About::Pairing`] or [`About::Service`] says.
    Pairing,
    /// Whether to take a file, as [`About::File`] says.
    Receive,
    /// What the portal asks for an app.
    Portal,
}

/// The same as a question asks in words, for a dialog that shows it in its own way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum About {
    /// A connection that needs one or more secrets.
    Network {
        /// The name of the connection.
        name: String,
        /// The wireless network, when this is one.
        ssid: Option<String>,
        /// The rule for a Wi-Fi key, if that is what the field asks for.
        security: Option<crate::machine::network::Security>,
        /// The account that the connection uses.
        identity: Option<String>,
        /// Whether these are the secrets of 802.1X.
        enterprise: bool,
        /// NetworkManager has asked for new secrets.
        retry: bool,
    },
    /// A device pairs that the user has not asked for here. A code to write goes into the one field.
    Pairing {
        /// Its name.
        device: String,
        /// What it needs.
        wants: Wants,
    },
    /// A device that is paired and not trusted wants to use something of this machine.
    Service {
        /// Its name.
        device: String,
        /// What it wants, for the user.
        service: &'static str,
    },
    /// A device sends one or more files.
    File {
        /// Its name.
        device: String,
        /// The name of the file, made safe.
        file: String,
        /// How many bytes it says to have, with those that come with it.
        size: Option<u64>,
        /// How many more come with it.
        more: usize,
        /// What both devices show, for the user to see that they are the two that are meant.
        code: Option<String>,
    },
}

/// Something to write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    /// What it is.
    pub label: String,
    /// What is in it at first, which is never a secret.
    pub value: String,
    /// Whether what is written may not be seen.
    pub hidden: bool,
}

/// Something to turn on or off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// What it does.
    pub label: String,
    /// Whether it is on at first.
    pub on: bool,
}

/// Several of which the user takes one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    /// What they are, or nothing where the question says that.
    pub label: String,
    /// In their order.
    pub rows: Vec<Row>,
    /// Which one is taken at first.
    pub taken: Option<usize>,
}

/// One of a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The name that whoever asks has for it.
    pub id: String,
    /// What it is called.
    pub label: String,
    /// The name of its icon or a path, or nothing.
    pub icon: String,
}

/// Keys to press, which an app hears of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    /// What they are for.
    pub label: String,
    /// Which they are at first, as the settings write a shortcut, or nothing.
    pub value: String,
}

/// The app that a question is asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Who {
    /// What it is called, or its id when it is not installed, which can be nothing.
    pub name: String,
    /// The name of its icon or a path.
    pub icon: String,
}

/// A program that keeps a drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    /// Its number.
    pub id: u32,
    /// What its file is called.
    pub name: String,
}

/// What the user is asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Question {
    /// What it is about.
    pub kind: Kind,
    /// That in a type, for the kinds that have one.
    pub about: Option<About>,
    /// The question in a line.
    pub title: String,
    /// More about it, or nothing. As the title it is another program's text.
    pub message: String,
    /// What went wrong before, or something to be careful about.
    pub note: Option<String>,
    /// In their order.
    pub fields: Vec<Field>,
    /// In their order.
    pub checks: Vec<Check>,
    /// The caller's desktop id when known from the bus.
    pub caller: Option<String>,
    /// Who it is for, where that is not whoever asks.
    pub app: Option<Who>,
    /// A picture of what it is about: a name in the icon theme or a path, or nothing.
    pub icon: String,
    /// In their order. Something of each has to be taken for an answer.
    pub lists: Vec<List>,
    /// In their order.
    pub keys: Vec<Keys>,
    /// The buttons that answer it, at least one.
    pub choices: Vec<String>,
    /// The button that dismisses it. One of the choices may say the same, and then there is none.
    pub cancel: Option<String>,
    /// Who keeps the drive.
    pub processes: Vec<Process>,
    /// How long it is asked for before it is withdrawn.
    pub timeout: Option<Duration>,
    /// The request this one takes the place of. Its dialog can stay, and an answer to it is heard by nobody.
    pub replaces: Option<u64>,
}

/// What the user says.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// Which of the choices.
    pub choice: usize,
    /// What is written in each field.
    pub values: Vec<Zeroizing<String>>,
    /// Whether each check is on.
    pub checks: Vec<bool>,
    /// Which one of each list is taken.
    pub lists: Vec<Option<usize>>,
    /// The keys that were pressed for each, or nothing.
    pub keys: Vec<String>,
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answer").field("choice", &self.choice).field("checks", &self.checks).finish_non_exhaustive()
    }
}

impl Answer {
    fn take(&mut self, field: usize) -> Zeroizing<String> {
        self.values.get_mut(field).map(std::mem::take).unwrap_or_default()
    }

    fn is_on(&self, check: usize) -> bool {
        self.checks.get(check).copied().unwrap_or_default()
    }
}

/// A question that waits for the user. To drop it is to dismiss it.
#[derive(Debug)]
pub struct Request {
    /// Its number, which no other one has.
    pub id: u64,
    /// What is asked.
    pub question: Question,
    answer: Sender<Answer>,
}

impl Request {
    /// An unlock may still be on screen while the keyring checks the answer.
    pub fn answered(&self) -> bool {
        self.answer.is_closed()
    }

    /// Gives the answer to whoever asked.
    pub fn answer(&self, answer: Answer) {
        self.answer.try_send(answer).ok();
        self.answer.close();
    }
}

/// What the shell hears.
#[derive(Debug)]
pub enum Event {
    /// Somebody asks.
    Asked(Box<Request>),
    /// The request of this number is not asked any more. The shell may not know it, or have answered it.
    Withdrawn(u64),
    /// A file on its way from a device, or that it has come or not.
    Received(obex::Transfer),
}

/// Puts questions to the shell. A clone asks the same one.
#[derive(Clone, Debug)]
pub struct Asker {
    tells: Sender<Event>,
    last: Arc<AtomicU64>,
}

/// The way from the agents to the shell.
pub fn channel() -> (Asker, Receiver<Event>) {
    let (tells, hears) = async_channel::unbounded();
    (Asker { tells, last: Arc::default() }, hears)
}

/// A question that was put. Dropping it withdraws an open question, including an unlock still being verified.
#[derive(Debug)]
pub struct Pending {
    /// Identifies this prompt when the caller needs to replace it.
    pub id: u64,
    tells: Sender<Event>,
    answers: Receiver<Answer>,
    over: Option<Timer>,
    is_over: bool,
    /// An unlock stays on screen until gcr ends the prompt or asks again.
    hold: bool,
}

impl Asker {
    /// Puts a request on the shell's queue.
    pub fn ask(&self, question: Question) -> Pending {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answers) = async_channel::bounded(1);
        let over = question.timeout.map(Timer::after);
        let hold = question.kind == Kind::Unlock;
        // Without a shell the request is dropped here, which dismisses it.
        self.tells.try_send(Event::Asked(Box::new(Request { id, question, answer }))).ok();
        Pending { id, tells: self.tells.clone(), answers, over, is_over: false, hold }
    }

    /// Tells the shell something that is no question.
    pub(crate) fn tell(&self, event: Event) {
        self.tells.try_send(event).ok();
    }
}

impl Pending {
    /// A replacement takes the same place without withdrawing the old dialog first.
    fn replaced(mut self) -> u64 {
        self.hold = false;
        self.id
    }

    /// The answer, or nothing when it is dismissed or its time is over.
    pub async fn answer(&mut self) -> Option<Answer> {
        let answered = async { Some(self.answers.recv().await.ok()) };
        let late = async {
            match &mut self.over {
                Some(over) => over.await,
                None => future::pending().await,
            };
            None
        };
        let answer = future::or(answered, late).await;
        self.is_over = answer.is_some();
        self.hold &= matches!(answer, Some(Some(_)));
        answer.flatten()
    }
}

impl Pending {
    /// After there was no [`answer`](Self::answer): whether that is because nobody gave one in time.
    pub(crate) fn is_late(&self) -> bool {
        !self.is_over
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.is_over || self.hold {
            self.tells.try_send(Event::Withdrawn(self.id)).ok();
        }
    }
}

/// Runs all of them but polkit's on the buses of this process, and tells the user of drives that come and go.
pub async fn serve(asker: Asker) {
    let networks = async |of| secrets::serve(&bus::system().await?, &bus::session().await?, &of).await;
    let told = async |_| drives::tell(&drives::Drives::connect().await?, &bus::session().await?).await;
    let agents = future::zip(
        keep("the keyring", &asker, async |of| keyring::serve(&bus::session().await?, &of, keyring::PATIENCE).await),
        keep("a network", &asker, networks),
    );
    // GTK's only has to be there: the bus calls it for as long as that is there.
    let others = future::zip(
        keep("GTK", &asker, async |of| mount::serve(&bus::session().await?, &of).await),
        keep("a drive", &asker, told),
    );
    let bluetooth = async |of| {
        // BlueZ takes one agent of each connection, and the pairings that the user begins have theirs on the shared one.
        bluetooth_agent::serve(&bus::another_to_system().await?, &of, bluetooth_agent::PATIENCE).await
    };
    let files = async |of| match obex::downloads() {
        Some(folder) => obex::receive(&bus::system().await?, &bus::session().await?, &of, folder).await,
        None => Ok(()),
    };
    let signs_in = async |_| network::tell(&bus::system().await?, &bus::session().await?).await;
    let radios = future::zip(
        keep("a Bluetooth device", &asker, bluetooth),
        future::zip(keep("a file", &asker, files), keep("a network's page", &asker, signs_in)),
    );
    let apps = keep("an app", &asker, async |of| portal::serve(&bus::session().await?, &of).await);
    future::zip(future::zip(agents, others), future::zip(radios, apps)).await;
}

/// Begins again after an error, a few times.
async fn keep<F>(what: &str, asker: &Asker, serve: impl Fn(Asker) -> F)
where
    F: Future<Output = zbus::Result<()>>,
{
    for wait in polkit::AGAIN {
        let Err(error) = serve(asker.clone()).await else { return };
        tracing::warn!("{what} can not ask or tell the user: {}", bus::name_of(&error));
        Timer::after(wait).await;
    }
}

/// Returns when somebody has left the bus, also when that was before.
async fn leaves(bus: &Connection, name: &UniqueName<'_>) {
    let left = async {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, name.as_str())?
            .build();
        let mut changes = MessageStream::for_match_rule(rule, bus, None).await?;
        if DBusProxy::new(bus).await?.name_has_owner(BusName::from(name.to_owned())).await? {
            // A unique name has no other owner after this.
            changes.next().await;
        }
        zbus::Result::Ok(())
    };
    if let Err(error) = left.await {
        tracing::debug!("whoever asks is taken for gone: {}", bus::name_of(&error));
    }
}

#[cfg(test)]
mod tests {
    use async_io::block_on;

    use super::*;

    #[test]
    fn a_question_is_answered_dismissed_or_withdrawn_and_an_answer_shows_no_secret() {
        block_on(async {
            let (asker, events) = channel();
            let asked = async || match events.recv().await.unwrap() {
                Event::Asked(request) => request,
                event => panic!("{event:?}"),
            };
            let mut first = asker.ask(Question::default());
            let answer = Answer {
                choice: 1,
                values: vec![Zeroizing::new("asdf".into())],
                checks: vec![true],
                ..Answer::default()
            };
            assert!(!format!("{answer:?}").contains("asdf"));
            asked().await.answer(answer.clone());
            assert_eq!(first.answer().await, Some(answer));
            drop(first);
            let mut second = asker.ask(Question::default());
            drop(asked().await);
            assert_eq!(second.answer().await, None);
            drop(second);
            let mut third = asker.ask(Question { timeout: Some(Duration::from_millis(1)), ..Question::default() });
            let request = asked().await;
            assert_eq!(third.answer().await, None);
            drop(third);
            assert!(matches!(events.recv().await, Ok(Event::Withdrawn(id)) if id == request.id));
            assert!(events.is_empty(), "nothing was said of the first two");
        });
    }
}

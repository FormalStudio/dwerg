//! `org.gtk.MountOperationHandler`: GTK has it ask what an app needs to mount or let go of a drive or a server, in the place
//! of a dialog of the app's own. GTK keeps the questions for a user name and a domain for itself so far.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use async_channel::Sender;
use futures_lite::future;
use zbus::{Connection, fdo, interface, message::Header, names::OwnedUniqueName, zvariant::Value};

use super::{Answer, Asker, CANCEL, Check, Field, Kind, List, PASSWORD, Process, Question, Row, leaves};
use crate::bus::wait_for;

/// Who has it on the bus. The interface is not spelled like that.
pub const NAME: &str = "org.gtk.MountOperationHandler";
const PATH: &str = "/org/gtk/MountOperationHandler";
/// More programs than anybody reads.
const MOST: usize = 64;

/// `GMountOperationResult`.
const HANDLED: u32 = 0;
const ABORTED: u32 = 1;
const UNHANDLED: u32 = 2;

/// `GAskPasswordFlags`.
const NEED_PASSWORD: u32 = 1;
const NEED_USER_NAME: u32 = 2;
const NEED_DOMAIN: u32 = 4;
const CAN_SAVE: u32 = 8;
const CAN_BE_ANONYMOUS: u32 = 16;
const TCRYPT: u32 = 32;

/// `GPasswordSave`.
const NEVER: u32 = 0;
const SAVE: [&str; 3] = ["Never", "Until Logout", "Forever"];

const USER_NAME: &str = "User Name";
const DOMAIN: &str = "Domain";
const PIM: &str = "PIM";
const REMEMBER: &str = "Remember Password";
const ANONYMOUS: &str = "Connect Anonymously";
const HIDDEN: &str = "Hidden Volume";
const SYSTEM: &str = "Windows System Volume";
const UNLOCK: &str = "Unlock";

type Said = (u32, HashMap<&'static str, Value<'static>>);

/// One that waits for its answer.
struct Current {
    who: OwnedUniqueName,
    /// The caller's own name for the operation.
    operation: String,
    request: u64,
    ends: Sender<()>,
}

struct Handler {
    asker: Asker,
    current: Mutex<Vec<Current>>,
}

/// The first line of a text is its heading.
fn split(text: &str) -> (String, String) {
    let (title, message) = text.split_once('\n').unwrap_or((text, ""));
    (title.trim().to_owned(), message.trim().to_owned())
}

fn processes(ids: &[i32]) -> Vec<Process> {
    let name = |id: u32| std::fs::read_to_string(format!("/proc/{id}/comm")).ok().map(|name| name.trim().to_owned());
    // One that has gone since then keeps nothing any more.
    let process = |id: &i32| u32::try_from(*id).ok().and_then(|id| Some(Process { id, name: name(id)? }));
    ids.iter().filter_map(process).take(MOST).collect()
}

/// What an answer is to GTK.
type Reads = fn(u32, Answer) -> HashMap<&'static str, Value<'static>>;

fn choice(_: u32, answer: Answer) -> HashMap<&'static str, Value<'static>> {
    HashMap::from([("choice", Value::from(i32::try_from(answer.choice).unwrap_or_default()))])
}

/// The fields and the checks a password is asked with, each with its flag, in the order in which they are answered.
const FIELDS: [(u32, &str); 4] =
    [(NEED_USER_NAME, USER_NAME), (NEED_DOMAIN, DOMAIN), (NEED_PASSWORD, PASSWORD), (TCRYPT, PIM)];
const CHECKS: [(u32, &str); 3] = [(CAN_BE_ANONYMOUS, ANONYMOUS), (TCRYPT, HIDDEN), (TCRYPT, SYSTEM)];

fn password(flags: u32, mut answer: Answer) -> HashMap<&'static str, Value<'static>> {
    let mut said = HashMap::new();
    for (at, (_, field)) in FIELDS.iter().filter(|(flag, _)| flags & flag != 0).enumerate() {
        let written = answer.take(at);
        match *field {
            USER_NAME => said.insert("username", Value::from(written.to_string())),
            DOMAIN => said.insert("domain", Value::from(written.to_string())),
            PASSWORD => said.insert("password", Value::from(written.to_string())),
            _ => written.trim().parse().ok().and_then(|pim: u32| said.insert("pim", Value::from(pim))),
        };
    }
    for (at, (_, check)) in CHECKS.iter().filter(|(flag, _)| flags & flag != 0).enumerate() {
        let on = answer.is_on(at);
        match *check {
            ANONYMOUS => said.insert("anonymous", on.into()),
            HIDDEN => said.insert("hidden_volume", on.into()),
            _ => said.insert("system_volume", on.into()),
        };
    }
    if flags & CAN_SAVE != 0 {
        let save = answer.lists.first().copied().flatten().filter(|at| *at < SAVE.len());
        said.insert("password_save", Value::from(save.map_or(NEVER, |at| at as u32)));
    }
    said
}

impl Handler {
    fn current(&self) -> std::sync::MutexGuard<'_, Vec<Current>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn ask(
        &self,
        bus: &Connection,
        header: &Header<'_>,
        operation: String,
        mut question: Question,
        (reads, flags): (Reads, u32),
    ) -> fdo::Result<Said> {
        let who = header.sender().ok_or_else(|| fdo::Error::Failed("nobody has sent this".into()))?;
        question.caller = crate::live::identity(bus, who.as_str()).await;
        let (ends, ended) = async_channel::bounded(1);
        let mut pending = {
            let mut current = self.current();
            let before = current.iter().position(|one| one.who == *who && one.operation == operation);
            let before = before.map(|at| current.remove(at));
            question.replaces = before.as_ref().map(|before| before.request);
            let pending = self.asker.ask(question);
            // After the new one is asked, so that the dialog has something to go on with.
            if let Some(before) = before {
                before.ends.try_send(()).ok();
            }
            let who = who.to_owned().into();
            current.push(Current { who, operation, request: pending.id, ends });
            pending
        };
        let request = pending.id;
        let answered = async {
            match pending.answer().await {
                Some(answer) => (HANDLED, reads(flags, answer)),
                None => (ABORTED, HashMap::new()),
            }
        };
        let ended = async {
            ended.recv().await.ok();
            (UNHANDLED, HashMap::new())
        };
        let left = async {
            leaves(bus, who).await;
            (UNHANDLED, HashMap::new())
        };
        let said = future::or(answered, future::or(ended, left)).await;
        self.current().retain(|one| one.request != request);
        Ok(said)
    }
}

/// The dismissing button, unless one of the choices is that already.
fn cancel(choices: &[String]) -> Option<String> {
    (!choices.iter().any(|choice| choice.replacen('_', "", 1) == CANCEL)).then(|| CANCEL.into())
}

#[interface(name = "org.Gtk.MountOperationHandler")]
impl Handler {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    async fn ask_password(
        &self,
        id: String,
        message: &str,
        _icon_name: &str,
        default_user: &str,
        default_domain: &str,
        flags: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Said> {
        let (title, message) = split(message);
        let is_asked = |(flag, _): &&(u32, &str)| flags & flag != 0;
        let field = |(_, label): &(u32, &'static str)| Field {
            label: (*label).into(),
            value: match *label {
                USER_NAME => default_user.into(),
                DOMAIN => default_domain.into(),
                _ => String::new(),
            },
            hidden: *label == PASSWORD,
        };
        let question = Question {
            kind: Kind::Mount,
            title,
            message,
            fields: FIELDS.iter().filter(is_asked).map(field).collect(),
            checks: CHECKS
                .iter()
                .filter(is_asked)
                .map(|(_, label)| Check { label: (*label).into(), on: false })
                .collect(),
            lists: (flags & CAN_SAVE != 0)
                .then(|| List {
                    label: REMEMBER.into(),
                    rows: SAVE.map(|label| Row { label: label.into(), ..Row::default() }).into(),
                    taken: Some(NEVER as usize),
                })
                .into_iter()
                .collect(),
            choices: vec![UNLOCK.into()],
            cancel: Some(CANCEL.into()),
            ..Question::default()
        };
        self.ask(bus, &header, id, question, (password, flags)).await
    }

    async fn ask_question(
        &self,
        id: String,
        message: &str,
        _icon_name: &str,
        choices: Vec<String>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Said> {
        let ((title, message), cancel) = (split(message), cancel(&choices));
        let question = Question { kind: Kind::Choose, title, message, choices, cancel, ..Question::default() };
        self.ask(bus, &header, id, question, (choice, 0)).await
    }

    /// Comes again for the same operation when other programs keep the drive. Only the last one counts then.
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    async fn show_processes(
        &self,
        id: String,
        message: &str,
        _icon_name: &str,
        application_pids: Vec<i32>,
        choices: Vec<String>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Said> {
        let ((title, message), cancel) = (split(message), cancel(&choices));
        let processes = processes(&application_pids);
        let question = Question { kind: Kind::Busy, title, message, choices, cancel, processes, ..Question::default() };
        self.ask(bus, &header, id, question, (choice, 0)).await
    }

    /// The caller wants nothing any more. It does not say of which operation.
    fn close(&self, #[zbus(header)] header: Header<'_>) {
        let current = self.current();
        for one in current.iter().filter(|one| header.sender().is_some_and(|sender| one.who == *sender)) {
            one.ends.try_send(()).ok();
        }
    }
}

/// Answers GTK's apps on this bus from now on, for as long as the connection is there.
pub async fn serve(bus: &Connection, asker: &Asker) -> zbus::Result<()> {
    bus.object_server().at(PATH, Handler { asker: asker.clone(), current: Mutex::default() }).await?;
    wait_for(bus, NAME).await
}

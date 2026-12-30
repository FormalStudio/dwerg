//! `org.dwerg.Asks`: what the portal asks the user for an app. The portal draws nothing itself, and what it asks here is in
//! the shell's dialog for everything that asks. Nobody else on the bus is let in: a dialog says which app asks, and that has
//! to be true.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use async_channel::Sender;
use futures_lite::future;
use zbus::{Connection, fdo, interface, message::Header, names::BusName, zvariant::Type};

use super::{Answer, Asker, Check, Field, Keys, Kind, List, Question, Row, Who, leaves};
use crate::{apps, bus::wait_for};

/// Who has it on the bus, which is the shell.
pub const NAME: &str = "org.dwerg.Asks";
const PATH: &str = "/org/dwerg/Asks";
/// Who may ask.
const PORTAL: &str = "org.freedesktop.impl.portal.desktop.dwerg";

/// One to choose: its name for the portal, what it is called, and its icon. One without the second is an installed app.
type Choice = (String, String, String);

/// The question as the portal puts it. Its own type for this has the same members.
#[derive(Debug, Default, serde::Deserialize, Type)]
struct Asked {
    app_id: String,
    title: String,
    message: String,
    note: String,
    icon: String,
    yes: String,
    no: String,
    lists: Vec<(String, Vec<Choice>, i32)>,
    fields: Vec<(String, String)>,
    checks: Vec<(String, bool)>,
    keys: Vec<(String, String)>,
}

/// The answer to that, with one for each.
#[derive(Debug, Default, serde::Serialize, Type)]
struct Said {
    is_yes: bool,
    lists: Vec<String>,
    fields: Vec<String>,
    checks: Vec<bool>,
    keys: Vec<String>,
}

struct Asks {
    asker: Asker,
    /// The open ones by the names that the portal has for them. Each hears of others to choose from, or that nobody wants an
    /// answer any more.
    current: Mutex<HashMap<String, Sender<Option<Vec<Row>>>>>,
}

/// The installed apps, which are read for each question: there are few of those.
async fn installed() -> apps::Apps {
    let (says, said) = async_channel::bounded(1);
    let reads = move || {
        let variable = |name: &str| std::env::var(name).ok();
        says.try_send(apps::Apps::read(&apps::folders(variable), &apps::Session::new(variable))).ok();
    };
    if std::thread::Builder::new().name("apps".into()).spawn(reads).is_err() {
        return apps::Apps::default();
    }
    said.recv().await.unwrap_or_default()
}

/// Without those that are not installed any more.
fn rows(choices: Vec<Choice>, installed: &apps::Apps) -> Vec<Row> {
    let row = |(id, label, icon): Choice| {
        if !label.is_empty() {
            return Some(Row { id, label, icon });
        }
        let app = installed.get(id.trim_end_matches(".desktop"))?;
        Some(Row { id, label: app.name.clone(), icon: app.icon.clone() })
    };
    choices.into_iter().filter_map(row).collect()
}

fn question(asked: Asked, installed: &apps::Apps) -> Question {
    let caller = Some(asked.app_id.clone()).filter(|id| !id.is_empty());
    let app = installed.of_window(&asked.app_id);
    let who = match app {
        Some(app) => Who { name: app.name.clone(), icon: app.icon.clone() },
        None => Who { name: asked.app_id, icon: String::new() },
    };
    let list = |(label, choices, taken): (String, Vec<Choice>, i32)| {
        let wanted = usize::try_from(taken).ok().and_then(|at| choices.get(at)).map(|(id, ..)| id.clone());
        let rows = rows(choices, installed);
        let taken = wanted.and_then(|wanted| rows.iter().position(|row| row.id == wanted));
        List { label, rows, taken }
    };
    Question {
        kind: Kind::Portal,
        caller,
        app: Some(who),
        icon: asked.icon,
        title: asked.title,
        message: asked.message,
        note: Some(asked.note).filter(|note| !note.is_empty()),
        lists: asked.lists.into_iter().map(list).collect(),
        fields: asked.fields.into_iter().map(|(label, value)| Field { label, value, hidden: false }).collect(),
        checks: asked.checks.into_iter().map(|(label, on)| Check { label, on }).collect(),
        keys: asked.keys.into_iter().map(|(label, value)| Keys { label, value }).collect(),
        choices: vec![asked.yes],
        cancel: Some(asked.no),
        ..Question::default()
    }
}

/// What the user has said to a question with these lists.
fn said(answer: Answer, lists: &[List]) -> Said {
    let taken = |(list, taken): (&List, Option<usize>)| Some(list.rows.get(taken?)?.id.clone());
    let taken: Option<Vec<_>> = lists.iter().zip(answer.lists).map(taken).collect();
    // The dialog gives no yes before something of each is taken.
    let Some(lists) = taken.filter(|taken| taken.len() == lists.len()) else { return Said::default() };
    Said {
        is_yes: true,
        lists,
        fields: answer.values.into_iter().map(|value| value.to_string()).collect(),
        checks: answer.checks,
        keys: answer.keys,
    }
}

impl Asks {
    fn current(&self) -> MutexGuard<'_, HashMap<String, Sender<Option<Vec<Row>>>>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn only_portal(&self, bus: &Connection, header: &Header<'_>) -> fdo::Result<()> {
        let portal = BusName::try_from(PORTAL).map_err(zbus::Error::from)?;
        let owner = fdo::DBusProxy::new(bus).await?.get_name_owner(portal).await?;
        match header.sender() {
            Some(sender) if *sender == *owner => Ok(()),
            _ => Err(fdo::Error::AccessDenied("only the portal asks for apps".into())),
        }
    }
}

#[interface(name = "org.dwerg.Asks")]
impl Asks {
    async fn ask(
        &self,
        id: String,
        question: Asked,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Said> {
        self.only_portal(bus, &header).await?;
        let who = header.sender().ok_or_else(|| fdo::Error::Failed("nobody has sent this".into()))?;
        let mut question = self::question(question, &installed().await);
        let mut pending = self.asker.ask(question.clone());
        let (tells, news) = async_channel::unbounded();
        self.current().insert(id.clone(), tells);
        let answered = async {
            loop {
                let answer = async { Ok(pending.answer().await) };
                let news = async { Err(news.recv().await.ok().flatten()) };
                match future::or(answer, news).await {
                    Ok(answer) => return answer.map(|answer| said(answer, &question.lists)),
                    // The dialog stays, with others in it.
                    Err(Some(rows)) => {
                        if let Some(list) = question.lists.first_mut() {
                            (list.rows, list.taken) = (rows, None);
                        }
                        question.replaces = Some(pending.id);
                        let new = self.asker.ask(question.clone());
                        // To drop the one before is to take it back, and the dialog has the new one by then.
                        drop(std::mem::replace(&mut pending, new));
                    }
                    Err(None) => return None,
                }
            }
        };
        let left = async {
            leaves(bus, who).await;
            None
        };
        let said = future::or(answered, left).await;
        self.current().remove(&id);
        Ok(said.unwrap_or_default())
    }

    async fn update(
        &self,
        id: String,
        rows: Vec<Choice>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.only_portal(bus, &header).await?;
        let rows = self::rows(rows, &installed().await);
        self.current().get(&id).into_iter().for_each(|current| _ = current.try_send(Some(rows.clone())));
        Ok(())
    }

    async fn close(
        &self,
        id: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.only_portal(bus, &header).await?;
        self.current().get(&id).into_iter().for_each(|current| _ = current.try_send(None));
        Ok(())
    }
}

/// Asks what the portal wants to know from now on, for as long as the connection is there.
pub async fn serve(bus: &Connection, asker: &Asker) -> zbus::Result<()> {
    bus.object_server().at(PATH, Asks { asker: asker.clone(), current: Mutex::default() }).await?;
    wait_for(bus, NAME).await
}

//! The way to the shell, which has the dialogs. It takes questions from this process alone, says in each which app asks, and
//! shows one at a time.

use std::collections::HashMap;

use zbus::{
    Connection, ObjectServer, proxy,
    zvariant::{ObjectPath, OwnedValue, Type},
};

use crate::request::{End, option, until_closed};

/// One of several: its name for who asks, what it is called, and its icon. Without the second it is an installed app.
pub(crate) type Row = (String, String, String);

/// What the user is asked, in the order of its members on the bus.
#[derive(Clone, Debug, Default, serde::Serialize, Type)]
pub(crate) struct Question {
    pub app_id: String,
    pub title: String,
    pub message: String,
    /// Something to be careful about.
    pub note: String,
    pub icon: String,
    /// The two buttons.
    pub yes: String,
    pub no: String,
    /// Of each the user takes one: what it is of, those, and which is taken at first, or -1.
    pub lists: Vec<(String, Vec<Row>, i32)>,
    /// Something to write, and what is written at first.
    pub fields: Vec<(String, String)>,
    pub checks: Vec<(String, bool)>,
    /// Keys to press: what they are for, and which at first, as in `Ctrl+Shift+space`.
    pub keys: Vec<(String, String)>,
}

/// What the user says to that, with one for each.
#[derive(Clone, Debug, Default, serde::Deserialize, Type)]
pub(crate) struct Answer {
    pub is_yes: bool,
    /// The name of the one that was taken.
    pub lists: Vec<String>,
    pub fields: Vec<String>,
    pub checks: Vec<bool>,
    pub keys: Vec<String>,
}

#[proxy(
    interface = "org.dwerg.Asks",
    default_service = "org.dwerg.Asks",
    default_path = "/org/dwerg/Asks",
    gen_blocking = false
)]
trait Shell {
    /// Returns once the user has answered.
    fn ask(&self, id: &str, question: &Question) -> zbus::Result<Answer>;
    /// Others to choose from in the first list of a question that is open.
    fn update(&self, id: &str, rows: &[Row]) -> zbus::Result<()>;
    /// Nobody wants the answer any more.
    fn close(&self, id: &str) -> zbus::Result<()>;
}

/// Asks the user, by an id that no other question has.
pub(crate) async fn ask(bus: &Connection, id: &str, question: &Question) -> Result<Answer, End> {
    let answer = async { ShellProxy::new(bus).await?.ask(id, question).await };
    match answer.await {
        Ok(answer) if answer.is_yes => Ok(answer),
        Ok(_) => Err(End::Cancelled),
        Err(error) => {
            tracing::error!("the user is not asked: {error}");
            Err(End::Failed)
        }
    }
}

/// The same for as long as the app has not taken its question back.
pub(crate) async fn ask_for(
    server: &ObjectServer,
    bus: &Connection,
    handle: &ObjectPath<'_>,
    question: &Question,
) -> zbus::Result<Result<Answer, End>> {
    let asks = async { Some(ask(bus, handle, question).await) };
    let answer = until_closed(server, handle, asks).await?;
    if answer.is_none() {
        ShellProxy::new(bus).await?.close(handle).await?;
    }
    Ok(answer.unwrap_or(Err(End::Cancelled)))
}

pub(crate) async fn update(bus: &Connection, handle: &ObjectPath<'_>, rows: &[Row]) -> zbus::Result<()> {
    ShellProxy::new(bus).await?.update(handle, rows).await
}

/// A text among the options, or nothing.
pub(crate) fn text(options: &HashMap<String, OwnedValue>, key: &str) -> String {
    option::<&str>(options, key).unwrap_or_default().to_owned()
}

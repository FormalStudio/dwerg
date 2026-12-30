//! The way to the shell, which has the dialogs. It takes questions from this process alone, says in each which app asks, and
//! shows one at a time.

use std::collections::HashMap;

use zbus::{
    Connection, Message, ObjectServer,
    zvariant::{DynamicType, ObjectPath, OwnedValue, Type},
};

use crate::request::{Caller, End, option, until_closed};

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

/// Its interface, which it has under a name of its own.
const ASKS: &str = "org.dwerg.Asks";

async fn call(bus: &Connection, method: &str, body: &(impl serde::Serialize + DynamicType)) -> zbus::Result<Message> {
    dwerg_calls::call(bus, ASKS, ["/org/dwerg/Asks", ASKS, method], body).await
}

/// Asks the user, by an id that no other question has.
pub(crate) async fn ask(bus: &Connection, id: &str, question: &Question) -> Result<Answer, End> {
    let answer = async { call(bus, "Ask", &(id, question)).await?.body().deserialize::<Answer>() };
    match answer.await {
        Ok(answer) if answer.is_yes => Ok(answer),
        Ok(_) => Err(End::Cancelled),
        Err(error) => {
            tracing::error!("nobody knows what the user says: {error}");
            // It can still be open, for an answer that nobody waits for.
            call(bus, "Close", &(id,)).await.ok();
            Err(End::Failed)
        }
    }
}

/// The same for as long as the app has not taken its question back.
pub(crate) async fn ask_for(
    server: &ObjectServer,
    bus: &Connection,
    caller: Caller,
    handle: &ObjectPath<'_>,
    question: &Question,
) -> zbus::Result<Result<Answer, End>> {
    let asks = async { Some(ask(bus, handle, question).await) };
    let answer = until_closed(server, caller, handle, asks).await?;
    if answer.is_none() {
        call(bus, "Close", &(handle.as_str(),)).await?;
    }
    Ok(answer.unwrap_or(Err(End::Cancelled)))
}

/// Others to choose from in the first list of a question that is open.
pub(crate) async fn update(bus: &Connection, handle: &ObjectPath<'_>, rows: &[Row]) -> zbus::Result<()> {
    call(bus, "Update", &(handle.as_str(), rows)).await.map(drop)
}

/// A text among the options, or nothing.
pub(crate) fn text(options: &HashMap<String, OwnedValue>, key: &str) -> String {
    option::<&str>(options, key).unwrap_or_default().to_owned()
}

//! Calls on a bus whose answer decides something, such as who may ask or what the user said. Must never return what
//! somebody else has said in the place of the one that was asked.
//!
//! `dbus-daemon` hands on a reply that nobody asked for, and zbus takes any reply with the number of the call for the answer.
//! The numbers are counted up by one, so any program on the bus can guess the next. The bus writes who has sent a message
//! into it, and that is compared here. A forged reply uses the call up: it fails then, and nobody is let in by it.
#![warn(missing_docs)]

use serde::Serialize;
use zbus::{
    Connection, Error, Message, Result,
    fdo::ConnectionCredentials,
    names::{OwnedUniqueName, UniqueName},
    zvariant::DynamicType,
};

/// The bus itself, which has this as its unique name as well.
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const NO_OWNER: &str = "org.freedesktop.DBus.Error.NameHasNoOwner";

/// Asks one connection, and takes the answer from that one only. The bus answers for one that has gone.
async fn ask(
    bus: &Connection,
    who: &UniqueName<'_>,
    [path, interface, method]: [&str; 3],
    body: &(impl Serialize + DynamicType),
) -> Result<Message> {
    let answer = bus.call_method(Some(who.as_str()), path, Some(interface), method, body).await;
    let is_from = |reply: &Message, of: &str| reply.header().sender().is_some_and(|sender| sender.as_str() == of);
    let is_theirs = match &answer {
        Ok(reply) => is_from(reply, who),
        Err(Error::MethodError(_, _, reply)) => is_from(reply, who) || is_from(reply, BUS),
        // Nobody has sent these.
        Err(_) => true,
    };
    if is_theirs { answer } else { Err(Error::Failure(format!("somebody else has answered {method}"))) }
}

async fn ask_bus(bus: &Connection, method: &str, body: &(impl Serialize + DynamicType)) -> Result<Message> {
    ask(bus, &UniqueName::try_from(BUS)?, [BUS_PATH, BUS, method], body).await
}

/// Who has a name now, or nobody.
pub async fn owner(bus: &Connection, name: &str) -> Result<Option<OwnedUniqueName>> {
    match ask_bus(bus, "GetNameOwner", &(name,)).await {
        Ok(reply) => Ok(Some(reply.body().deserialize()?)),
        Err(Error::MethodError(error, ..)) if error.as_str() == NO_OWNER => Ok(None),
        Err(error) => Err(error),
    }
}

/// What the bus knows of the process behind a connection.
pub async fn credentials(bus: &Connection, who: &UniqueName<'_>) -> Result<ConnectionCredentials> {
    ask_bus(bus, "GetConnectionCredentials", &(who,)).await?.body().deserialize()
}

/// Calls a method, given as its path, interface and name, of whoever has a name. The bus starts who can have it when nobody
/// does. The sender of the reply is who had the name.
pub async fn call(
    bus: &Connection,
    name: &str,
    method: [&str; 3],
    body: &(impl Serialize + DynamicType),
) -> Result<Message> {
    let who = match owner(bus, name).await? {
        Some(who) => who,
        None => {
            ask_bus(bus, "StartServiceByName", &(name, 0_u32)).await?;
            owner(bus, name).await?.ok_or_else(|| Error::Failure(format!("nobody has {name}")))?
        }
    };
    ask(bus, &who, method, body).await
}

/// Whether a message is from who has a name now, which it is not when nobody knows. A signal can be sent to one connection
/// alone, past what that listens for.
pub async fn is_from(bus: &Connection, message: &Message, name: &str) -> bool {
    let owner = owner(bus, name).await.ok().flatten();
    owner.is_some_and(|owner| message.header().sender().is_some_and(|sender| *sender == *owner))
}

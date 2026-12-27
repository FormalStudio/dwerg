//! What the user's keyring keeps, by its service on the bus: <https://specifications.freedesktop.org/secret-service/latest/>.

use std::collections::HashMap;

use futures_lite::StreamExt;
use serde::de::DeserializeOwned;
use zbus::{
    Connection, MatchRule, MessageStream,
    message::Type,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Type as Signature, Value},
};

const NAME: &str = "org.freedesktop.secrets";
const SERVICE: &str = "/org/freedesktop/secrets";
/// The one that opens with the session.
const DEFAULT: &str = "/org/freedesktop/secrets/aliases/default";

/// A secret of an app, by what `libsecret` finds it.
pub(crate) struct Entry {
    pub schema: &'static str,
    pub attribute: (&'static str, &'static str),
    /// What it is called in the program for passwords.
    pub label: &'static str,
}

impl Entry {
    fn attributes(&self) -> HashMap<&str, &str> {
        HashMap::from([("xdg:schema", self.schema), self.attribute])
    }
}

/// The session, the parameters of its cipher, the secret and what kind of text it is.
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// What the keyring has, as long as that is not locked: this never asks the user for a password.
pub(crate) async fn load(bus: &Connection, entry: &Entry) -> zbus::Result<Option<String>> {
    let (open, _) = search(bus, entry).await?;
    let Some(item) = open.into_iter().next() else { return Ok(None) };
    let session = session(bus).await?;
    let secret = call::<_, (Secret,)>(bus, &item, "Item", "GetSecret", &(&session,)).await;
    close(bus, &session).await;
    let ((_, _, secret, _),) = secret?;
    Ok(String::from_utf8(secret).ok())
}

/// Has the user open the keyring when the secret is locked in it. Whether the user did not refuse.
pub(crate) async fn open(bus: &Connection, entry: &Entry) -> zbus::Result<bool> {
    let (open, locked) = search(bus, entry).await?;
    match locked.first() {
        Some(item) if open.is_empty() => unlock(bus, item).await,
        _ => Ok(true),
    }
}

/// Keeps a secret, in place of the one before. A keyring that is locked asks the user for its password.
pub(crate) async fn save(bus: &Connection, entry: &Entry, secret: &str) -> zbus::Result<()> {
    let keyring = ObjectPath::from_static_str_unchecked(DEFAULT);
    if !unlock(bus, &keyring).await? {
        return Err(zbus::Error::Failure("it stays locked".into()));
    }
    let session = session(bus).await?;
    let about = HashMap::from([
        ("org.freedesktop.Secret.Item.Label", Value::from(entry.label)),
        ("org.freedesktop.Secret.Item.Attributes", Value::from(entry.attributes())),
    ]);
    let secret = (&session, Vec::<u8>::new(), secret.as_bytes(), "text/plain");
    let made = call(bus, DEFAULT, "Collection", "CreateItem", &(about, secret, true)).await;
    close(bus, &session).await;
    let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = made?;
    if ask(bus, &prompt).await? { Ok(()) } else { Err(zbus::Error::Failure("the user does not allow it".into())) }
}

/// Where the secret is, and where it is locked.
async fn search(bus: &Connection, entry: &Entry) -> zbus::Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
    call(bus, SERVICE, "Service", "SearchItems", &(entry.attributes(),)).await
}

/// Whether it is open now.
async fn unlock(bus: &Connection, what: &ObjectPath<'_>) -> zbus::Result<bool> {
    let (open, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
        call(bus, SERVICE, "Service", "Unlock", &(&[what][..],)).await?;
    Ok(!open.is_empty() || prompt.as_str() != "/" && ask(bus, &prompt).await?)
}

/// Has the keyring ask the user, if it wants to. Whether the user did not refuse.
async fn ask(bus: &Connection, prompt: &OwnedObjectPath) -> zbus::Result<bool> {
    if prompt.as_str() == "/" {
        return Ok(true);
    }
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(NAME)?
        .path(prompt.as_ref())?
        .interface("org.freedesktop.Secret.Prompt")?
        .member("Completed")?
        .build();
    let mut answers = MessageStream::for_match_rule(rule, bus, None).await?;
    call::<_, ()>(bus, prompt, "Prompt", "Prompt", &("",)).await?;
    let Some(answer) = answers.next().await else { return Ok(false) };
    let (is_refused, _): (bool, OwnedValue) = answer?.body().deserialize()?;
    Ok(!is_refused)
}

/// Secrets go over the bus as they are, which nobody but the user reads.
async fn session(bus: &Connection) -> zbus::Result<OwnedObjectPath> {
    let (_, session): (OwnedValue, OwnedObjectPath) =
        call(bus, SERVICE, "Service", "OpenSession", &("plain", Value::from(""))).await?;
    Ok(session)
}

async fn close(bus: &Connection, session: &OwnedObjectPath) {
    if let Err(error) = call::<_, ()>(bus, session, "Session", "Close", &()).await {
        tracing::debug!("the keyring's session stays open: {error}");
    }
}

async fn call<B, T>(bus: &Connection, at: &str, interface: &str, method: &str, body: &B) -> zbus::Result<T>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    T: DeserializeOwned + Signature,
{
    let interface = format!("org.freedesktop.Secret.{interface}");
    let answer = bus.call_method(Some(NAME), at, Some(&*interface), method, body).await?;
    answer.body().deserialize()
}

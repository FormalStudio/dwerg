//! What a question to the portal has in common with the others: it can be taken back, and it has an end.

use std::{collections::HashMap, future::Future};

use async_channel::{Receiver, Sender};
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    names::UniqueName,
    zvariant::{ObjectPath, OwnedValue, Value},
};

/// Who asks on behalf of apps.
pub(crate) const FRONTEND: &str = "org.freedesktop.portal.Desktop";

/// The connection that had the frontend's name when it asked for something. What is made for that answers nobody else, also
/// not who has the name after it.
#[derive(Clone, Debug)]
pub(crate) struct Caller(UniqueName<'static>);

impl Caller {
    pub fn only(&self, header: &Header<'_>) -> fdo::Result<()> {
        match header.sender() {
            Some(sender) if *sender == self.0 => Ok(()),
            _ => Err(fdo::Error::AccessDenied("it was made for somebody else".into())),
        }
    }

    /// Whether it still has the frontend's name.
    pub async fn is_frontend(&self, bus: &Connection) -> zbus::Result<bool> {
        Ok(dwerg_calls::owner(bus, FRONTEND).await?.is_some_and(|owner| *owner == self.0))
    }
}

/// Lets only the frontend through. It says which app asks and what that was allowed before, which any other program could
/// say of itself. Every method of the backend begins with this, and those of what it makes with [`Caller::only`].
pub(crate) async fn only_frontend(bus: &Connection, header: &Header<'_>) -> fdo::Result<Caller> {
    let refused = || fdo::Error::AccessDenied("apps ask the frontend of the portal".into());
    let caller = Caller(header.sender().ok_or_else(refused)?.to_owned());
    if caller.is_frontend(bus).await? { Ok(caller) } else { Err(refused()) }
}

/// What the frontend is told beside the number of an answer.
pub(crate) type Results = HashMap<String, OwnedValue>;

/// How a question ended, as `org.freedesktop.portal.Request` counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Done = 0,
    /// The user said no.
    Cancelled = 1,
    Failed = 2,
}

impl End {
    /// Without anything to say.
    pub fn alone(self) -> (u32, Results) {
        (self as u32, Results::new())
    }
}

/// An answer with these.
pub(crate) fn done<const N: usize>(results: [(&str, Value<'_>); N]) -> zbus::Result<(u32, Results)> {
    let owned = results.into_iter().map(|(key, value)| Ok((key.to_owned(), value.try_to_owned()?)));
    Ok((End::Done as u32, owned.collect::<zbus::zvariant::Result<_>>()?))
}

/// One of the options that came with a question.
pub(crate) fn option<'a, T: TryFrom<&'a Value<'a>>>(options: &'a HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    T::try_from(&**options.get(key)?).ok()
}

struct Request {
    caller: Caller,
    closes: Sender<()>,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.caller.only(&header)?;
        self.closes.close();
        Ok(())
    }
}

/// Goes on with something for as long as the app has not taken its question back.
pub(crate) async fn until_closed<T>(
    server: &ObjectServer,
    caller: Caller,
    handle: &ObjectPath<'_>,
    does: impl Future<Output = Option<T>>,
) -> zbus::Result<Option<T>> {
    let (closes, closed): (_, Receiver<()>) = async_channel::bounded(1);
    server.at(handle, Request { caller, closes }).await?;
    let is_closed = async {
        closed.recv().await.ok();
        None
    };
    let done = futures_lite::future::or(does, is_closed).await;
    server.remove::<Request, _>(handle).await?;
    Ok(done)
}

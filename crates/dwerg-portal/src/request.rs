//! What a question to the portal has in common with the others: it can be taken back, and it has an end.

use std::{collections::HashMap, future::Future};

use async_channel::{Receiver, Sender};
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    zvariant::{ObjectPath, OwnedValue, Value},
};

/// Who asks on behalf of apps.
pub(crate) const FRONTEND: &str = "org.freedesktop.portal.Desktop";

/// Lets only the frontend through. It says which app asks and what that was allowed before, which any other program could
/// say of itself.
pub(crate) async fn only_frontend(bus: &Connection, header: &Header<'_>) -> fdo::Result<()> {
    let name = FRONTEND.try_into().map_err(zbus::Error::from)?;
    let owner = fdo::DBusProxy::new(bus).await?.get_name_owner(name).await?;
    match header.sender() {
        Some(sender) if *sender == *owner => Ok(()),
        _ => Err(fdo::Error::AccessDenied("apps ask the frontend of the portal".into())),
    }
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

struct Request(Sender<()>);

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self) {
        self.0.close();
    }
}

/// Goes on with something for as long as the app has not taken its question back.
pub(crate) async fn until_closed<T>(
    server: &ObjectServer,
    handle: &ObjectPath<'_>,
    does: impl Future<Output = Option<T>>,
) -> zbus::Result<Option<T>> {
    let (closes, closed): (_, Receiver<()>) = async_channel::bounded(1);
    server.at(handle, Request(closes)).await?;
    let is_closed = async {
        closed.recv().await.ok();
        None
    };
    let done = futures_lite::future::or(does, is_closed).await;
    server.remove::<Request, _>(handle).await?;
    Ok(done)
}

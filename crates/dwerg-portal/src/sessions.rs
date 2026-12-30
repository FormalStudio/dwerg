//! What apps have open here for a while, each by the path that the frontend gave it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use zbus::{
    Connection, ObjectServer, export::ordered_stream::OrderedStreamExt, fdo, interface, message::Header,
    object_server::SignalEmitter, zvariant::OwnedObjectPath,
};

use crate::request::{Caller, FRONTEND};

/// All of one kind. What a session is of ends when it is dropped.
pub(crate) struct Sessions<S>(Arc<Mutex<HashMap<OwnedObjectPath, S>>>);

impl<S> Clone for Sessions<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S> Default for Sessions<S> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

/// A session of an app, which the frontend closes when that goes.
struct Object<S> {
    caller: Caller,
    path: OwnedObjectPath,
    sessions: Sessions<S>,
}

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl<S: Send + 'static> Object<S> {
    async fn close(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.caller.only(&header)?;
        // What it is of ends here and not later.
        let session = self.sessions.lock().remove(&self.path);
        drop(session);
        server.remove::<Self, _>(&self.path).await?;
        Ok(())
    }

    #[zbus(signal)]
    async fn closed(to: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

impl<S: Send + 'static> Sessions<S> {
    pub fn lock(&self) -> MutexGuard<'_, HashMap<OwnedObjectPath, S>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Begins one. False when there is something at that path.
    pub async fn create(
        &self,
        server: &ObjectServer,
        caller: Caller,
        path: OwnedObjectPath,
        session: S,
    ) -> zbus::Result<bool> {
        let is_new = server.at(&path, Object { caller, path: path.clone(), sessions: self.clone() }).await?;
        if is_new {
            self.lock().insert(path, session);
        }
        Ok(is_new)
    }

    /// Ends one that the app has not ended, and tells it.
    pub async fn close(&self, bus: &Connection, path: &OwnedObjectPath) {
        let session = self.lock().remove(path);
        // The frontend has closed it already.
        if session.is_none() {
            return;
        }
        drop(session);
        let told = async {
            Object::<S>::closed(&SignalEmitter::new(bus, path)?).await?;
            bus.object_server().remove::<Object<S>, _>(path).await
        };
        if let Err(error) = told.await {
            tracing::error!("an app is not told that its session is over: {error}");
        }
    }

    /// Ends everything whenever the frontend goes, which is the one that would tell of the end of an app.
    pub async fn follow_frontend(self, bus: Connection) {
        let ends = async {
            let names = fdo::DBusProxy::new(&bus).await?;
            let mut changes = names.receive_name_owner_changed_with_args(&[(0, FRONTEND)]).await?;
            while let Some(change) = changes.next().await {
                if change.args()?.old_owner.is_none() {
                    continue;
                }
                let all = std::mem::take(&mut *self.lock());
                for path in all.keys() {
                    bus.object_server().remove::<Object<S>, _>(path).await?;
                }
            }
            zbus::Result::Ok(())
        };
        if let Err(error) = ends.await {
            tracing::error!("sessions do not end with the frontend: {error}");
        }
    }
}

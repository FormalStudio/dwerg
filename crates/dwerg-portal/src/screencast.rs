//! `org.freedesktop.impl.portal.ScreenCast`: an app follows displays and windows. What the user is asked is the shell's, and
//! the pictures are [`cast`](crate::cast)'s.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_channel::Receiver;
use zbus::{
    Connection, ObjectServer,
    export::ordered_stream::OrderedStreamExt,
    fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Structure, Value},
};

use crate::{
    cast::{Cast, Event, Known, Node, Pointer, Wish, Yes},
    request::{End, FRONTEND, Results, done, only_frontend, option, until_closed},
    session,
};

/// The types of sources: displays and windows.
const DISPLAY: u32 = 1;
const WINDOW: u32 = 2;

/// Who wrote what is to be restored, and how.
const VENDOR: &str = "dwerg";
const FORMAT: u32 = 3;

/// How long the frontend keeps what is to be restored: not at all, while the app runs, and until the user takes it back.
const FORGOTTEN: u32 = 0;
const WHILE_IT_RUNS: u32 = 1;
const LASTING: u32 = 2;

/// What an app asked for so far, and what it has.
struct Session {
    app_id: String,
    wish: Wish,
    /// What the app asks for, and what it had until now.
    persists: u32,
    persisted: u32,
    cast: Option<Cast>,
}

type Sessions = Arc<Mutex<HashMap<OwnedObjectPath, Session>>>;

fn lock(sessions: &Sessions) -> MutexGuard<'_, HashMap<OwnedObjectPath, Session>> {
    sessions.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct ScreenCast {
    sessions: Sessions,
}

/// A session of an app, which the frontend closes when that goes.
struct Object {
    path: OwnedObjectPath,
    sessions: Sessions,
}

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl Object {
    async fn close(&self, #[zbus(object_server)] server: &ObjectServer) -> fdo::Result<()> {
        // Its streams end here and not later.
        let session = lock(&self.sessions).remove(&self.path);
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

/// Waits for the end of a cast that nobody asked to end, and tells the app.
async fn watch(bus: Connection, sessions: Sessions, path: OwnedObjectPath, events: Receiver<Event>) {
    while events.recv().await.is_ok_and(|event| event != Event::Ended) {}
    let session = lock(&sessions).remove(&path);
    // The frontend has closed it already.
    if session.is_none() {
        return;
    }
    let told = async {
        Object::closed(&SignalEmitter::new(&bus, &path)?).await?;
        bus.object_server().remove::<Object, _>(&path).await
    };
    if let Err(error) = told.await {
        tracing::error!("an app is not told that its cast is over: {error}");
    }
}

impl ScreenCast {
    /// Ends everything whenever the frontend goes, which is the one that would tell of the end of an app.
    pub async fn follow_frontend(self, bus: Connection) {
        let ends = async {
            let names = fdo::DBusProxy::new(&bus).await?;
            let mut changes = names.receive_name_owner_changed_with_args(&[(0, FRONTEND)]).await?;
            while let Some(change) = changes.next().await {
                if change.args()?.old_owner.is_none() {
                    continue;
                }
                let all = std::mem::take(&mut *lock(&self.sessions));
                for path in all.keys() {
                    bus.object_server().remove::<Object, _>(path).await?;
                }
            }
            zbus::Result::Ok(())
        };
        if let Err(error) = ends.await {
            tracing::error!("casts do not end with the frontend: {error}");
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn create_session(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let object = Object { path: session_handle.clone(), sessions: self.sessions.clone() };
        if !server.at(&session_handle, object).await? {
            return Ok(End::Failed.alone());
        }
        let wish = Wish { app_id: app_id.clone(), ..Wish::default() };
        let id = session_handle.to_string();
        lock(&self.sessions)
            .insert(session_handle, Session { app_id, wish, persists: FORGOTTEN, persisted: FORGOTTEN, cast: None });
        Ok(done([("session_id", id.into())])?)
    }

    async fn select_sources(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let mut sessions = lock(&self.sessions);
        let Some(session) = sessions.get_mut(&session_handle) else { return Ok(End::Failed.alone()) };
        let types = option(&options, "types").unwrap_or(DISPLAY);
        let wish = &mut session.wish;
        (wish.displays, wish.windows) = (types & DISPLAY != 0, types & WINDOW != 0);
        wish.several = option(&options, "multiple").unwrap_or(false);
        wish.pointer = match option(&options, "cursor_mode").unwrap_or(1_u32) {
            2 => Pointer::Drawn,
            4 => Pointer::Told,
            _ => Pointer::Hidden,
        };
        session.persists = option(&options, "persist_mode").unwrap_or(FORGOTTEN).min(LASTING);
        wish.lasts = session.persists == LASTING;
        let before = options.get("restore_data").and_then(|data| restored(data, &session.app_id));
        (session.persisted, wish.known) = before.unwrap_or_default();
        Ok(End::Done.alone())
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn start(
        &self,
        handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let (tells, events) = async_channel::unbounded();
        let (asked, before) = {
            let mut sessions = lock(&self.sessions);
            let Some(session) = sessions.get_mut(&session_handle).filter(|session| session.cast.is_none()) else {
                return Ok(End::Failed.alone());
            };
            let started = session::connect().map(|(connection, _)| connection).map_err(|error| error.to_string());
            let tell = move |event| drop(tells.try_send(event));
            let started = started.and_then(|connection| {
                Cast::start(connection, session.wish.clone(), tell).map_err(|error| error.to_string())
            });
            match started {
                Ok(cast) => session.cast = Some(cast),
                Err(error) => {
                    tracing::error!("nothing is cast: {error}");
                    return Ok(End::Failed.alone());
                }
            }
            (session.persists, session.persisted)
        };
        let event = until_closed(server, &handle, async { events.recv().await.ok() }).await?;
        let Some(Event::Started(nodes, yes)) = event else {
            // It can be asked for once more in the same session.
            let cast = lock(&self.sessions).get_mut(&session_handle).and_then(|session| session.cast.take());
            drop(cast);
            return Ok(if event == Some(Event::Ended) { End::Failed } else { End::Cancelled }.alone());
        };
        let app_id = lock(&self.sessions).get(&session_handle).map(|session| session.app_id.clone());
        // The app went while the user looked.
        let Some(app_id) = app_id else { return Ok(End::Failed.alone()) };
        let watch = watch(bus.clone(), self.sessions.clone(), session_handle, events);
        bus.executor().spawn(watch, "the end of a cast").detach();
        let streams: Vec<_> = nodes.iter().map(stream).collect();
        // Only the user makes it last, and not by saying nothing: what was not asked again lasts as long as it did.
        let persists = asked.min(match yes {
            Yes::Remembered => LASTING,
            Yes::Unasked => before,
            _ => WHILE_IT_RUNS,
        });
        if persists == FORGOTTEN {
            return Ok(done([("streams", streams.into()), ("persist_mode", persists.into())])?);
        }
        let restore = (VENDOR, FORMAT, to_restore(&app_id, persists, &nodes));
        Ok(done([("streams", streams.into()), ("persist_mode", persists.into()), ("restore_data", restore.into())])?)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn available_source_types(&self) -> u32 {
        DISPLAY | WINDOW
    }

    /// Hidden, drawn and told.
    #[zbus(property(emits_changed_signal = "const"))]
    fn available_cursor_modes(&self) -> u32 {
        1 | 2 | 4
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

/// A stream as an app is told of it.
fn stream(node: &Node) -> (u32, HashMap<&'static str, Value<'static>>) {
    let mut about = HashMap::from([("size", Value::from(node.logical))]);
    let source = match &node.known {
        Known::Display { .. } => DISPLAY,
        Known::Window { .. } => WINDOW,
    };
    about.insert("source_type", source.into());
    if let Some(at) = node.at {
        about.insert("position", at.into());
    }
    (node.id, about)
}

/// What the frontend keeps for the app and gives back with the next question: whose it is, how long, and what it was of.
fn to_restore(app_id: &str, persists: u32, nodes: &[Node]) -> Value<'static> {
    let all: Vec<(String, String, String, String, String)> = nodes
        .iter()
        .map(|node| match node.known.clone() {
            Known::Display { make, model, serial, connector } => ("display".into(), make, model, serial, connector),
            Known::Window { identifier, app_id } => ("window".into(), identifier, app_id, String::new(), String::new()),
        })
        .collect();
    (app_id.to_owned(), persists, all).into()
}

/// How long the app was allowed something and what, if this is from here and from this app.
fn restored(data: &OwnedValue, app_id: &str) -> Option<(u32, Vec<Known>)> {
    let data = Structure::try_from(data.try_clone().ok()?).ok()?;
    let (vendor, format, what) = <(String, u32, OwnedValue)>::try_from(data).ok()?;
    if (vendor.as_str(), format) != (VENDOR, FORMAT) {
        return None;
    }
    // It is a value of any type there.
    let what = match Value::from(what) {
        Value::Value(own) => *own,
        own => own,
    };
    let what = Structure::try_from(what).ok()?;
    let (whose, persists, all) = <(String, u32, Vec<(String, String, String, String, String)>)>::try_from(what).ok()?;
    let known = |(kind, first, second, third, fourth): (String, String, String, String, String)| match kind.as_str() {
        "display" => Some(Known::Display { make: first, model: second, serial: third, connector: fourth }),
        "window" => Some(Known::Window { identifier: first, app_id: second }),
        _ => None,
    };
    if whose != app_id {
        return None;
    }
    Some((persists, all.into_iter().map(known).collect::<Option<_>>()?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn what_was_allowed_is_restored_for_that_app_alone() {
        let display =
            Known::Display { make: "Dell".into(), model: "U2723".into(), serial: "a".into(), connector: "DP-1".into() };
        let window = Known::Window { identifier: "x1".into(), app_id: "org.app".into() };
        let node = |known: &Known| Node { id: 1, size: (1, 1), logical: (1, 1), at: None, known: known.clone() };
        let nodes = [node(&display), node(&window)];
        let written = |vendor: &str, format: u32| {
            Value::from((vendor.to_owned(), format, to_restore("org.obs", LASTING, &nodes)))
        };
        let read = |vendor, format, app| restored(&written(vendor, format).try_to_owned().unwrap(), app);
        assert_eq!(read(VENDOR, FORMAT, "org.obs"), Some((LASTING, vec![display, window])));
        assert_eq!(read(VENDOR, FORMAT, "org.other"), None);
        assert_eq!(read("GNOME", FORMAT, "org.obs"), None);
        assert_eq!(read(VENDOR, FORMAT - 1, "org.obs"), None);
    }
}

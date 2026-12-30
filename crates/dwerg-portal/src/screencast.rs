//! `org.freedesktop.impl.portal.ScreenCast`: an app follows displays and windows. What the user is asked is the shell's, and
//! the pictures are [`cast`](crate::cast)'s.

use std::collections::HashMap;

use async_channel::Receiver;
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Structure, Value},
};

use crate::{
    cast::{Cast, Control, Device, Event, Known, Node, Pointer, Wish, Yes},
    eis::Eis,
    request::{Caller, End, Results, done, only_frontend, option, until_closed},
    session,
    sessions::Sessions,
};

/// The types of sources: displays and windows.
const DISPLAY: u32 = 1;
const WINDOW: u32 = 2;

/// Who wrote what is to be restored, and how.
const VENDOR: &str = "dwerg";
const FORMAT: u32 = 4;

/// How long the frontend keeps what is to be restored: not at all, while the app runs, and until the user takes it back.
pub(crate) const FORGOTTEN: u32 = 0;
pub(crate) const WHILE_IT_RUNS: u32 = 1;
pub(crate) const LASTING: u32 = 2;

/// What an app asked for so far, and what it has.
pub(crate) struct Session {
    pub app_id: String,
    pub wish: Wish,
    /// The frontend that it is from, for what can not wait to ask the bus who that is.
    pub owner: Option<String>,
    /// Whether it is one of `RemoteDesktop`, which is begun there and not here.
    pub is_remote: bool,
    /// What the app asks for, and what it had until now.
    persists: u32,
    persisted: u32,
    cast: Option<Cast>,
    pub controls: Option<Controls>,
}

/// What an app that controls the session has beside its pictures.
pub(crate) struct Controls {
    pub control: Control,
    /// Its streams, in the order of the compositor.
    pub nodes: Vec<Node>,
    /// Its connection for `libei`, once it wants one.
    pub eis: Option<Eis>,
}

impl Session {
    pub fn new(app_id: String, is_remote: bool) -> Self {
        let wish = Wish { app_id: app_id.clone(), ..Wish::default() };
        let (persists, persisted) = (FORGOTTEN, FORGOTTEN);
        Self { app_id, wish, owner: None, is_remote, persists, persisted, cast: None, controls: None }
    }

    /// Takes over how long the app wants to have it, and what it was allowed before.
    pub fn persist(&mut self, options: &HashMap<String, OwnedValue>) {
        self.persists = option(options, "persist_mode").unwrap_or(FORGOTTEN).min(LASTING);
        self.wish.lasts = self.persists == LASTING;
        let before = options.get("restore_data").and_then(|data| restored(data, &self.app_id));
        (self.persisted, self.wish.known_devices, self.wish.known) =
            before.unwrap_or_else(|| (FORGOTTEN, Device::empty(), Vec::new()));
    }
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct ScreenCast {
    pub sessions: Sessions<Session>,
}

/// Waits for the end of a cast that nobody asked to end, and tells the app.
async fn watch(bus: Connection, sessions: Sessions<Session>, path: OwnedObjectPath, events: Receiver<Event>) {
    while events.recv().await.is_ok_and(|event| event != Event::Ended) {}
    sessions.close(&bus, &path).await;
}

/// How long the app keeps what it was allowed. Only the user makes it last, and not by saying nothing: what was not asked
/// again lasts as long as it did.
pub(crate) fn lasts(asked: u32, before: u32, yes: Yes) -> u32 {
    asked.min(match yes {
        Yes::Remembered => LASTING,
        Yes::Unasked => before,
        _ => WHILE_IT_RUNS,
    })
}

/// The answer with what the frontend keeps for the app, if it is to.
pub(crate) fn with_restore<const N: usize>(
    results: [(&str, Value<'_>); N],
    app_id: &str,
    persists: u32,
    devices: Device,
    nodes: &[Node],
) -> zbus::Result<(u32, Results)> {
    let (end, mut results) = done(results)?;
    results.insert("persist_mode".into(), persists.into());
    if persists != FORGOTTEN {
        let restore = Value::from((VENDOR, FORMAT, to_restore(app_id, persists, devices, nodes)));
        results.insert("restore_data".into(), restore.try_to_owned()?);
    }
    Ok((end, results))
}

impl ScreenCast {
    /// Has the user asked, and begins with what is allowed.
    pub async fn begin(
        &self,
        caller: Caller,
        handle: ObjectPath<'_>,
        path: OwnedObjectPath,
        is_remote: bool,
        server: &ObjectServer,
        bus: &Connection,
    ) -> fdo::Result<(u32, Results)> {
        let (tells, events) = async_channel::unbounded();
        let (asked, before) = {
            let mut sessions = self.sessions.lock();
            let fits = |session: &&mut Session| session.cast.is_none() && session.is_remote == is_remote;
            let Some(session) = sessions.get_mut(&path).filter(fits) else {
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
        let mut control = None;
        let asks = async {
            loop {
                match events.recv().await {
                    Ok(Event::Controls(new)) => control = Some(new),
                    event => return event.ok(),
                }
            }
        };
        let event = until_closed(server, caller, &handle, asks).await?;
        let Some(Event::Started(nodes, yes)) = event else {
            // It can be asked for once more in the same session.
            let cast = self.sessions.lock().get_mut(&path).and_then(|session| session.cast.take());
            drop(cast);
            return Ok(if event == Some(Event::Ended) { End::Failed } else { End::Cancelled }.alone());
        };
        let (app_id, devices) = {
            let mut sessions = self.sessions.lock();
            // The app went while the user looked.
            let Some(session) = sessions.get_mut(&path) else { return Ok(End::Failed.alone()) };
            session.controls = control.map(|control| Controls { control, nodes: nodes.clone(), eis: None });
            (session.app_id.clone(), session.wish.devices)
        };
        let watch = watch(bus.clone(), self.sessions.clone(), path, events);
        bus.executor().spawn(watch, "the end of a cast").detach();
        let streams: Vec<_> = nodes.iter().enumerate().map(|(index, node)| stream(index, node, is_remote)).collect();
        let persists = lasts(asked, before, yes);
        let streams = ("streams", streams.into());
        if is_remote {
            let results = [streams, ("devices", devices.bits().into()), ("clipboard_enabled", false.into())];
            return Ok(with_restore(results, &app_id, persists, devices, &nodes)?);
        }
        Ok(with_restore([streams], &app_id, persists, devices, &nodes)?)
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
        let caller = only_frontend(bus, &header).await?;
        let id = session_handle.to_string();
        if !self.sessions.create(server, caller, session_handle, Session::new(app_id, false)).await? {
            return Ok(End::Failed.alone());
        }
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
        let mut sessions = self.sessions.lock();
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
        // How long the devices are kept says it for all of one that has them.
        if !session.is_remote {
            session.persist(&options);
        }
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
        let caller = only_frontend(bus, &header).await?;
        self.begin(caller, handle, session_handle, false, server, bus).await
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

/// What an app that uses `libei` finds a stream by among its regions.
pub(crate) fn mapping(index: usize) -> String {
    format!("stream-{index}")
}

/// A stream as an app is told of it.
fn stream(index: usize, node: &Node, is_remote: bool) -> (u32, HashMap<&'static str, Value<'static>>) {
    let mut about = HashMap::from([("size", Value::from(node.logical))]);
    let source = match &node.known {
        Known::Display { .. } => DISPLAY,
        Known::Window { .. } => WINDOW,
    };
    about.insert("source_type", source.into());
    if let Some(at) = node.at {
        about.insert("position", at.into());
    }
    if is_remote {
        about.insert("mapping_id", mapping(index).into());
    }
    (node.id, about)
}

/// What the frontend keeps for the app and gives back with the next question: whose it is, how long, and what it was of.
fn to_restore(app_id: &str, persists: u32, devices: Device, nodes: &[Node]) -> Value<'static> {
    let all: Vec<(String, String, String, String, String)> = nodes
        .iter()
        .map(|node| match node.known.clone() {
            Known::Display { make, model, serial, connector } => ("display".into(), make, model, serial, connector),
            Known::Window { identifier, app_id } => ("window".into(), identifier, app_id, String::new(), String::new()),
        })
        .collect();
    (app_id.to_owned(), persists, devices.bits(), all).into()
}

/// How long the app was allowed something and what, if this is from here and from this app.
pub(crate) fn restored(data: &OwnedValue, app_id: &str) -> Option<(u32, Device, Vec<Known>)> {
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
    type Kept = (String, u32, u32, Vec<(String, String, String, String, String)>);
    let (whose, persists, devices, all) = Kept::try_from(what).ok()?;
    let known = |(kind, first, second, third, fourth): (String, String, String, String, String)| match kind.as_str() {
        "display" => Some(Known::Display { make: first, model: second, serial: third, connector: fourth }),
        "window" => Some(Known::Window { identifier: first, app_id: second }),
        _ => None,
    };
    if whose != app_id {
        return None;
    }
    Some((persists, Device::from_bits_truncate(devices), all.into_iter().map(known).collect::<Option<_>>()?))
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
            Value::from((vendor.to_owned(), format, to_restore("org.obs", LASTING, Device::Pointer, &nodes)))
        };
        let read = |vendor, format, app| restored(&written(vendor, format).try_to_owned().unwrap(), app);
        assert_eq!(read(VENDOR, FORMAT, "org.obs"), Some((LASTING, Device::Pointer, vec![display, window])));
        assert_eq!(read(VENDOR, FORMAT, "org.other"), None);
        assert_eq!(read("GNOME", FORMAT, "org.obs"), None);
        assert_eq!(read(VENDOR, FORMAT - 1, "org.obs"), None);
    }
}

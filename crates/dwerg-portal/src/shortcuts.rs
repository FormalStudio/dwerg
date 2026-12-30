//! `org.freedesktop.impl.portal.GlobalShortcuts`: keys that an app hears of while another one has the focus. The user sees
//! what the app wants and can press other keys for it. The compositor binds them as it does those of an app that asks it
//! itself with `xx-hotkey-v1`, and says no to what is the desktop's.

use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::Arc,
};

use async_channel::{Receiver, Sender};
use dwerg_settings::keys::{Modifiers, Shortcut};
use wayland_client::{
    Connection as Wayland, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};
use wayland_protocols::xdg::activation::v1::client::{
    xdg_activation_token_v1::{self, XdgActivationTokenV1},
    xdg_activation_v1::XdgActivationV1,
};
use xkbcommon::xkb;
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use dwerg_protocol::hotkey::client::{
    xx_hotkey_manager_v1::{Modifiers as Held, XxHotkeyManagerV1},
    xx_hotkey_v1::{self, XxHotkeyV1},
};

use crate::{
    request::{Caller, End, Results, done, only_frontend},
    session,
    sessions::Sessions,
    settings::PATH,
    shell::{self, Question, text},
};

type Options = HashMap<String, OwnedValue>;

/// More than an app has any use for.
const MOST: usize = 64;

/// What an app wants keys for.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    id: String,
    description: String,
    /// What the app would have, and what it gets.
    keys: Option<Shortcut>,
}

pub(crate) struct Session {
    app_id: String,
    /// What the app has asked for, with the keys that it has now.
    all: Vec<Wanted>,
    runs: Option<Runs>,
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct GlobalShortcuts {
    pub sessions: Sessions<Session>,
}

/// Keys as an app says them, by the Desktop Entry group's list of shortcuts: `CTRL+LOGO+a`.
fn read(text: &str) -> Option<Shortcut> {
    let parts: Vec<_> = text.split('+').filter(|part| !part.eq_ignore_ascii_case("num")).collect();
    let part = |part: &str| if part.eq_ignore_ascii_case("logo") { "Super".to_owned() } else { part.to_owned() };
    let mut shortcut: Shortcut = parts.into_iter().map(part).collect::<Vec<_>>().join("+").parse().ok()?;
    // Shift is one of the keys that are held, whatever it makes of a letter.
    if shortcut.key.chars().count() == 1 {
        shortcut.key = shortcut.key.to_lowercase();
    }
    Some(shortcut)
}

/// The symbol of a key by its name.
fn symbol(key: &str) -> Option<u32> {
    let mut chars = key.chars();
    let symbol = match (chars.next(), chars.next()) {
        (Some(one), None) => xkb::utf32_to_keysym(one.into()),
        _ => xkb::keysym_from_name(key, xkb::KEYSYM_NO_FLAGS),
    };
    Some(symbol.raw()).filter(|symbol| *symbol != 0)
}

fn held(modifiers: Modifiers) -> Held {
    let mut held = Held::empty();
    held.set(Held::Super, modifiers.super_);
    held.set(Held::Ctrl, modifiers.ctrl);
    held.set(Held::Alt, modifiers.alt);
    held.set(Held::Shift, modifiers.shift);
    held
}

/// What becomes of the hotkeys of a session, by the id of each.
#[derive(Debug)]
enum Heard {
    /// With what lets the app bring up a window.
    Pressed(Arc<str>, u32, String),
    Released(Arc<str>, u32),
    /// The desktop has the keys itself now.
    Revoked(Arc<str>),
}

/// The hotkeys of a session, which end with this.
struct Runs {
    socket: UnixStream,
    connection: Wayland,
    handle: QueueHandle<Hears>,
    manager: XxHotkeyManagerV1,
    all: Vec<XxHotkeyV1>,
    /// For each commit in turn, whether the keys are the app's now.
    answers: Receiver<bool>,
}

impl Drop for Runs {
    fn drop(&mut self) {
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

/// The thread of a session.
struct Hears {
    activation: XdgActivationV1,
    seat: WlSeat,
    /// Those that wait for their token: which, when, and when it was let go in the meantime.
    waits: Vec<(Arc<str>, u32, Option<u32>)>,
    tells: Sender<Heard>,
    answers: Sender<bool>,
}

impl Runs {
    fn start(app_id: &str) -> Result<(Self, Receiver<Heard>), Box<dyn std::error::Error>> {
        let (connection, socket) = session::connect()?;
        let (globals, mut queue) = registry_queue_init::<Hears>(&connection)?;
        let handle = queue.handle();
        let manager: XxHotkeyManagerV1 = globals.bind(&handle, 1..=1, ())?;
        if !app_id.is_empty() {
            manager.set_app_id(app_id.to_owned());
        }
        let (tells, heard) = async_channel::unbounded();
        let (says, answers) = async_channel::unbounded();
        let mut hears = Hears {
            activation: globals.bind(&handle, 1..=1, ())?,
            seat: globals.bind(&handle, 1..=1, ())?,
            waits: Vec::new(),
            tells,
            answers: says,
        };
        std::thread::Builder::new()
            .name("shortcuts".into())
            .spawn(move || while queue.blocking_dispatch(&mut hears).is_ok() {})?;
        Ok((Self { socket, connection, handle, manager, all: Vec::new(), answers }, heard))
    }

    /// Takes these in the place of all before, and gives the answers to them in their order.
    fn bind(&mut self, all: &[Wanted]) -> Vec<bool> {
        self.all.drain(..).for_each(|hotkey| hotkey.destroy());
        let mut asked = Vec::new();
        for wanted in all {
            let trigger = wanted.keys.as_ref().and_then(|keys| Some((symbol(&keys.key)?, held(keys.modifiers))));
            asked.push(trigger.is_some());
            let Some((symbol, held)) = trigger else { continue };
            let hotkey = self.manager.create_hotkey(&self.handle, Arc::from(&*wanted.id));
            hotkey.set_description(wanted.description.clone());
            hotkey.set_key_trigger(symbol, held);
            hotkey.commit();
            self.all.push(hotkey);
        }
        self.connection.flush().ok();
        asked
    }
}

delegate_noop!(Hears: XxHotkeyManagerV1);
delegate_noop!(Hears: XdgActivationV1);
delegate_noop!(Hears: ignore WlSeat);

impl Dispatch<WlRegistry, GlobalListContents> for Hears {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XxHotkeyV1, Arc<str>> for Hears {
    fn event(
        hears: &mut Self,
        _: &XxHotkeyV1,
        event: xx_hotkey_v1::Event,
        id: &Arc<str>,
        _: &Wayland,
        handle: &QueueHandle<Self>,
    ) {
        use xx_hotkey_v1::Event;
        match event {
            Event::Bound => drop(hears.answers.try_send(true)),
            Event::Denied { .. } => drop(hears.answers.try_send(false)),
            Event::Revoked { .. } => drop(hears.tells.try_send(Heard::Revoked(id.clone()))),
            Event::Triggered { serial, time } => {
                let token = hears.activation.get_activation_token(handle, id.clone());
                token.set_serial(serial, &hears.seat);
                token.commit();
                hears.waits.push((id.clone(), time, None));
            }
            Event::Released { time, .. } => {
                let waits = hears.waits.iter_mut().rev().find(|(of, _, released)| of == id && released.is_none());
                match waits {
                    Some((.., released)) => *released = Some(time),
                    None => drop(hears.tells.try_send(Heard::Released(id.clone(), time))),
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgActivationTokenV1, Arc<str>> for Hears {
    fn event(
        hears: &mut Self,
        object: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        id: &Arc<str>,
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
        let xdg_activation_token_v1::Event::Done { token } = event else { return };
        object.destroy();
        let Some(at) = hears.waits.iter().position(|(of, ..)| of == id) else { return };
        let (id, pressed, released) = hears.waits.remove(at);
        hears.tells.try_send(Heard::Pressed(id.clone(), pressed, token)).ok();
        if let Some(released) = released {
            hears.tells.try_send(Heard::Released(id, released)).ok();
        }
    }
}

/// What the user has chosen before, for each app by the ids of its shortcuts. Nothing is one without keys.
type Kept = BTreeMap<String, BTreeMap<String, Option<String>>>;

fn kept_file() -> Option<PathBuf> {
    let kept = dwerg_settings::kept_file(|name| std::env::var_os(name))?;
    Some(kept.with_file_name("app-shortcuts.json"))
}

fn kept(app_id: &str) -> BTreeMap<String, Option<String>> {
    let all = kept_file().and_then(|file| std::fs::read(file).ok());
    let all: Option<Kept> = all.and_then(|text| serde_json::from_slice(&text).ok());
    all.and_then(|mut all| all.remove(app_id)).unwrap_or_default()
}

fn keep(app_id: &str, all: &[Wanted]) -> io::Result<()> {
    let Some(file) = kept_file().filter(|_| !app_id.is_empty()) else { return Ok(()) };
    let mut every: Kept =
        std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    let own = every.entry(app_id.to_owned()).or_default();
    own.extend(all.iter().map(|one| (one.id.clone(), one.keys.as_ref().map(ToString::to_string))));
    file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    let new = file.with_extension("json.new");
    let mut to = std::fs::File::create(&new)?;
    to.write_all(&serde_json::to_vec_pretty(&every)?)?;
    std::fs::rename(new, file)
}

/// The shortcuts as an app is told of them.
fn told(all: &[Wanted]) -> Vec<(String, HashMap<String, Value<'static>>)> {
    let about = |one: &Wanted| {
        let trigger = one.keys.as_ref().map(Shortcut::said).unwrap_or_default();
        let about = [("description", one.description.clone()), ("trigger_description", trigger)];
        (one.id.clone(), about.map(|(key, value)| (key.to_owned(), value.into())).into())
    };
    all.iter().map(about).collect()
}

/// What the dialog asks. `denied` are the keys that can not be had.
fn question(app_id: &str, all: &[Wanted], denied: &[String]) -> Question {
    let title = if all.len() == 1 { "Add a Keyboard Shortcut?" } else { "Add Keyboard Shortcuts?" };
    let note = match denied {
        [] => String::new(),
        [one] => format!("{one} is taken or can’t be used. Press other keys."),
        all => format!("{} are taken or can’t be used. Press other keys.", all.join(", ")),
    };
    let keys = |keys: &Option<Shortcut>| keys.as_ref().map(ToString::to_string).unwrap_or_default();
    Question {
        app_id: app_id.to_owned(),
        title: title.into(),
        message: "They work in every app. To change one, select it and press other keys.".into(),
        note,
        yes: "Add".into(),
        no: "Cancel".into(),
        keys: all.iter().map(|one| (one.description.clone(), keys(&one.keys))).collect(),
        ..Question::default()
    }
}

impl GlobalShortcuts {
    /// Has the compositor bind these for the session. Those that it does not are without keys after that, and are given back.
    async fn bind(&self, bus: &Connection, path: &OwnedObjectPath, all: &mut [Wanted]) -> Result<Vec<String>, End> {
        let (asked, answers) = {
            let mut sessions = self.sessions.lock();
            let session = sessions.get_mut(path).ok_or(End::Failed)?;
            if session.runs.is_none() {
                let (runs, heard) = Runs::start(&session.app_id).map_err(|error| {
                    tracing::error!("no shortcut is bound: {error}");
                    End::Failed
                })?;
                session.runs = Some(runs);
                bus.executor().spawn(self.clone().tell(bus.clone(), path.clone(), heard), "shortcuts").detach();
            }
            let runs = session.runs.as_mut().ok_or(End::Failed)?;
            (runs.bind(all), runs.answers.clone())
        };
        let mut denied = Vec::new();
        for (one, asked) in all.iter_mut().zip(asked) {
            if !asked || !answers.recv().await.map_err(|_| End::Failed)? {
                denied.extend(one.keys.take().map(|keys| keys.said()));
            }
        }
        Ok(denied)
    }

    /// Asks until what the user wants can be had: for a request of the app, or for the session when there is none.
    async fn choose(
        &self,
        bus: &Connection,
        path: &OwnedObjectPath,
        mut all: Vec<Wanted>,
        request: Option<(&ObjectServer, Caller, &ObjectPath<'_>)>,
    ) -> zbus::Result<Result<Vec<Wanted>, End>> {
        let Some(app_id) = self.sessions.lock().get(path).map(|session| session.app_id.clone()) else {
            return Ok(Err(End::Failed));
        };
        let mut denied = Vec::new();
        loop {
            let mut question = question(&app_id, &all, &denied);
            let answer = if let Some((server, caller, handle)) = &request {
                shell::ask_for(server, bus, caller.clone(), handle, &question).await?
            } else {
                question.title = "Change Keyboard Shortcuts".into();
                question.yes = "Save".into();
                shell::ask(bus, path, &question).await
            };
            let answer = match answer {
                Ok(answer) => answer,
                Err(end) => return Ok(Err(end)),
            };
            for (one, keys) in all.iter_mut().zip(answer.keys) {
                one.keys = keys.parse().ok();
            }
            denied = match self.bind(bus, path, &mut all).await {
                Ok(denied) => denied,
                Err(end) => return Ok(Err(end)),
            };
            if denied.is_empty() {
                if let Err(error) = keep(&app_id, &all) {
                    tracing::error!("the shortcuts of an app are not kept: {error}");
                }
                return Ok(Ok(all));
            }
        }
    }

    fn has(&self, path: &OwnedObjectPath, all: &[Wanted]) {
        if let Some(session) = self.sessions.lock().get_mut(path) {
            session.all = all.to_vec();
        }
    }

    /// Tells the app what becomes of its shortcuts.
    async fn tell(self, bus: Connection, path: OwnedObjectPath, heard: Receiver<Heard>) {
        let tells = async {
            let to = SignalEmitter::new(&bus, PATH)?;
            while let Ok(heard) = heard.recv().await {
                match heard {
                    Heard::Pressed(id, time, token) => {
                        let about = HashMap::from([("activation_token", token.into())]);
                        Self::activated(&to, path.as_ref(), &id, time.into(), about).await?;
                    }
                    Heard::Released(id, time) => {
                        Self::deactivated(&to, path.as_ref(), &id, time.into(), HashMap::new()).await?;
                    }
                    Heard::Revoked(id) => {
                        let all = self.sessions.lock().get_mut(&path).map(|session| {
                            session.all.iter_mut().filter(|one| *one.id == *id).for_each(|one| one.keys = None);
                            told(&session.all)
                        });
                        if let Some(all) = all {
                            Self::shortcuts_changed(&to, path.as_ref(), all).await?;
                        }
                    }
                }
            }
            zbus::Result::Ok(())
        };
        if let Err(error) = tells.await {
            tracing::error!("an app does not hear of its shortcuts: {error}");
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn create_session(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let session = Session { app_id, all: Vec::new(), runs: None };
        let is_new = self.sessions.create(server, caller, session_handle, session).await?;
        Ok(if is_new { End::Done } else { End::Failed }.alone())
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn bind_shortcuts(
        &self,
        handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<(String, Options)>,
        _parent_window: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let Some(app_id) = self.sessions.lock().get(&session_handle).map(|session| session.app_id.clone()) else {
            return Ok(End::Failed.alone());
        };
        let known = if app_id.is_empty() { BTreeMap::new() } else { kept(&app_id) };
        let wanted = |(id, about): &(String, Options)| {
            let keys = match known.get(id) {
                Some(keys) => keys.as_ref().and_then(|keys| keys.parse().ok()),
                None => read(&text(about, "preferred_trigger")),
            };
            let description = Some(text(about, "description")).filter(|text| !text.is_empty());
            Wanted { id: id.clone(), description: description.unwrap_or_else(|| id.clone()), keys }
        };
        let mut all: Vec<_> = shortcuts.iter().take(MOST).map(wanted).collect();
        if all.is_empty() {
            return Ok(done([("shortcuts", told(&[]).into())])?);
        }
        if all.iter().all(|one| known.contains_key(&one.id)) {
            // The user has seen all of them before. What the desktop has taken since is without keys.
            if let Err(end) = self.bind(bus, &session_handle, &mut all).await {
                return Ok(end.alone());
            }
        } else {
            all = match self.choose(bus, &session_handle, all, Some((server, caller, &handle))).await? {
                Ok(all) => all,
                Err(end) => {
                    // Something of a try before can be bound.
                    self.sessions.lock().get_mut(&session_handle).into_iter().for_each(|session| session.runs = None);
                    return Ok(end.alone());
                }
            };
        }
        self.has(&session_handle, &all);
        Ok(done([("shortcuts", told(&all).into())])?)
    }

    async fn list_shortcuts(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let all =
            self.sessions.lock().get(&session_handle).map(|session| (session.app_id.clone(), session.all.clone()));
        let Some((app_id, mut all)) = all else { return Ok(End::Failed.alone()) };
        if all.is_empty() && !app_id.is_empty() {
            let before = |(id, keys): (String, Option<String>)| {
                let keys = keys.and_then(|keys| keys.parse().ok());
                Wanted { description: id.clone(), id, keys }
            };
            all = kept(&app_id).into_iter().map(before).collect();
        }
        Ok(done([("shortcuts", told(&all).into())])?)
    }

    async fn configure_shortcuts(
        &self,
        session_handle: OwnedObjectPath,
        _parent_window: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        let before = self.sessions.lock().get(&session_handle).map(|session| session.all.clone());
        let Some(before) = before.filter(|all| !all.is_empty()) else {
            return Err(fdo::Error::Failed("the session has no shortcuts".into()));
        };
        let (shortcuts, bus) = (self.clone(), bus.clone());
        let own = bus.clone();
        let asks = async move {
            let all = match shortcuts.choose(&bus, &session_handle, before.clone(), None).await? {
                Ok(all) => all,
                Err(_) => {
                    // It has again what it had.
                    let mut before = before;
                    shortcuts.bind(&bus, &session_handle, &mut before).await.ok();
                    shortcuts.has(&session_handle, &before);
                    return Ok(());
                }
            };
            shortcuts.has(&session_handle, &all);
            let to = SignalEmitter::new(&bus, PATH)?;
            Self::shortcuts_changed(&to, session_handle.as_ref(), told(&all)).await
        };
        let asks = async {
            if let Err(error) = asks.await {
                tracing::error!("an app is not told of other keys: {error}");
            }
        };
        own.executor().spawn(asks, "other shortcuts").detach();
        Ok(())
    }

    #[zbus(signal)]
    async fn activated(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn shortcuts_changed(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcuts: Vec<(String, HashMap<String, Value<'_>>)>,
    ) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_apps_write_them_and_said_as_the_user_knows_them() {
        let of = |text: &str| read(text).map(|keys| (keys.to_string(), keys.said(), symbol(&keys.key)));
        let keys = |own: &str, said: &str, symbol| Some((own.to_owned(), said.to_owned(), Some(symbol)));
        assert_eq!(of("CTRL+SHIFT+space"), keys("Ctrl+Shift+space", "Ctrl+Shift+Space", 0x20));
        assert_eq!(of("LOGO+NUM+A"), keys("Super+a", "Super+A", 0x61));
        assert_eq!(of("<Control>a"), None);
        assert_eq!(of("ALT+F5"), keys("Alt+F5", "Alt+F5", 0xffc2));
        assert_eq!(of(""), None);
        assert_eq!(symbol("NoSuchKey"), None);
    }
}

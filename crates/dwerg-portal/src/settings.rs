//! What apps are told of the user's settings: dark or light, the accent, contrast and reduced motion, and the proxy. The
//! rest, such as the fonts, is GNOME's own keys, which the shell writes and GTK's backend reads. That has a list of its own
//! of what it tells, and the proxy is not on it.
//!
//! GTK's backend has dark and contrast as well, from those keys, and they can say something else for a while. So it is
//! asked from here and not by the portal itself, which would pass on what both say.

use std::{
    collections::{HashMap, VecDeque},
    io,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use async_io::Async;
use dwerg_calls::signals::{Inbox, hear_from};
use dwerg_settings::{Proxy, ProxyStore, Scheme, Settings, Watch};
use rustix::{
    fs::inotify::{CreateFlags, WatchFlags, add_watch, init},
    io::Errno,
};
use zbus::{
    Connection, MatchRule, Message, MessageStream, connection,
    fdo::{self, RequestNameFlags},
    interface,
    message::{Header, Type},
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Value},
};

use crate::{
    access::{Access, Account},
    background::Background,
    capture::InputCapture,
    chooser::{AppChooser, DynamicLauncher},
    inhibit::{Inhibit, SessionEnd},
    notification::Notification,
    remote::RemoteDesktop,
    request::only_frontend,
    screencast::ScreenCast,
    screenshot::Screenshot,
    shortcuts::GlobalShortcuts,
};

const NAME: &str = "org.freedesktop.impl.portal.desktop.dwerg";
pub(crate) const PATH: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";

type Namespaces = HashMap<String, HashMap<String, OwnedValue>>;

/// GTK's backend, at the same path as ours.
const GTK: &str = "org.freedesktop.impl.portal.desktop.gtk";
const SETTINGS: &str = "org.freedesktop.impl.portal.Settings";

/// The keys of [`APPEARANCE`].
#[derive(Clone)]
struct Look {
    dark: bool,
    accent: (f64, f64, f64),
    high_contrast: bool,
    reduced_motion: bool,
}

impl Look {
    fn of(settings: &Settings) -> Self {
        Self {
            dark: settings.appearance.style == Scheme::Dark,
            accent: rgb(settings.appearance.accent_rgb()),
            high_contrast: settings.accessibility.high_contrast,
            reduced_motion: settings.motion.reduced,
        }
    }

    fn keys(&self) -> [(&'static str, Value<'static>); 4] {
        [
            // Light is GNOME's, which is no preference: an app that is dark by itself, like one for films, stays so.
            ("color-scheme", u32::from(self.dark).into()),
            ("accent-color", self.accent.into()),
            ("contrast", u32::from(self.high_contrast).into()),
            ("reduced-motion", u32::from(self.reduced_motion).into()),
        ]
    }
}

fn rgb([red, green, blue]: [u8; 3]) -> (f64, f64, f64) {
    let part = |of: u8| f64::from(of) / 255.;
    (part(red), part(green), part(blue))
}

/// Whether an app asks for the keys of a namespace. A name can end in a star, and none at all is everything.
fn is_asked_for(namespaces: &[String], namespace: &str) -> bool {
    let is_ours = |name: &String| match name.strip_suffix('*') {
        Some(start) => namespace.starts_with(start),
        None => name.is_empty() || name == namespace,
    };
    namespaces.is_empty() || namespaces.iter().any(is_ours)
}

fn lock(now: &Mutex<Option<Look>>) -> MutexGuard<'_, Option<Look>> {
    now.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The schemas of the proxy.
const PROXY: [&str; 4] = [
    "org.gnome.system.proxy",
    "org.gnome.system.proxy.http",
    "org.gnome.system.proxy.https",
    "org.gnome.system.proxy.socks",
];

/// The proxy that apps were told of last. It is read when the first one asks.
type Told = Arc<Mutex<Option<Proxy>>>;

/// As it is now. `dconf` is a program, and its answer can take a while.
async fn read_proxy() -> Option<Proxy> {
    let (says, said) = async_channel::bounded(1);
    let reads = move || says.try_send(ProxyStore::default().read()).unwrap_or_default();
    std::thread::Builder::new().name("proxy".into()).spawn(reads).ok()?;
    let read = said.recv().await.ok()?;
    read.map_err(|error| tracing::warn!("apps are not told of the proxy: {error}")).ok()
}

async fn proxy_of(told: &Told) -> Proxy {
    let known = told.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(known) = known {
        return known;
    }
    let Some(read) = read_proxy().await else { return Proxy::default() };
    // What a change has brought meanwhile is newer.
    told.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(read).clone()
}

/// Its keys, in the types of GNOME's schemas.
fn proxy_keys(proxy: &Proxy) -> Vec<(String, &'static str, Value<'static>)> {
    let typed = |value: dwerg_settings::Value| match value {
        dwerg_settings::Value::Boolean(is) => Some(is.into()),
        dwerg_settings::Value::Integer(number) => i32::try_from(number).ok().map(Value::from),
        dwerg_settings::Value::String(text) => Some(text.into()),
        dwerg_settings::Value::Array(all) => {
            let all = all.iter().filter_map(|one| one.as_str().map(str::to_owned));
            Some(all.collect::<Vec<_>>().into())
        }
        _ => None,
    };
    proxy.keys().into_iter().filter_map(|(schema, key, value)| Some((schema, key, typed(value)?))).collect()
}

/// Tells apps of another proxy as soon as dconf has it, whoever has written it.
async fn follow_proxy(bus: &Connection, told: &Told) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("ca.desrt.dconf.Writer")?
        .member("Notify")?
        .path("/ca/desrt/dconf/Writer/user")?
        .build();
    let mut changes = MessageStream::for_match_rule(rule, bus, None).await?;
    let to = SignalEmitter::new(bus, PATH)?;
    while let Some(change) = futures_lite::StreamExt::next(&mut changes).await {
        let change = change?;
        let body = change.body();
        let Ok((start, ends, _)) = body.deserialize::<(String, Vec<String>, String)>() else { continue };
        if !ProxyStore::is_about(&start, &ends) {
            continue;
        }
        let Some(now) = read_proxy().await else { continue };
        let before = told.lock().unwrap_or_else(PoisonError::into_inner).replace(now.clone());
        let before = before.as_ref().map(proxy_keys).unwrap_or_default();
        for (schema, key, value) in proxy_keys(&now).into_iter().filter(|key| !before.contains(key)) {
            Backend::setting_changed(&to, &schema, key, value).await?;
        }
    }
    Ok(())
}

struct Backend {
    /// Nothing is the defaults, for a user without a home.
    now: Arc<Mutex<Option<Look>>>,
    proxy: Told,
}

impl Backend {
    fn keys(&self) -> [(&'static str, Value<'static>); 4] {
        lock(&self.now).get_or_insert_with(|| Look::of(&Settings::default())).keys()
    }
}

#[interface(name = "org.freedesktop.impl.portal.Settings")]
impl Backend {
    async fn read_all(
        &self,
        namespaces: Vec<String>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Namespaces> {
        only_frontend(bus, &header).await?;
        let theirs = async {
            let all = dwerg_calls::call(bus, GTK, [PATH, SETTINGS, "ReadAll"], &(&namespaces,)).await?;
            all.body().deserialize::<Namespaces>()
        };
        let mut all = theirs.await.unwrap_or_else(|error| {
            tracing::warn!("GTK's backend does not say what is set: {error}");
            Namespaces::new()
        });
        all.remove(APPEARANCE);
        if is_asked_for(&namespaces, APPEARANCE) {
            let ours = self.keys().into_iter().map(|(key, value)| Ok((key.to_owned(), value.try_to_owned()?)));
            all.insert(APPEARANCE.into(), ours.collect::<zbus::zvariant::Result<_>>().map_err(zbus::Error::from)?);
        }
        if PROXY.iter().any(|schema| is_asked_for(&namespaces, schema)) {
            for (schema, key, value) in proxy_keys(&proxy_of(&self.proxy).await) {
                if is_asked_for(&namespaces, &schema) {
                    let value = value.try_to_owned().map_err(zbus::Error::from)?;
                    all.entry(schema).or_default().insert(key.to_owned(), value);
                }
            }
        }
        Ok(all)
    }

    async fn read(
        &self,
        namespace: &str,
        key: &str,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<OwnedValue> {
        only_frontend(bus, &header).await?;
        let missing = || fdo::Error::Failed(format!("there is no {namespace} {key}"));
        if PROXY.contains(&namespace) {
            let all = proxy_keys(&proxy_of(&self.proxy).await);
            let one = all.into_iter().find(|(schema, name, _)| schema == namespace && *name == key);
            return Ok(one.ok_or_else(missing)?.2.try_to_owned().map_err(zbus::Error::from)?);
        }
        if namespace != APPEARANCE {
            let theirs = dwerg_calls::call(bus, GTK, [PATH, SETTINGS, "Read"], &(namespace, key)).await?;
            return Ok(theirs.body().deserialize()?);
        }
        let ours = self.keys().into_iter().find(|(name, _)| *name == key);
        let (_, value) = ours.ok_or_else(missing)?;
        Ok(value.try_to_owned().map_err(zbus::Error::from)?)
    }

    #[zbus(signal)]
    async fn setting_changed(to: &SignalEmitter<'_>, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

async fn tell(bus: &Connection, before: &Look, now: &Look) -> zbus::Result<()> {
    let to = SignalEmitter::new(bus, PATH)?;
    for ((key, value), _) in now.keys().into_iter().zip(before.keys()).filter(|(now, before)| now != before) {
        Backend::setting_changed(&to, APPEARANCE, key, value).await?;
    }
    Ok(())
}

/// Tells Qt 6 and KDE's apps each time that the shell has written other colours for them, which only then read their file
/// again. The value is no news: they take all of it from the file.
async fn tell_qt(bus: &Connection, folder: &Path) -> zbus::Result<()> {
    std::fs::create_dir_all(folder)?;
    let watch = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).map_err(io::Error::from)?;
    add_watch(&watch, folder, WatchFlags::MOVED_TO).map_err(io::Error::from)?;
    let watch = Async::new(watch)?;
    let to = SignalEmitter::new(bus, PATH)?;
    loop {
        watch.readable().await?;
        let mut is_written = false;
        let mut events = [0; 4096];
        loop {
            match rustix::io::read(watch.get_ref(), &mut events) {
                // The names of the events are padded with zeros.
                Ok(length) => is_written |= events[..length].windows(5).any(|name| name == b"ours\0"),
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => {}
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }
        if is_written {
            Backend::setting_changed(&to, "org.kde.kdeglobals.General", "ColorScheme", "Dwerg".into()).await?;
        }
    }
}

/// How many keys of GTK's wait.
const MAX_KEYS: usize = 1024;

/// What GTK's backend has said of its keys and no app was told yet: of each the last.
#[derive(Default)]
struct Others(VecDeque<(String, String, OwnedValue)>);

impl Inbox for Others {
    fn put(&mut self, message: &Message) {
        let body = message.body();
        let read = body.deserialize::<(String, String, OwnedValue)>();
        let Some((namespace, key, value)) = read.ok().filter(|(namespace, ..)| namespace != APPEARANCE) else { return };
        self.0.retain(|(of, name, _)| *of != namespace || *name != key);
        if self.0.len() == MAX_KEYS {
            tracing::warn!("GTK changes more settings than can be told of");
            self.0.pop_front();
        }
        self.0.push_back((namespace, key, value));
    }
}

/// What keeps to itself.
async fn serve_others(bus: &Connection) -> zbus::Result<()> {
    let server = bus.object_server();
    server.at(PATH, Access).await?;
    server.at(PATH, Account).await?;
    server.at(PATH, AppChooser).await?;
    server.at(PATH, DynamicLauncher).await?;
    let captures = InputCapture::default();
    server.at(PATH, captures.clone()).await?;
    bus.executor().spawn(captures.sessions.follow_frontend(bus.clone()), "the frontend").detach();
    let shortcuts = GlobalShortcuts::default();
    server.at(PATH, shortcuts.clone()).await?;
    bus.executor().spawn(shortcuts.sessions.follow_frontend(bus.clone()), "the frontend").detach();
    let inhibit = Inhibit::default();
    server.at(PATH, inhibit.clone()).await?;
    server.at(PATH, SessionEnd(inhibit.clone())).await?;
    bus.executor().spawn(inhibit.clone().follow_frontend(bus.clone()), "the frontend").detach();
    bus.executor().spawn(inhibit.follow_saver(bus.clone()), "the screensaver").detach();
    let notifications = Notification::default();
    let heard = notifications.listen(bus).await?;
    server.at(PATH, notifications).await?;
    bus.executor().spawn(Notification::follow(bus.clone(), heard), "notifications").detach();
    Ok(())
}

/// Answers for as long as the bus is there.
pub async fn serve() -> zbus::Result<()> {
    let variable = |name: &str| std::env::var_os(name);
    let now = Arc::<Mutex<Option<Look>>>::default();
    let apps = Arc::<OnceLock<Connection>>::default();
    let changed = {
        let (now, apps) = (now.clone(), apps.clone());
        move |settings: Settings, _| {
            let new = Look::of(&settings);
            let before = lock(&now).replace(new.clone());
            // Without a bus yet nobody has asked for what was before.
            if let (Some(bus), Some(before)) = (apps.get(), before) {
                let told = async_io::block_on(tell(bus, &before, &new));
                told.unwrap_or_else(|error| tracing::error!("apps are not told of a change: {error}"));
            }
        }
    };
    let watch = dwerg_settings::user_file(variable)
        .map(|file| Watch::start(&file, dwerg_settings::kept_file(variable), changed))
        .map(|(settings, _, watch)| {
            // The watch may have seen a newer one by now.
            lock(&now).get_or_insert_with(|| Look::of(&settings));
            watch
        });
    if let Some(Err(error)) = &watch {
        tracing::error!("the settings are not followed: {error}");
    }

    crate::screenshot::clean_up();
    // A call that comes right behind the name is lost for ever unless something was served before the connection was there. The
    // frontend makes one, and no app gets an answer from it for the 25 seconds that it waits.
    let bus = connection::Builder::session()?.serve_at(PATH, Screenshot)?.build().await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(GTK)?.path(PATH)?;
    let rule = rule.interface(SETTINGS)?.member("SettingChanged")?.build();
    let mut others = hear_from(&bus, GTK, [rule], Others::default()).await?;
    let proxy = Told::default();
    bus.object_server().at(PATH, Backend { now, proxy: proxy.clone() }).await?;
    {
        let (bus, own) = (bus.clone(), bus.clone());
        let tells = async move {
            if let Err(error) = follow_proxy(&bus, &proxy).await {
                tracing::error!("apps are not told of another proxy: {error}");
            }
        };
        own.executor().spawn(tells, "the proxy").detach();
    }
    let background = Background::default();
    bus.object_server().at(PATH, background.clone()).await?;
    if let Err(error) = background.follow(bus.clone()) {
        tracing::error!("it is not known which apps have windows: {error}");
    }
    let casts = ScreenCast::default();
    bus.object_server().at(PATH, casts.clone()).await?;
    bus.executor().spawn(casts.sessions.clone().follow_frontend(bus.clone()), "the frontend").detach();
    bus.object_server().at(PATH, RemoteDesktop::new(casts)).await?;
    serve_others(&bus).await?;
    // It is set only here.
    let _ = apps.set(bus.clone());
    if let Some(folder) = dwerg_theme::qt::told_folder(variable) {
        let (bus, own) = (bus.clone(), bus.clone());
        let tells = async move {
            if let Err(error) = tell_qt(&bus, &folder).await {
                tracing::error!("Qt's apps are not told of other colours: {error}");
            }
        };
        own.executor().spawn(tells, "Qt's colours").detach();
    }
    let own = bus.clone();
    let tells = async move {
        let to = SignalEmitter::new(&own, PATH)?;
        while let Some((namespace, key, value)) = others.next_of(|others| others.0.pop_front()).await {
            Backend::setting_changed(&to, &namespace, &key, value.into()).await?;
        }
        zbus::Result::Ok(())
    };
    let tells = bus.executor().spawn(tells, "GTK's settings");
    // With the default flags any program could take the name from us, and ask the shell as the portal.
    bus.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()).await?;
    // zbus makes that call itself, and takes anybody's answer.
    let owner = dwerg_calls::owner(&bus, NAME).await?;
    if owner.as_ref() != bus.unique_name() {
        return Err(zbus::Error::NameTaken);
    }
    tells.await??;
    Ok(())
}

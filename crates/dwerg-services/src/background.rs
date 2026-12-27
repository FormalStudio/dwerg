//! The Flatpaks that run without a window, as the frontend of the portal tells of them. It looks some seconds after one has
//! started, ended or lost its window, so [`end`] looks by itself whether an app is gone.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use futures_lite::{StreamExt, future::or};
use zbus::{
    Connection,
    fdo::{DBusProxy, PropertiesProxy},
    names::{InterfaceName, OwnedUniqueName, WellKnownName},
    proxy::{Builder, CacheProperties},
    zvariant::{ObjectPath, OwnedValue, Value},
};

use crate::bus::name_of;

const MONITOR: &str = "org.freedesktop.background.Monitor";
const PATH: &str = "/org/freedesktop/background/monitor";

/// How long an app has to end, and how often it is looked whether it has.
const PATIENCE: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(100);

/// An app without a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// By which its sandbox knows it.
    pub id: String,
    /// The sandboxes that it runs in, as Flatpak numbers them.
    pub instances: Vec<String>,
    /// What it says that it does.
    pub message: Option<String>,
}

/// Tells `hear` which there are, now and with every change. It returns when the bus has gone.
pub async fn follow(mut hear: impl FnMut(Vec<App>)) -> zbus::Result<()> {
    let bus = crate::bus::session().await?;
    let monitor: PropertiesProxy<'_> =
        Builder::new(&bus).destination(MONITOR)?.path(PATH)?.cache_properties(CacheProperties::No).build().await?;
    let mut owners = monitor.inner().receive_owner_changed().await?;
    let mut changes = monitor.receive_properties_changed().await?;
    let apps = async || {
        let apps = monitor.get(InterfaceName::from_static_str_unchecked(MONITOR), "BackgroundApps").await;
        apps.ok().and_then(|apps| Vec::try_from(apps).ok()).map(apps_of).unwrap_or_default()
    };
    let mut is_there = DBusProxy::new(&bus).await?.name_has_owner(MONITOR.try_into()?).await?;
    let mut last = Vec::new();
    loop {
        let now = if is_there { apps().await } else { Vec::new() };
        if last != now {
            last.clone_from(&now);
            hear(now);
        }
        let owner = async { owners.next().await.map(|owner| owner.is_some()) };
        let change = async { changes.next().await.map(|_| true) };
        match or(owner, change).await {
            Some(now) => is_there = now,
            None => return Ok(()),
        }
    }
}

/// One of each app, in the order they are told in.
fn apps_of(told: Vec<HashMap<String, OwnedValue>>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for one in told {
        let text = |key| one.get(key).and_then(|text| <&str>::try_from(text).ok()).map(str::to_owned);
        let (Some(id), Some(instance)) = (text("app_id"), text("instance")) else { continue };
        let message = text("message").filter(|message| !message.is_empty());
        match apps.iter_mut().find(|app| app.id == id) {
            Some(app) => {
                app.instances.push(instance);
                app.message = app.message.take().or(message);
            }
            None => apps.push(App { id, instances: vec![instance], message }),
        }
    }
    apps
}

/// What came of a request to quit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The original instances are gone.
    Gone,
    /// The app may still be saving.
    Waiting,
    /// There was no way to ask. Only a separate user action may force it to quit.
    Unavailable,
}

/// Ask normally unless the user explicitly chose Force Quit for these instances.
pub async fn end(app: &App, force: bool) -> Outcome {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(|folder| PathBuf::from(folder).join(".flatpak"));
    let Some(folder) = folder else { return Outcome::Waiting };
    let gone = || !app.instances.iter().any(|instance| runs(&folder.join(instance)));
    // Whoever has its name by now is another one, which can have a window.
    if gone() {
        return Outcome::Gone;
    }
    if force {
        // Not by the name of the app, which another one with a window can have by now.
        for instance in app.instances.iter().filter(|instance| runs(&folder.join(instance))) {
            let instance = instance.clone();
            if let Err(error) = blocking::unblock(move || kill(&instance)).await {
                tracing::warn!("an app without a window is not ended: {error}");
            }
        }
    } else if let Err(error) = quit(&app.id, &gone).await {
        tracing::info!("an app without a window is not asked to end: {}", name_of(&error));
        return if gone() { Outcome::Gone } else { Outcome::Unavailable };
    }
    for _ in 0..PATIENCE.as_millis() / LOOK.as_millis() {
        if gone() {
            return Outcome::Gone;
        }
        async_io::Timer::after(LOOK).await;
    }
    if gone() { Outcome::Gone } else { Outcome::Waiting }
}

/// An error is one of an app that has not been asked. One that is late with its answer can be saving something.
async fn quit(id: &str, gone: &impl Fn() -> bool) -> zbus::Result<()> {
    let bus = crate::bus::session().await?;
    // By the name of the app the bus would start one that is not there.
    let app = DBusProxy::new(&bus).await?.get_name_owner(WellKnownName::try_from(id)?.into()).await?;
    let path = ObjectPath::try_from(format!("/{}", id.replace('.', "/").replace('-', "_")))?;
    has_quit(&bus, &app, &path).await?;
    // The original instance can disappear while the bus resolves the name or describes the action.
    if gone() {
        return Ok(());
    }
    let body = ("quit", Vec::<Value<'_>>::new(), HashMap::<&str, Value<'_>>::new());
    match bus.call_method(Some(&app), path, Some("org.freedesktop.Application"), "ActivateAction", &body).await {
        Err(error @ zbus::Error::MethodError(..)) if name_of(&error) != "org.freedesktop.DBus.Error.NoReply" => {
            Err(error)
        }
        _ => Ok(()),
    }
}

/// GTK says yes to an action that an app does not have, and only here that it has none.
async fn has_quit(bus: &Connection, app: &OwnedUniqueName, path: &ObjectPath<'_>) -> zbus::Result<()> {
    let asked = bus.call_method(Some(app), path, Some("org.gtk.Actions"), "Describe", &("quit",)).await;
    match asked {
        Err(zbus::Error::MethodError(error, ..)) if error.as_str() != "org.freedesktop.DBus.Error.InvalidArgs" => {
            Ok(())
        }
        asked => asked.map(drop),
    }
}

fn kill(instance: &str) -> std::io::Result<()> {
    let ended = Command::new("flatpak").args(["kill", instance]).stdin(Stdio::null()).status()?;
    if ended.success() { Ok(()) } else { Err(std::io::Error::other(ended.to_string())) }
}

/// Whether a sandbox is there still, by the folder that Flatpak keeps of it.
fn runs(instance: &Path) -> bool {
    let process = std::fs::read_to_string(instance.join("pid")).ok();
    process
        .and_then(|process| process.trim().parse::<u32>().ok())
        .is_some_and(|process| Path::new("/proc").join(process.to_string()).exists())
}

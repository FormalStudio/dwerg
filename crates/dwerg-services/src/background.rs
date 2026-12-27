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
    names::{InterfaceName, WellKnownName},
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

/// Asks an app to end, and has Flatpak end one that cannot be asked. Returns whether it is gone.
pub async fn end(app: &App) -> bool {
    if let Err(error) = quit(&app.id).await {
        tracing::info!("an app without a window is not asked to end: {}", name_of(&error));
        let id = app.id.clone();
        let killed = blocking::unblock(move || kill(&id)).await;
        if let Err(error) = killed {
            tracing::warn!("an app without a window is not ended: {error}");
        }
    }
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(|folder| PathBuf::from(folder).join(".flatpak"));
    let Some(folder) = folder else { return false };
    let gone = || !app.instances.iter().any(|instance| runs(&folder.join(instance)));
    for _ in 0..PATIENCE.as_millis() / LOOK.as_millis() {
        if gone() {
            return true;
        }
        async_io::Timer::after(LOOK).await;
    }
    gone()
}

async fn quit(id: &str) -> zbus::Result<()> {
    let bus = crate::bus::session().await?;
    let name = WellKnownName::try_from(id)?;
    // The bus would start one that has not this name yet.
    DBusProxy::new(&bus).await?.get_name_owner(name.clone().into()).await?;
    let path = ObjectPath::try_from(format!("/{}", id.replace('.', "/").replace('-', "_")))?;
    has_quit(&bus, &name, &path).await?;
    let body = ("quit", Vec::<Value<'_>>::new(), HashMap::<&str, Value<'_>>::new());
    bus.call_method(Some(name), path, Some("org.freedesktop.Application"), "ActivateAction", &body).await?;
    Ok(())
}

/// GTK says yes to an action that an app does not have, and only here that it has none.
async fn has_quit(bus: &Connection, name: &WellKnownName<'_>, path: &ObjectPath<'_>) -> zbus::Result<()> {
    let asked = bus.call_method(Some(name.clone()), path, Some("org.gtk.Actions"), "Describe", &("quit",)).await;
    match asked {
        Err(zbus::Error::MethodError(error, ..)) if error.as_str() != "org.freedesktop.DBus.Error.InvalidArgs" => {
            Ok(())
        }
        asked => asked.map(drop),
    }
}

fn kill(id: &str) -> std::io::Result<()> {
    let ended = Command::new("flatpak").args(["kill", id]).stdin(Stdio::null()).status()?;
    if ended.success() { Ok(()) } else { Err(std::io::Error::other(ended.to_string())) }
}

/// Whether a sandbox is there still, by the folder that Flatpak keeps of it.
fn runs(instance: &Path) -> bool {
    let process = std::fs::read_to_string(instance.join("pid")).ok();
    process
        .and_then(|process| process.trim().parse::<u32>().ok())
        .is_some_and(|process| Path::new("/proc").join(process.to_string()).exists())
}

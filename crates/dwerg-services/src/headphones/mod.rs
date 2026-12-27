//! Headphone controls owned only by the active desktop session.
mod advanced;
mod airpods;
pub(crate) mod bridge;
pub use advanced::{Advanced, Setting};
pub use airpods::{Level, Noise};

use crate::machine::bluetooth::Bluetooth;
use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt, future::or};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    task::Poll,
};
use zbus::{Connection, Proxy, zvariant::OwnedObjectPath};

/// A connected headset. Only confirmed readings appear as current values.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Headset {
    /// BlueZ device path.
    pub path: String,
    /// Artwork set from the model catalog.
    pub model: String,
    /// Left bud.
    pub left: Option<Level>,
    /// Right bud.
    pub right: Option<Level>,
    /// Charging case.
    pub case: Option<Level>,
    /// Headband battery.
    pub single: Option<Level>,
    /// Whether a bud is in use, if known.
    pub worn: Option<bool>,
    /// Last confirmed mode.
    pub mode: Option<Noise>,
    /// Modes supported by the model.
    pub modes: Vec<Noise>,
    /// Change awaiting confirmation.
    pub pending: Option<Noise>,
    /// No control connection could be established.
    pub control_held: bool,
    /// The last change received no confirmation.
    pub unanswered: bool,
    /// Preferences confirmed on the current connection.
    #[serde(default)]
    pub advanced: Advanced,
}

type Devices = BTreeMap<String, String>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Noise(Noise),
    Setting(Setting),
}

type Commands = BTreeMap<String, (Sender<Command>, Advanced)>;
#[derive(Default, Clone)]
pub(crate) struct Control {
    commands: Rc<RefCell<Commands>>,
    retries: Rc<RefCell<BTreeMap<String, Sender<()>>>>,
}
impl Control {
    pub(crate) fn retry(&self) {
        for tx in self.retries.borrow().values() {
            let _ = tx.try_send(());
        }
    }

    pub(crate) fn set(&self, path: &str, command: Command) -> bool {
        let mut commands = self.commands.borrow_mut();
        let Some((tx, state)) = commands.get_mut(path) else { return false };
        if let Command::Setting(setting) = command {
            if !state.accepts(setting) || tx.try_send(command).is_err() {
                return false;
            }
            // Reserve the slot until the channel publishes its next report.
            state.pending = Some(setting);
            return true;
        }
        tx.try_send(command).is_ok()
    }
}

pub(crate) fn connected(bluetooth: &Bluetooth) -> Devices {
    bluetooth
        .devices
        .iter()
        .filter(|d| d.connected && d.paired)
        .map(|d| (d.path.clone(), d.address.to_string()))
        .collect()
}

async fn session(bus: &Connection) -> zbus::Result<Proxy<'_>> {
    let id = std::env::var("XDG_SESSION_ID").unwrap_or_default();
    let manager =
        Proxy::new(bus, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await?;
    let path: OwnedObjectPath = manager.call("GetSession", &(id,)).await?;
    Proxy::new(bus, "org.freedesktop.login1", path, "org.freedesktop.login1.Session").await
}

// A newly active session can hear about the switch before the old one releases its
// claim. Queue without replacing the owner and subscribe before requesting the name.
async fn claim(owner: &Connection) -> zbus::Result<()> {
    use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
    let name = bridge::NAME;
    let proxy = DBusProxy::new(owner).await?;
    let mut acquired = proxy.receive_name_acquired().await?;
    let flags = std::iter::empty::<RequestNameFlags>().collect();
    if owner.request_name_with_flags(name, flags).await? == RequestNameReply::InQueue {
        while let Some(signal) = acquired.next().await {
            if signal.args()?.name == name {
                return Ok(());
            }
        }
        return Err(zbus::Error::Failure("headphone ownership lost".into()));
    }
    Ok(())
}

pub(crate) async fn follow(
    bus: &Connection,
    control: &Control,
    changes: Receiver<Devices>,
    tell: impl Fn(Vec<Headset>),
) -> zbus::Result<()> {
    let session = session(bus).await?;
    let mut active = session.receive_property_changed::<bool>("Active").await;
    let mut devices = Devices::new();
    while let Some(event) = active.next().await {
        if !event.get().await? {
            continue;
        }
        let inactive = async {
            while let Some(event) = active.next().await {
                if !event.get().await.unwrap_or(false) {
                    break;
                }
            }
        };
        let work = async {
            // A dedicated connection releases the claim even when this future is cancelled.
            let Ok(owner) = Connection::session().await else { return };
            let Ok(server) = bridge::Server::start(&owner).await else { return };
            let (tx, rx) = async_channel::bounded(1);
            let publish = |items: Vec<Headset>| {
                let _ = tx.force_send(items.clone());
                tell(items);
            };
            or(watch(bus, control, &changes, &mut devices, &publish), server.serve(&owner, control, rx)).await;
        };
        or(inactive, work).await;
        control.commands.borrow_mut().clear();
        control.retries.borrow_mut().clear();
        tell(Vec::new());
    }
    Ok(())
}

type Job<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;
async fn watch(
    bus: &Connection,
    control: &Control,
    changes: &Receiver<Devices>,
    devices: &mut Devices,
    tell: &impl Fn(Vec<Headset>),
) {
    let known = RefCell::new(BTreeMap::<String, Headset>::new());
    let publish = || tell(known.borrow().values().cloned().collect());
    let mut jobs = BTreeMap::<String, Job<'_>>::new();
    loop {
        while let Ok(next) = changes.try_recv() {
            *devices = next;
        }
        control.retries.borrow_mut().retain(|path, _| devices.contains_key(path));
        jobs.retain(|path, _| devices.contains_key(path));
        control.commands.borrow_mut().retain(|path, _| devices.contains_key(path));
        known.borrow_mut().retain(|path, _| devices.contains_key(path));
        publish();
        for (path, address) in devices.iter() {
            if jobs.contains_key(path) {
                continue;
            }
            let path = path.clone();
            let address = address.clone();
            let known = &known;
            let publish = &publish;
            jobs.insert(
                path.clone(),
                Box::pin(async move {
                    loop {
                        let (retry, again) = async_channel::bounded(1);
                        control.retries.borrow_mut().insert(path.clone(), retry);
                        let identify = async {
                            let Ok(device) = Proxy::new(bus, "org.bluez", path.as_str(), "org.bluez.Device1").await
                            else {
                                return std::future::pending().await;
                            };
                            // If discovery is still in progress the property may arrive after Connected.
                            let mut aliases = device.receive_property_changed::<String>("Modalias").await;
                            while let Some(value) = aliases.next().await {
                                if let Ok(id) = value.get().await
                                    && let Some(model) = airpods::model(&id)
                                {
                                    return Some(model);
                                }
                            }
                            std::future::pending().await
                        };
                        let restart = async {
                            let _ = again.recv().await;
                            None
                        };
                        let Some(model) = or(restart, identify).await else { continue };
                        control.retries.borrow_mut().remove(&path);
                        let (tx, rx) = async_channel::bounded(1);
                        control.commands.borrow_mut().insert(path.clone(), (tx, Advanced::default()));
                        let report = |state: airpods::State, pending, control_held| {
                            if let Some((_, settings)) = control.commands.borrow_mut().get_mut(&path) {
                                *settings = state.advanced;
                            }
                            known.borrow_mut().insert(
                                path.clone(),
                                Headset {
                                    path: path.clone(),
                                    model: model.art.into(),
                                    left: state.left,
                                    right: state.right,
                                    case: state.case,
                                    single: state.single,
                                    worn: state.worn,
                                    mode: state.noise,
                                    modes: model.modes.to_vec(),
                                    unanswered: state.unanswered,
                                    advanced: state.advanced,
                                    pending,
                                    control_held,
                                },
                            );
                            publish();
                        };
                        report(airpods::State::default(), None, false);
                        airpods::serve(&address, model, rx, report).await;
                        control.commands.borrow_mut().remove(&path);
                        let (retry, again) = async_channel::bounded(1);
                        control.retries.borrow_mut().insert(path.clone(), retry);
                        let _ = again.recv().await;
                    }
                }),
            );
        }
        let serve = poll_fn(|cx| {
            for job in jobs.values_mut() {
                let _ = job.as_mut().poll(cx);
            }
            Poll::Pending
        });
        let Ok(next) = or(changes.recv(), serve).await else { break };
        *devices = next;
    }
}

#[cfg(test)]
mod tests;

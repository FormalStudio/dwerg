//! The drives that can be taken out, from UDisks, for as long as something of them is mounted.

use std::{
    collections::HashMap,
    ffi::{CString, OsStr},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

use futures_lite::StreamExt;
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    fdo::{DBusProxy, ManagedObjects, ObjectManagerProxy},
    message::{Message, Type},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const UDISKS: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";

/// A drive that can be taken out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// What UDisks knows it by.
    pub id: OwnedObjectPath,
    /// Its maker and model.
    pub name: String,
    /// What of it is mounted.
    pub volumes: Vec<Volume>,
    /// The parts of it that were opened with a password.
    locks: Vec<OwnedObjectPath>,
    leaves: Leaves,
}

/// Something mounted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// Its label, or that of the folder.
    pub name: String,
    /// Where its files are.
    pub folder: PathBuf,
    id: OwnedObjectPath,
}

/// What makes a drive safe to take out once nothing of it is mounted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaves {
    Ejected,
    Off,
    /// It needs no more than that.
    AsItIs,
}

type Properties = HashMap<String, OwnedValue>;

fn is(of: &Properties, name: &str) -> bool {
    of.get(name).is_some_and(|value| matches!(**value, Value::Bool(true)))
}

fn text(of: &Properties, name: &str) -> String {
    of.get(name).and_then(|value| <&str>::try_from(value).ok()).unwrap_or_default().trim().to_owned()
}

fn path(of: &Properties, name: &str) -> Option<OwnedObjectPath> {
    let path = OwnedObjectPath::try_from(of.get(name)?.try_clone().ok()?).ok()?;
    (path.as_str() != "/").then_some(path)
}

/// Where a file system is mounted first. UDisks has a zero at the end of each path.
fn folder(filesystem: &Properties) -> Option<PathBuf> {
    let points = Vec::<Vec<u8>>::try_from(filesystem.get("MountPoints")?.try_clone().ok()?).ok()?;
    let first = CString::from_vec_with_nul(points.into_iter().next()?).ok()?;
    Some(OsStr::from_bytes(first.as_bytes()).into())
}

/// The drives in all that UDisks has.
fn drives(all: &ManagedObjects) -> Vec<Drive> {
    let of = |path: &OwnedObjectPath, interface: &str| -> Option<Properties> {
        let interfaces = all.get(path)?;
        let (_, properties) = interfaces.iter().find(|(name, _)| name.as_str() == interface)?;
        properties.iter().map(|(name, value)| Some((name.clone(), value.try_clone().ok()?))).collect()
    };
    let mut drives: Vec<Drive> = Vec::new();
    for id in all.keys() {
        let (Some(block), Some(folder)) = (of(id, BLOCK), of(id, FILESYSTEM).and_then(|of| folder(&of))) else {
            continue;
        };
        if is(&block, "HintSystem") || is(&block, "HintIgnore") {
            continue;
        }
        // What was opened with a password is a device of its own, and the drive that of the one it is in.
        let lock = path(&block, "CryptoBackingDevice");
        let on = lock.as_ref().and_then(|lock| of(lock, BLOCK)).as_ref().and_then(|block| path(block, "Drive"));
        let Some(on) = on.or_else(|| path(&block, "Drive")) else { continue };
        let Some(drive) = of(&on, DRIVE) else { continue };
        let is_outside = is(&drive, "Removable") || matches!(&*text(&drive, "ConnectionBus"), "usb" | "sdio");
        if !is_outside {
            continue;
        }
        let label = [text(&block, "HintName"), text(&block, "IdLabel")].into_iter().find(|name| !name.is_empty());
        let last = || folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        let volume = Volume { name: label.unwrap_or_else(last), folder: folder.clone(), id: id.clone() };
        let at = drives.iter().position(|drive| drive.id == on).unwrap_or_else(|| {
            let name = [text(&drive, "Vendor"), text(&drive, "Model")].join(" ").trim().to_owned();
            let leaves = match () {
                () if is(&drive, "Ejectable") => Leaves::Ejected,
                () if is(&drive, "CanPowerOff") => Leaves::Off,
                () => Leaves::AsItIs,
            };
            drives.push(Drive { id: on, name, volumes: Vec::new(), locks: Vec::new(), leaves });
            drives.len() - 1
        });
        drives[at].volumes.push(volume);
        drives[at].locks.extend(lock);
    }
    for drive in &mut drives {
        drive.volumes.sort_by(|a, b| (&a.name, &a.folder).cmp(&(&b.name, &b.folder)));
    }
    drives.sort_by(|a, b| (&a.name, a.id.as_str()).cmp(&(&b.name, b.id.as_str())));
    drives
}

/// Whether a signal of UDisks can change which drives there are. The health of a disk is told all the time.
fn matters(message: &Message) -> bool {
    let header = message.header();
    match header.member().map(|member| member.as_str()) {
        Some("InterfacesAdded" | "InterfacesRemoved") => true,
        Some("PropertiesChanged") => {
            let body = message.body();
            let interface = body.deserialize::<(String, HashMap<String, Value<'_>>, Vec<String>)>();
            interface.is_ok_and(|(interface, ..)| [DRIVE, BLOCK, FILESYSTEM].contains(&&*interface))
        }
        _ => false,
    }
}

/// The way to UDisks. A clone is the same one.
#[derive(Clone, Debug)]
pub struct Drives(Connection);

impl Drives {
    /// On a connection of its own: a drive has everything written that waits for it before it lets go, however long that
    /// takes, and the shell's own connection ends a call that is late.
    pub async fn connect() -> zbus::Result<Self> {
        Ok(Self(Builder::system()?.build().await?))
    }

    /// Tells `hear` which drives there are, now and with every change. It returns when the bus has gone.
    pub async fn follow(&self, mut hear: impl FnMut(Vec<Drive>)) -> zbus::Result<()> {
        let bus = &self.0;
        let rule = |from: &'static str| MatchRule::builder().msg_type(Type::Signal).sender(from);
        let owner = rule("org.freedesktop.DBus")?.member("NameOwnerChanged")?.arg(0, UDISKS)?.build();
        let mut changes = MessageStream::for_match_rule(rule(UDISKS)?.path_namespace(ROOT)?.build(), bus, None).await?;
        let mut owners = MessageStream::for_match_rule(owner, bus, None).await?;
        let dbus = DBusProxy::new(bus).await?;
        // Nothing starts it again and again when it can not run.
        dbus.start_service_by_name(UDISKS.try_into()?, 0).await.ok();
        let objects = ObjectManagerProxy::new(bus, UDISKS, ROOT).await?;
        let mut last = None;
        loop {
            let all = match dbus.name_has_owner(UDISKS.try_into()?).await? {
                true => objects.get_managed_objects().await.unwrap_or_default(),
                false => ManagedObjects::default(),
            };
            let now = drives(&all);
            if last.as_ref() != Some(&now) {
                hear(now.clone());
                last = Some(now);
            }
            let change = async {
                loop {
                    let message = changes.next().await?;
                    if message.is_ok_and(|message| matters(&message)) {
                        return Some(());
                    }
                }
            };
            let owner = async { owners.next().await.map(drop) };
            if futures_lite::future::or(change, owner).await.is_none() {
                return Ok(());
            }
        }
    }

    /// Makes a drive safe to take out: all of it is written and unmounted.
    pub async fn eject(&self, drive: &Drive) -> zbus::Result<()> {
        let options = HashMap::<&str, Value<'_>>::new();
        let call = async |of: &OwnedObjectPath, interface: &str, method: &str| {
            self.0.call_method(Some(UDISKS), of, Some(interface), method, &options).await.map(drop)
        };
        for volume in &drive.volumes {
            call(&volume.id, FILESYSTEM, "Unmount").await?;
        }
        for lock in &drive.locks {
            call(lock, ENCRYPTED, "Lock").await?;
        }
        match drive.leaves {
            Leaves::Ejected => call(&drive.id, DRIVE, "Eject").await,
            Leaves::Off => call(&drive.id, DRIVE, "PowerOff").await,
            Leaves::AsItIs => Ok(()),
        }
    }
}

/// Whether a drive could not be taken out because an app has a file of it open.
pub fn is_busy(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..) if name.as_str() == "org.freedesktop.UDisks2.Error.DeviceBusy")
}

/// Has the user's file manager show a folder.
pub async fn show(folder: &std::path::Path, token: &str) -> zbus::Result<()> {
    let manager = "org.freedesktop.FileManager1";
    let Ok(uri) = url::Url::from_file_path(folder) else { return Ok(()) };
    let bus = crate::bus::session().await?;
    let to = "/org/freedesktop/FileManager1";
    bus.call_method(Some(manager), to, Some(manager), "ShowFolders", &(vec![uri.as_str()], token)).await.map(drop)
}

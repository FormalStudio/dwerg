//! The drives that can be taken out, from UDisks, for as long as something of them is mounted.

use std::{
    collections::HashMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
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
    /// What of it is mounted for the user.
    pub volumes: Vec<Volume>,
    /// Whether that is all of it that is mounted. The system can have been started from it.
    pub can_eject: bool,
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

/// Where a file system is mounted. UDisks has a zero at the end of each path.
fn folders(filesystem: &Properties) -> Vec<PathBuf> {
    let points = filesystem.get("MountPoints").and_then(|points| points.try_clone().ok());
    let points = points.and_then(|points| Vec::<Vec<u8>>::try_from(points).ok()).unwrap_or_default();
    points.iter().map(|point| OsStr::from_bytes(point.strip_suffix(&[0]).unwrap_or(point)).into()).collect()
}

/// Whether something is mounted where it is for the user, and not for the system. UDisks does not promise to say so.
fn is_for_user(folder: &Path, home: Option<&Path>) -> bool {
    let is_in_home = home.is_some_and(|home| home.parent().is_some() && folder != home && folder.starts_with(home));
    is_in_home || ["/run/media", "/media", "/mnt"].iter().any(|place| folder.starts_with(place))
}

/// The drives in all that UDisks has.
fn drives(all: &ManagedObjects, home: Option<&Path>) -> Vec<Drive> {
    let of = |path: &OwnedObjectPath, interface: &str| -> Option<Properties> {
        let interfaces = all.get(path)?;
        let (_, properties) = interfaces.iter().find(|(name, _)| name.as_str() == interface)?;
        properties.iter().map(|(name, value)| Some((name.clone(), value.try_clone().ok()?))).collect()
    };
    let mut drives: Vec<Drive> = Vec::new();
    for id in all.keys() {
        let (Some(block), Some(filesystem)) = (of(id, BLOCK), of(id, FILESYSTEM)) else { continue };
        let folders = folders(&filesystem);
        let Some(folder) = folders.first() else { continue };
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
        let at = drives.iter().position(|drive| drive.id == on).unwrap_or_else(|| {
            let name = [text(&drive, "Vendor"), text(&drive, "Model")].join(" ").trim().to_owned();
            let leaves = match () {
                () if is(&drive, "Ejectable") => Leaves::Ejected,
                () if is(&drive, "CanPowerOff") => Leaves::Off,
                () => Leaves::AsItIs,
            };
            drives.push(Drive { id: on, name, volumes: Vec::new(), can_eject: true, locks: Vec::new(), leaves });
            drives.len() - 1
        });
        let drive = &mut drives[at];
        let is_hidden = is(&block, "HintSystem") || is(&block, "HintIgnore");
        drive.can_eject &= !is_hidden && folders.iter().all(|folder| is_for_user(folder, home));
        if !is_hidden && is_for_user(folder, home) {
            let name = label.unwrap_or_else(last);
            drive.volumes.push(Volume { name, folder: folder.clone(), id: id.clone() });
            drive.locks.extend(lock);
        }
    }
    drives.retain(|drive| !drive.volumes.is_empty());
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
        let (mut last, home) = (None, std::env::home_dir());
        loop {
            let all = match dbus.name_has_owner(UDISKS.try_into()?).await? {
                true => objects.get_managed_objects().await.unwrap_or_default(),
                false => ManagedObjects::default(),
            };
            let now = drives(&all, home.as_deref());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_mounted_for_the_user_is_below_the_folders_for_it() {
        let is = |folder: &str, home: &str| is_for_user(Path::new(folder), Some(Path::new(home)));
        for folder in ["/run/media/me/Work", "/media/Work", "/mnt", "/home/me/Work"] {
            assert!(is(folder, "/home/me"), "{folder}");
        }
        for folder in ["/", "/boot", "/home", "/home/me", "/home/me2/Work", "/mntx", "/run/initramfs/live"] {
            assert!(!is(folder, "/home/me"), "{folder}");
        }
        assert!(!is("/boot", "/") && !is("/boot", ""));
    }
}

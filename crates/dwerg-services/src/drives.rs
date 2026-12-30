//! The drives that can be taken out, from UDisks, for as long as something of them is mounted.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule,
    connection::Builder,
    fdo::{DBusProxy, ManagedObjects, ObjectManagerProxy},
    message::{Message, Type},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use crate::{
    bus::{self, Again, Heard, Inbox, owner},
    notify::{self, Notification, Press, Presses, Shown},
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
        if !is_outside(&drive) {
            continue;
        }
        let label = [text(&block, "HintName"), text(&block, "IdLabel")].into_iter().find(|name| !name.is_empty());
        let last = || folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        let at = drives.iter().position(|drive| drive.id == on).unwrap_or_else(|| {
            let (name, leaves) = (named(&drive), leaves(&drive));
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
        let is_change = |message: &Message| owner(message).is_some() || matters(message);
        let mut changes = bus::hear_from(bus, UDISKS, [says()?], Again::when(is_change)).await?;
        // Nothing starts it again and again when it can not run.
        DBusProxy::new(bus).await?.start_service_by_name(UDISKS.try_into()?, 0).await.ok();
        let (mut last, home) = (None, std::env::home_dir());
        loop {
            let now = drives(&self.objects().await?, home.as_deref());
            if last.as_ref() != Some(&now) {
                hear(now.clone());
                last = Some(now);
            }
            if changes.next().await.is_none() {
                return Ok(());
            }
        }
    }

    async fn objects(&self) -> zbus::Result<ManagedObjects> {
        if !DBusProxy::new(&self.0).await?.name_has_owner(UDISKS.try_into()?).await? {
            return Ok(ManagedObjects::default());
        }
        Ok(ObjectManagerProxy::new(&self.0, UDISKS, ROOT).await?.get_managed_objects().await.unwrap_or_default())
    }

    /// Does what the button of a notification says.
    async fn pressed(&self, id: OwnedObjectPath, action: &str, user: &Connection, token: &str) -> Done {
        let (mut name, home) = (String::new(), std::env::home_dir());
        let does = async {
            let all = self.objects().await?;
            let Some(connected) = connected(&all, home.as_deref()).remove(&id) else { return Ok(false) };
            name.clone_from(&connected.name);
            if action == OPEN[0] {
                let mounted = connected.files.iter().find_map(|(_, folder)| folder.clone());
                let folder = match (mounted, connected.files.first()) {
                    (Some(folder), _) => folder,
                    (None, Some((files, _))) => self.mount(files).await?,
                    (None, None) => return Ok(false),
                };
                show_on(user, &folder, token).await?;
                return Ok(false);
            }
            let mounted = drives(&all, home.as_deref()).into_iter().find(|drive| drive.id == id);
            if connected.files.iter().any(|(_, folder)| folder.is_some()) {
                let Some(drive) = mounted.filter(|drive| drive.can_eject) else {
                    return Err(zbus::Error::Failure("it has something for the system".into()));
                };
                self.eject(&drive).await?;
                return Ok(false);
            }
            let Connected { name, leaves, .. } = connected;
            let drive = Drive { id: id.clone(), name, volumes: Vec::new(), can_eject: true, locks: Vec::new(), leaves };
            self.eject(&drive).await.map(|()| true)
        };
        let done: zbus::Result<bool> = does.await;
        let failed = done.as_ref().err().map(|error| {
            tracing::info!("a drive: {}", crate::bus::name_of(error));
            match action {
                _ if is_busy(error) => (IN_USE, CLOSE_FILES),
                "open" => (NOT_OPENED, TRY_AGAIN),
                _ => (NOT_EJECTED, CLOSE_FILES),
            }
        });
        Done { drive: id, name, failed, let_go: done.unwrap_or_default() }
    }

    /// Mounts a file system for the user, and says where.
    async fn mount(&self, files: &OwnedObjectPath) -> zbus::Result<PathBuf> {
        let options = HashMap::<&str, Value<'_>>::new();
        let said = self.0.call_method(Some(UDISKS), files, Some(FILESYSTEM), "Mount", &options).await?;
        Ok(said.body().deserialize::<String>()?.into())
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

/// What notifications say of a drive: a title and a text.
const CONNECTED: &str = "Drive Connected";
const SAFE: &str = "Safe to Remove";
const IN_USE: &str = "Drive in Use";
const NOT_OPENED: &str = "Drive Not Opened";
const NOT_EJECTED: &str = "Drive Not Ejected";
const CLOSE_FILES: &str = "Close its files and try again.";
const TRY_AGAIN: &str = "Take it out and connect it again.";
const OPEN: [&str; 2] = ["open", "Open"];
const EJECT: [&str; 2] = ["eject", "Eject"];
const ICON: &str = "drive-removable-media-symbolic";

/// A drive that is there, mounted or not.
#[derive(Clone, Debug)]
struct Connected {
    name: String,
    leaves: Leaves,
    /// Its file systems, each with a folder that it is mounted in.
    files: Vec<(OwnedObjectPath, Option<PathBuf>)>,
}

impl Connected {
    fn mounted(&self) -> HashSet<OwnedObjectPath> {
        self.files.iter().filter(|(_, folder)| folder.is_some()).map(|(id, _)| id.clone()).collect()
    }
}

/// The drives that can be taken out and have something for the user on them, which can be locked still. One that the system
/// runs from is none.
fn connected(all: &ManagedObjects, home: Option<&Path>) -> HashMap<OwnedObjectPath, Connected> {
    let of = |path: &OwnedObjectPath, interface: &str| -> Option<&HashMap<String, OwnedValue>> {
        all.get(path)?.iter().find(|(name, _)| name.as_str() == interface).map(|(_, properties)| properties)
    };
    let mut found: HashMap<_, Connected> = HashMap::new();
    let mut of_system = HashSet::new();
    for id in all.keys() {
        let (Some(block), files) = (of(id, BLOCK), of(id, FILESYSTEM)) else { continue };
        if files.is_none() && of(id, ENCRYPTED).is_none() {
            continue;
        }
        let lock = path(block, "CryptoBackingDevice");
        let on = lock.and_then(|lock| path(of(&lock, BLOCK)?, "Drive")).or_else(|| path(block, "Drive"));
        let Some((on, drive)) = on.and_then(|on| Some((on.clone(), of(&on, DRIVE)?))) else { continue };
        if !is_outside(drive) {
            continue;
        }
        let folders = files.map(folders).unwrap_or_default();
        if folders.iter().any(|folder| !is_for_user(folder, home)) {
            of_system.insert(on.clone());
        }
        if is(block, "HintSystem") || is(block, "HintIgnore") {
            continue;
        }
        let connected = found.entry(on).or_insert_with(|| Connected {
            name: named(drive),
            leaves: leaves(drive),
            files: Vec::new(),
        });
        connected.files.extend(files.map(|_| (id.clone(), folders.into_iter().next())));
    }
    found.retain(|id, _| !of_system.contains(id));
    found.values_mut().for_each(|drive| drive.files.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str())));
    found
}

fn is_outside(drive: &Properties) -> bool {
    is(drive, "Removable") || matches!(&*text(drive, "ConnectionBus"), "usb" | "sdio")
}

fn named(drive: &Properties) -> String {
    [text(drive, "Vendor"), text(drive, "Model")].join(" ").trim().to_owned()
}

fn leaves(drive: &Properties) -> Leaves {
    match () {
        () if is(drive, "Ejectable") => Leaves::Ejected,
        () if is(drive, "CanPowerOff") => Leaves::Off,
        () => Leaves::AsItIs,
    }
}

/// A drive that the user has been told of.
struct Told {
    name: String,
    /// Its notification, or none.
    notice: Shown,
    /// Whether that says that it can be taken out.
    is_safe: bool,
    /// What of it is mounted.
    mounted: HashSet<OwnedObjectPath>,
    /// The last of that was unmounted by a signal, which can be older than what is mounted now.
    is_let_go: bool,
}

/// What came of a button.
struct Done {
    drive: OwnedObjectPath,
    name: String,
    /// The title that says what went wrong, and why.
    failed: Option<(&'static str, &'static str)>,
    /// It has let go without anything that was mounted, so nothing else says so.
    let_go: bool,
}

/// Everything that UDisks says of its drives.
fn says() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder().msg_type(Type::Signal).sender(UDISKS)?.path_namespace(ROOT)?.build())
}

/// The file system that is mounted or unmounted, by a signal, and whether it is mounted nowhere any more. One that is pulled
/// out has no such signal: it is gone.
fn mounts(message: &Message) -> Option<(OwnedObjectPath, bool)> {
    let header = message.header();
    if header.member().is_none_or(|member| member.as_str() != "PropertiesChanged") {
        return None;
    }
    let body = message.body();
    let (interface, changed, _): (String, Properties, Vec<String>) = body.deserialize().ok()?;
    let is_said = interface == FILESYSTEM && changed.contains_key("MountPoints");
    let path = header.path().filter(|_| is_said)?.to_owned().into();
    Some((path, folders(&changed).is_empty()))
}

/// File systems that wait. A drive has fewer.
const MAX_UNMOUNTED: usize = 64;

/// What UDisks says for [`tell`]. The state is read again after each change, and only a signal tells an end from a drive that
/// is pulled out.
#[derive(Default)]
struct Changes {
    /// Another UDisks is there, or none. What the one before it said does not count.
    is_restarted: bool,
    unmounted: Vec<OwnedObjectPath>,
    /// There was no room for one of those.
    is_missed: bool,
    is_changed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Restarted,
    Unmounted(OwnedObjectPath),
    Unknown,
    Changed,
}

impl Inbox for Changes {
    fn put(&mut self, message: &Message) {
        if owner(message).is_some() {
            *self = Self { is_restarted: true, ..Self::default() };
            return;
        }
        if let Some((files, is_unmounted)) = mounts(message) {
            self.unmounted.retain(|other| *other != files);
            if is_unmounted && self.unmounted.len() == MAX_UNMOUNTED {
                self.unmounted.clear();
                self.is_missed = true;
            } else if is_unmounted {
                self.unmounted.push(files);
            }
        }
        self.is_changed = self.is_changed || matters(message);
    }
}

impl Changes {
    fn take(&mut self) -> Option<Change> {
        if std::mem::take(&mut self.is_restarted) {
            return Some(Change::Restarted);
        }
        if std::mem::take(&mut self.is_missed) {
            return Some(Change::Unknown);
        }
        let unmounted = self.unmounted.pop().map(Change::Unmounted);
        unmounted.or_else(|| std::mem::take(&mut self.is_changed).then_some(Change::Changed))
    }
}

/// Tells the user on their bus of each drive that comes, with a button that opens it and one that lets go of it, and of each
/// that can be taken out again, whatever program has let go of it. It returns when a bus has gone.
pub async fn tell(service: &Drives, user: &Connection) -> zbus::Result<()> {
    let bus = &service.0;
    let mut changes: Heard<Changes> = bus::hear_from(bus, UDISKS, [says()?], Changes::default()).await?;
    let mut presses = Presses::new(user).await?;
    let (does, done) = async_channel::unbounded::<Done>();
    let mut known: HashMap<OwnedObjectPath, Told> = HashMap::new();
    let home = std::env::home_dir();
    // What is there already is no news.
    let mut is_news = false;
    // Which file systems were unmounted is not known, and what is mounted now has to tell.
    let mut is_unknown = false;
    enum Happened {
        Changed(Change),
        Pressed(Press),
        Done(Done),
    }
    loop {
        let now = connected(&service.objects().await?, home.as_deref());
        for (id, told) in &mut known {
            let there = now.get(id).map(Connected::mounted);
            if is_unknown && let Some(there) = &there {
                told.is_let_go |= !told.mounted.is_empty() && there.is_empty();
                told.mounted.clone_from(there);
            }
            if std::mem::take(&mut told.is_let_go) && there.is_none_or(|there| there.is_empty()) {
                told.is_safe_now(user).await;
            }
        }
        is_unknown = false;
        let gone: Vec<_> = known.extract_if(|id, _| !now.contains_key(id)).map(|(_, told)| told).collect();
        // One that is switched off is gone as well, and that it can be taken out stays true.
        for mut told in gone.into_iter().filter(|told| !told.is_safe) {
            told.put_away(user).await;
        }
        for (id, drive) in now {
            let mounted = drive.mounted();
            if let Some(told) = known.get_mut(&id) {
                told.mounted.extend(mounted);
                if told.is_safe && !told.mounted.is_empty() {
                    told.put_away(user).await;
                }
                continue;
            }
            let notice = if is_news {
                let buttons: &[_] = if drive.files.is_empty() { &[EJECT] } else { &[OPEN, EJECT] };
                say(user, None, [CONNECTED, &drive.name], buttons).await
            } else {
                Shown::default()
            };
            known.insert(id, Told { name: drive.name, notice, is_safe: false, mounted, is_let_go: false });
        }
        is_news = true;
        // Until something can have changed which drives there are.
        loop {
            let changed = async { changes.next_of(Changes::take).await.map(Happened::Changed) };
            let press = async { presses.next().await.map(Happened::Pressed) };
            let done = async { done.recv().await.ok().map(Happened::Done) };
            let Some(happened) = future::or(changed, future::or(press, done)).await else {
                return Ok(());
            };
            match happened {
                Happened::Changed(Change::Unmounted(files)) => {
                    if let Some(told) = known.values_mut().find(|told| told.mounted.contains(&files)) {
                        told.mounted.remove(&files);
                        told.is_let_go |= told.mounted.is_empty();
                    }
                }
                Happened::Changed(Change::Unknown) => is_unknown = true,
                Happened::Changed(Change::Changed) => break,
                Happened::Changed(Change::Restarted) => {
                    known.clear();
                    is_news = false;
                    break;
                }
                Happened::Pressed(Press { notice, action, token }) => {
                    let of = known.iter().find(|(_, told)| told.notice == notice);
                    let Some((id, _)) = of else { continue };
                    let (service, id, does, user) = (service.clone(), id.clone(), does.clone(), user.clone());
                    // Everything that waits is written first, which can take long.
                    let press = async move {
                        let done = service.pressed(id, &action, &user, &token).await;
                        does.try_send(done).ok();
                    };
                    bus.executor().spawn(press, "does what a notification of a drive has it do").detach();
                }
                Happened::Done(Done { drive, name, failed, let_go }) => match (known.get_mut(&drive), failed) {
                    (Some(told), Some((title, why))) => {
                        told.notice = say(user, Some(&told.notice), [title, why], &[EJECT]).await;
                    }
                    (Some(told), None) if let_go => told.is_safe_now(user).await,
                    // It is switched off already.
                    (None, None) if let_go => {
                        say(user, None, [SAFE, &name], &[]).await;
                    }
                    _ => {}
                },
            }
        }
    }
}

impl Told {
    async fn is_safe_now(&mut self, user: &Connection) {
        self.notice = say(user, Some(&self.notice), [SAFE, &self.name], &[]).await;
        self.is_safe = true;
    }

    async fn put_away(&mut self, user: &Connection) {
        self.is_safe = false;
        notify::close(user, &std::mem::take(&mut self.notice)).await;
    }
}

/// Shows a notification in the place of another one, and returns which it is, or none when nobody shows any.
async fn say(user: &Connection, replaces: Option<&Shown>, [title, body]: [&str; 2], buttons: &[[&str; 2]]) -> Shown {
    notify::show(user, Notification { replaces, icon: ICON, title, body, buttons, ..Notification::default() }).await
}

/// Whether a drive could not be taken out because an app has a file of it open.
pub fn is_busy(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..) if name.as_str() == "org.freedesktop.UDisks2.Error.DeviceBusy")
}

/// Has the user's file manager show a folder.
pub async fn show(folder: &std::path::Path, token: &str) -> zbus::Result<()> {
    show_on(&crate::bus::session().await?, folder, token).await
}

async fn show_on(bus: &Connection, folder: &Path, token: &str) -> zbus::Result<()> {
    let manager = "org.freedesktop.FileManager1";
    let Ok(uri) = url::Url::from_file_path(folder) else { return Ok(()) };
    let to = "/org/freedesktop/FileManager1";
    bus.call_method(Some(manager), to, Some(manager), "ShowFolders", &(vec![uri.as_str()], token)).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::tests::{answer, flooded, owned, signal};

    #[test]
    fn a_disk_with_many_parts_holds_up_no_answer() {
        let signal = [ROOT, "org.freedesktop.DBus.ObjectManager", "InterfacesAdded"];
        let at = |name: &str| OwnedObjectPath::try_from(format!("{ROOT}/{name}")).unwrap();
        let answers = |call: &Message| {
            let drive = HashMap::from([("Removable", Value::from(true)), ("Model", Value::from("Stick"))]);
            let block = HashMap::from([("Drive", Value::from(at("stick").into_inner()))]);
            let files = HashMap::from([("MountPoints", Value::from(vec![b"/run/media/me/Work\0".to_vec()]))]);
            let all = HashMap::from([
                (at("stick"), HashMap::from([(DRIVE, drive)])),
                (at("sda1"), HashMap::from([(BLOCK, block), (FILESYSTEM, files)])),
            ]);
            answer(call, &all)
        };
        flooded(UDISKS, signal, &(), answers, async |bus| {
            let (tells, told) = async_channel::unbounded();
            let drives = Drives(bus.clone());
            let follows = drives.follow(|all| _ = tells.try_send(all.len()));
            let ends = async { follows.await.ok().and(None) };
            assert_eq!(future::or(ends, async { told.recv().await.ok() }).await, Some(1));
        });
    }

    #[test]
    fn what_is_mounted_again_or_was_said_by_another_udisks_is_not_let_go() {
        let at = |n: usize| format!("{ROOT}/part{n}");
        let mounts = |n: usize, folders: &[&str]| {
            let folders: Vec<_> = folders.iter().map(|folder| folder.as_bytes().to_vec()).collect();
            let body = (FILESYSTEM, HashMap::from([("MountPoints", Value::from(folders))]), Vec::<&str>::new());
            signal(":1.1", [&at(n), "org.freedesktop.DBus.Properties", "PropertiesChanged"], &body)
        };
        let unmounted = |n: usize| Some(Change::Unmounted(at(n).try_into().unwrap()));
        let mut all = Changes::default();
        for n in [1, 2] {
            all.put(&mounts(n, &[]));
        }
        all.put(&mounts(1, &["/mnt\0"]));
        assert_eq!([all.take(), all.take(), all.take()], [unmounted(2), Some(Change::Changed), None]);

        all.put(&mounts(1, &[]));
        all.put(&owned(UDISKS, ":1.2"));
        all.put(&mounts(3, &[]));
        assert_eq!([all.take(), all.take()], [Some(Change::Restarted), unmounted(3)]);
        assert_eq!([all.take(), all.take()], [Some(Change::Changed), None]);

        for n in 0..1000 {
            all.put(&mounts(n, &[]));
            assert!(all.unmounted.len() <= MAX_UNMOUNTED);
        }
        assert_eq!(all.take(), Some(Change::Unknown), "what is there is looked at again");
    }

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

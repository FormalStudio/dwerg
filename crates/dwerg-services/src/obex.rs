//! Files over Bluetooth, by obexd: [`send`] brings them to a device, and [`receive`] asks the user about each that comes
//! and puts it into their Downloads folder. Each is a notification that says how far it is.
//!
//! The names of devices and files are the user's, and go into no log.

use std::{
    collections::{HashMap, VecDeque},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use async_channel::Sender;
use fs_dbus::{Props, prop};
use futures_lite::{StreamExt, future};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    fdo::{DBusProxy, ObjectManagerProxy},
    interface,
    message::{Header, Type},
    zvariant::{OwnedObjectPath, Value},
};

use crate::{
    agents::{About, Asker, Check, Event, Kind, Question},
    bluetooth_agent::{BLUEZ, PATIENCE, label},
    bus::{self, Heard, Inbox, hear, name_of, owner, owners},
    live::connected,
    notify::{self, Notification, Offer, Outcome, Presses, Shown},
};

const OBEX: &str = "org.bluez.obex";
const ROOT: &str = "/org/bluez/obex";
const CLIENT: &str = "org.bluez.obex.Client1";
const PUSH: &str = "org.bluez.obex.ObjectPush1";
const TRANSFER: &str = "org.bluez.obex.Transfer1";
const SESSION: &str = "org.bluez.obex.Session1";
const MANAGER: &str = "org.bluez.obex.AgentManager1";
const PATH: &str = "/org/dwerg/obex";
/// How often a notification says how far a file is.
const OFTEN: Duration = Duration::from_secs(1);

const ICON: &str = "bluetooth-active-symbolic";
pub(crate) const STOP: [&str; 2] = ["cancel", "Cancel"];
pub(crate) const SHOW: [&str; 2] = ["show", "Show in Folder"];

/// Which way a file goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// To the device.
    Out,
    /// From it.
    In,
}

/// How a file does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// It is on its way: so many bytes, of so many where that is known.
    Runs(u64, Option<u64>),
    /// It is there, and one that was received is this file.
    Done(PathBuf),
    /// It is not.
    Failed(TransferError),
}

/// A file on its way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// What obexd knows it by, which no other one has while it runs.
    pub id: OwnedObjectPath,
    /// The name of the device.
    pub device: String,
    /// The name of the file.
    pub file: String,
    /// Which way it goes.
    pub way: Way,
    /// How it does.
    pub progress: Progress,
}

/// Why a file did not get there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransferError {
    /// The machine has no obexd.
    #[error("the machine cannot transfer files over Bluetooth")]
    NoService,
    /// Something of what was to be sent is no file that can be read.
    #[error("not a file that can be sent")]
    NotAFile,
    /// The device is not there, or takes no files.
    #[error("the device does not take files now")]
    Unreachable,
    /// The user has ended it.
    #[error("the transfer was cancelled")]
    Cancelled,
    /// The device has ended it, or it has gone away.
    #[error("the transfer has ended before all of it was there")]
    Stopped,
    /// The file is there and could not get its name in the Downloads folder.
    #[error("the file could not be saved")]
    NotSaved,
}

/// A device to send to.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    /// Its address.
    pub address: String,
    /// Its name, for the user.
    pub name: String,
}

async fn call(
    bus: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> zbus::Result<zbus::Message> {
    bus.call_method(Some(OBEX), path, Some(interface), method, body).await
}

async fn properties(bus: &Connection, path: &str, interface: &str) -> zbus::Result<Props> {
    call(bus, path, "org.freedesktop.DBus.Properties", "GetAll", &interface).await?.body().deserialize()
}

/// The connection of the obexd that runs, which is started for it.
async fn obexd(bus: &Connection) -> zbus::Result<String> {
    // By hand, for the names of the errors.
    let (name, path) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
    let owner = async || bus.call_method(Some(name), path, Some(name), "GetNameOwner", &OBEX).await;
    let there = match owner().await {
        Ok(there) => there,
        Err(_) => {
            bus.call_method(Some(name), path, Some(name), "StartServiceByName", &(OBEX, 0_u32)).await?;
            owner().await?
        }
    };
    there.body().deserialize()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Runs,
    Complete,
    Error,
}

/// What is new of a transfer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Moved {
    bytes: Option<u64>,
    status: Option<Status>,
}

impl Moved {
    fn read(about: &Props) -> Self {
        let status = prop::<String>(about, "Status").map(|status| match &*status {
            "complete" => Status::Complete,
            "error" => Status::Error,
            _ => Status::Runs,
        });
        Self { bytes: prop(about, "Transferred"), status }
    }

    /// Only the last number of bytes matters, and nothing comes after an end.
    fn add(&mut self, now: Self) {
        self.bytes = now.bytes.or(self.bytes);
        if !matches!(self.status, Some(Status::Complete | Status::Error)) {
            self.status = now.status.or(self.status);
        }
    }
}

async fn moved(bus: &Connection, obexd: &str, transfer: &OwnedObjectPath) -> zbus::Result<Moved> {
    let properties = Some("org.freedesktop.DBus.Properties");
    let said = bus.call_method(Some(obexd), transfer, properties, "GetAll", &TRANSFER).await?;
    Ok(Moved::read(&said.body().deserialize()?))
}

/// The transfers of a session that nobody follows yet. One that is sent says something before its number is known.
const MAX_TRANSFERS: usize = 64;

struct Watched {
    transfer: OwnedObjectPath,
    now: Moved,
    is_gone: bool,
}

/// What an obexd says of its transfers, and whether it has left. An end that came before it left is kept.
struct Transfers {
    obexd: String,
    /// The only one that matters, or the session that has those that do, once that is known.
    within: Option<OwnedObjectPath>,
    all: VecDeque<Watched>,
    has_left: bool,
    /// There was no room for one.
    is_missed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum News {
    Moved(Moved),
    /// It is gone, and has not said how it ended.
    Gone,
    /// Something of it can be missing.
    Unknown,
}

impl Transfers {
    fn matters(&self, transfer: &OwnedObjectPath) -> bool {
        let Some(within) = &self.within else { return true };
        transfer.strip_prefix(within.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    fn at(&mut self, transfer: OwnedObjectPath) -> Option<&mut Watched> {
        if !self.matters(&transfer) {
            return None;
        }
        let at = self.all.iter().position(|one| one.transfer == transfer).unwrap_or_else(|| {
            if self.all.len() == MAX_TRANSFERS {
                self.all.pop_front();
                self.is_missed = true;
            }
            self.all.push_back(Watched { transfer, now: Moved::default(), is_gone: false });
            self.all.len() - 1
        });
        self.all.get_mut(at)
    }

    fn take(&mut self, transfer: &OwnedObjectPath) -> Option<News> {
        let watched = self.all.iter_mut().find(|one| one.transfer == *transfer);
        let is_gone = watched.as_ref().is_some_and(|one| one.is_gone);
        let now = watched.map(|one| std::mem::take(&mut one.now)).filter(|now| *now != Moved::default());
        match now {
            Some(now) => Some(News::Moved(now)),
            None if is_gone || self.has_left => Some(News::Gone),
            None => std::mem::take(&mut self.is_missed).then_some(News::Unknown),
        }
    }
}

impl Inbox for Transfers {
    fn put(&mut self, message: &Message) {
        if let Some((name, new)) = owner(message) {
            self.has_left |= name == self.obexd && new.is_empty();
            return;
        }
        let (header, body) = (message.header(), message.body());
        if header.sender().is_none_or(|sender| sender.as_str() != self.obexd) {
            return;
        }
        match header.member().map(|member| member.as_str()) {
            Some("PropertiesChanged") => {
                let read = body.deserialize::<(String, Props, Vec<String>)>();
                let (Some(path), Ok((of, now, _))) = (header.path(), read) else { return };
                let now = Moved::read(&now);
                if of == TRANSFER
                    && now != Moved::default()
                    && let Some(watched) = self.at(path.to_owned().into())
                {
                    watched.now.add(now);
                }
            }
            Some("InterfacesRemoved") => {
                let Ok((path, of)) = body.deserialize::<(OwnedObjectPath, Vec<String>)>() else { return };
                if of.iter().any(|of| of == TRANSFER)
                    && let Some(watched) = self.at(path)
                {
                    watched.is_gone = true;
                }
            }
            _ => {}
        }
    }
}

/// Everything that one obexd says of its transfers, and its end. It is followed by its connection: it can give its name back
/// before the last file is there.
struct Signals {
    obexd: String,
    heard: Heard<Transfers>,
}

impl Signals {
    async fn new(bus: &Connection, obexd: String, within: Option<OwnedObjectPath>) -> zbus::Result<Self> {
        let says = MatchRule::builder().msg_type(Type::Signal).sender(&*obexd)?.build();
        let inbox = Transfers { obexd: obexd.clone(), within, all: VecDeque::new(), has_left: false, is_missed: false };
        let heard = hear(bus, [says, owners(&obexd)?], inbox).await?;
        if connected(bus, &obexd).await != Some(true) {
            return Err(zbus::Error::Failure("obexd has left".into()));
        }
        Ok(Self { obexd, heard })
    }

    /// What is new of a transfer.
    async fn next(&mut self, transfer: &OwnedObjectPath) -> News {
        self.heard.next_of(|all| all.take(transfer)).await.unwrap_or(News::Gone)
    }

    /// From here on only the transfers of this session are followed, and what others say takes no room.
    fn follow_only(&self, session: &OwnedObjectPath) {
        self.heard.with(|all| {
            all.within = Some(session.clone());
            let kept = std::mem::take(&mut all.all);
            all.all = kept.into_iter().filter(|one| all.matters(&one.transfer)).collect();
        });
    }

    /// Makes room, once it is known how one has ended.
    fn forget(&self, transfer: &OwnedObjectPath) {
        self.heard.with(|all| all.all.retain(|one| one.transfer != *transfer));
    }
}

/// Those of a notification. They live for ever, or the compiler could not send what shows them to another thread.
pub(crate) type Buttons = &'static [[&'static str; 2]];

/// The notification of files on their way.
pub(crate) struct Notice {
    user: Connection,
    icon: &'static str,
    pub id: Shown,
    title: String,
    /// When it was shown last, and with how much.
    last: Option<(Instant, u8)>,
}

impl Notice {
    pub fn new(user: &Connection, icon: &'static str, title: String) -> Self {
        Self { user: user.clone(), icon, id: Shown::default(), title, last: None }
    }

    /// Says how much of it is done, though not each time that it is told.
    pub async fn runs(&mut self, body: &str, done: u64, all: Option<u64>) {
        let percent = all.filter(|all| *all > 0).map_or(0, |all| (done.min(all) as u128 * 100 / all as u128) as u8);
        // The shell takes a whole one for the end.
        let percent = percent.min(99);
        if self.last.is_some_and(|(at, last)| at.elapsed() < OFTEN || last == percent) {
            return;
        }
        self.last = Some((Instant::now(), percent));
        self.shows(body, &[STOP], Some(percent)).await;
    }

    async fn shows(&mut self, body: &str, buttons: Buttons, progress: Option<u8>) {
        let (replaces, title) = (Some(&self.id), &*self.title);
        let what =
            Notification { replaces, icon: self.icon, title, body, buttons, progress, ..Notification::default() };
        self.id = notify::show(&self.user, what).await;
    }

    pub async fn ends(&mut self, title: String, body: &str, buttons: Buttons) {
        self.title = title;
        self.shows(body, buttons, None).await;
    }
}

/// How much there is besides the file that is followed: what was sent before it, and all.
type Whole = (u64, Option<u64>);

/// Follows a transfer to its end. `tell` hears each number of bytes.
#[allow(clippy::too_many_arguments, reason = "both ways have all of it")]
async fn follow(
    user: &Connection,
    transfer: &OwnedObjectPath,
    signals: &mut Signals,
    presses: &mut Presses,
    notice: &mut Notice,
    name: &str,
    (before, all): Whole,
    mut tell: impl FnMut(u64),
) -> Result<(), TransferError> {
    // It can be over before anybody looks.
    let mut now = moved(user, &signals.obexd, transfer).await.unwrap_or_default();
    loop {
        if let Some(done) = now.bytes {
            tell(done);
            notice.runs(name, before + done, all).await;
        }
        match now.status {
            Some(Status::Complete) => return Ok(()),
            Some(Status::Error) => return Err(TransferError::Stopped),
            _ => {}
        }
        enum Happened {
            News(News),
            Pressed,
        }
        let news = async { Happened::News(signals.next(transfer).await) };
        let pressed = async {
            loop {
                match presses.next().await {
                    Some(press) if press.notice == notice.id && press.action == STOP[0] => return Happened::Pressed,
                    Some(_) => {}
                    None => return future::pending().await,
                }
            }
        };
        let happened = future::or(news, pressed).await;
        now = match happened {
            Happened::News(News::Moved(now)) => now,
            Happened::News(News::Gone) => return Err(TransferError::Stopped),
            // One that is not there any more has ended, and nobody can say how.
            Happened::News(News::Unknown) => {
                moved(user, &signals.obexd, transfer).await.map_err(|_| TransferError::Stopped)?
            }
            Happened::Pressed => {
                user.call_method(Some(&*signals.obexd), transfer, Some(TRANSFER), "Cancel", &()).await.ok();
                return Err(TransferError::Cancelled);
            }
        };
    }
}

/// Ends once the user presses the button that stops it.
async fn stopped<T>(presses: &mut Presses, notice: &Shown) -> Result<T, TransferError> {
    while let Some(press) = presses.next().await {
        if press.notice == *notice && press.action == STOP[0] {
            return Err(TransferError::Cancelled);
        }
    }
    future::pending().await
}

/// A session with a device. obexd ends it and what it still sends where this is dropped, and so does the notification.
struct Sends {
    user: Connection,
    /// The session that obexd still makes. It can be there after whoever wanted it has gone, and only the answer says which.
    begins: Option<zbus::Task<zbus::Result<OwnedObjectPath>>>,
    session: Option<OwnedObjectPath>,
    notice: Shown,
}

impl Drop for Sends {
    fn drop(&mut self) {
        let (user, notice) = (self.user.clone(), std::mem::take(&mut self.notice));
        let (begins, session) = (self.begins.take(), self.session.take());
        let ends = async move {
            notify::close(&user, &notice).await;
            let session = match begins {
                Some(begins) => begins.await.ok().and_then(Result::ok),
                None => session,
            };
            if let Some(session) = session {
                call(&user, ROOT, CLIENT, "RemoveSession", &session).await.ok();
            }
        };
        self.user.executor().spawn(ends, "ends a session of files").detach();
    }
}

pub(crate) fn many(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Sends files to a device, one after the other, and says how each does. The user can end it at its notification. To drop
/// this ends it as well.
pub async fn send(
    user: &Connection,
    to: &Target,
    files: &[PathBuf],
    mut hear: impl FnMut(Transfer),
) -> Result<(), TransferError> {
    let sizes = files.iter().map(|file| {
        let about = fs::metadata(file).ok().filter(|about| file.is_absolute() && about.is_file())?;
        fs::File::open(file).ok().map(|_| about.len())
    });
    let sizes = sizes.collect::<Option<Vec<_>>>().filter(|sizes| !sizes.is_empty()).ok_or(TransferError::NotAFile)?;
    let failed = |error: zbus::Error| {
        tracing::info!("a file is not sent: {}", name_of(&error));
        let zbus::Error::MethodError(name, ..) = &error else { return TransferError::Unreachable };
        match name.as_str() {
            "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner" => {
                TransferError::NoService
            }
            _ => TransferError::Unreachable,
        }
    };
    let mut presses = Presses::new(user).await.map_err(failed)?;
    let mut notice = Notice::new(user, ICON, format!("Sending to {}", to.name));
    let all: u64 = sizes.iter().sum();
    notice.runs("Connecting", 0, None).await;
    let mut sends = Sends { user: user.clone(), begins: None, session: None, notice: notice.id.clone() };
    let mut sent = 0;
    let done = async {
        let signals = async { Signals::new(user, obexd(user).await?, None).await };
        let signals = async { signals.await.map_err(failed) };
        let mut signals = future::or(signals, stopped(&mut presses, &notice.id)).await?;
        let (own, address) = (user.clone(), to.address.clone());
        let begins = async move {
            let options = HashMap::from([("Target", Value::from("opp"))]);
            call(&own, ROOT, CLIENT, "CreateSession", &(address, options)).await?.body().deserialize()
        };
        let begins = sends.begins.insert(user.executor().spawn(begins, "begins a session of files"));
        let begins = async { begins.await.map_err(zbus::Error::from).flatten().map_err(failed) };
        let session = future::or(begins, stopped(&mut presses, &notice.id)).await;
        // One that was ended meanwhile is waited for where this is dropped.
        if session != Err(TransferError::Cancelled) {
            sends.begins = None;
        }
        let session = session?;
        sends.session = Some(session.clone());
        signals.follow_only(&session);
        for (file, size) in files.iter().zip(&sizes) {
            let path = file.to_str().ok_or(TransferError::NotAFile)?;
            let begun = call(user, &session, PUSH, "SendFile", &path).await.map_err(failed)?;
            let (id, _): (OwnedObjectPath, Props) = begun.body().deserialize().map_err(failed)?;
            let name = file_name(file);
            let mut says = |progress| {
                let (id, device, file) = (id.clone(), to.name.clone(), name.clone());
                hear(Transfer { id, device, file, way: Way::Out, progress });
            };
            says(Progress::Runs(0, Some(*size)));
            let tells = |done| says(Progress::Runs(done, Some(*size)));
            let whole = (sent, Some(all));
            let done = follow(user, &id, &mut signals, &mut presses, &mut notice, &name, whole, tells).await;
            signals.forget(&id);
            let (id, device, file) = (id.clone(), to.name.clone(), name.clone());
            let progress = done.map_or_else(Progress::Failed, |()| Progress::Done(path.into()));
            hear(Transfer { id, device, file, way: Way::Out, progress });
            done?;
            sent += size;
        }
        Ok(())
    };
    let done: Result<(), TransferError> = done.await;
    // It says how it ended, and stays.
    sends.notice = Shown::default();
    match done {
        Ok(()) => notice.ends(format!("Sent to {}", to.name), &many(files.len()), &[]).await,
        Err(TransferError::Cancelled) => notify::close(user, &notice.id).await,
        Err(TransferError::NoService) => {
            notice.ends(format!("Not Sent to {}", to.name), "Files need the package bluez-obex.", &[]).await;
        }
        Err(TransferError::Unreachable) => {
            let body = "The device does not take files now. Turn on Bluetooth there and try again.";
            notice.ends(format!("Not Sent to {}", to.name), body, &[]).await;
        }
        Err(_) => {
            notice.ends(format!("Not Sent to {}", to.name), "The device has ended the transfer.", &[]).await;
        }
    }
    done
}

/// The user's folder for what comes from elsewhere.
pub fn downloads() -> Option<PathBuf> {
    let home = env::home_dir().filter(|home| home.is_absolute())?;
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let dirs = fs::read_to_string(config.unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs"));
    Some(downloads_in(&dirs.unwrap_or_default(), &home).unwrap_or_else(|| home.join("Downloads")))
}

/// By `user-dirs.dirs`, whose paths are quoted for a shell.
fn downloads_in(dirs: &str, home: &Path) -> Option<PathBuf> {
    let line = dirs.lines().rev().find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = shlex::split(line)?.into_iter().next()?;
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
    }
}

/// The name for a file that a device sends, which can be anything: not hidden, in no other folder, and not too long.
fn safe(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().trim_start_matches('.');
    if name.is_empty() {
        return "File".into();
    }
    // What makes it hidden and unfinished is added, and a number, and a name has 255 bytes at most.
    let (start, end) = parts(name);
    let end = if end.len() > 20 { "" } else { end };
    format!("{}{end}", &start[..start.floor_char_boundary(200)])
}

/// A name and what says its kind, with the dot.
fn parts(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// A name that no file of the folder has.
fn names(name: &str) -> impl Iterator<Item = String> {
    let (start, end) = parts(name);
    (1..=9999).map(move |number| if number == 1 { name.to_owned() } else { format!("{start} ({number}){end}") })
}

/// Makes the file that obexd writes into. It is hidden until all of it is there.
fn begin(folder: &Path, name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    for name in names(name) {
        let path = folder.join(format!(".{name}.part"));
        match fs::File::options().write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|_| path),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Gives it its name, and leaves every other file as it is.
fn finish(part: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    for name in names(name) {
        let path = folder.join(name);
        match renameat_with(CWD, part, CWD, &path, RenameFlags::NOREPLACE) {
            Err(rustix::io::Errno::EXIST) => {}
            // A file system without that, as some that are not Linux's own.
            Err(rustix::io::Errno::INVAL) if !path.exists() => return fs::rename(part, &path).map(|()| path),
            Err(rustix::io::Errno::INVAL) => {}
            done => return done.map(|()| path).map_err(Into::into),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.obex.Error")]
enum Failed {
    /// obexd takes any other error for a yes.
    Rejected(String),
}

fn rejected(why: &str) -> Failed {
    Failed::Rejected(why.into())
}

/// The questions that obexd still waits for, and the sessions from which every file is taken: each with the obexd that it is
/// of, since the next one begins to count again.
#[derive(Default)]
struct State {
    asks: Vec<Sender<()>>,
    taken: Vec<(String, OwnedObjectPath)>,
}

struct Agent {
    /// The machine's bus, with the names of the devices.
    system: Connection,
    user: Connection,
    asker: Asker,
    folder: PathBuf,
    state: Mutex<State>,
}

impl Agent {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who asks, which has to be obexd.
    async fn obex(&self, header: &Header<'_>) -> Result<String, Failed> {
        let owner =
            async { zbus::Result::Ok(DBusProxy::new(&self.user).await?.get_name_owner(OBEX.try_into()?).await?) };
        match owner.await {
            Ok(owner) if header.sender().is_some_and(|sender| *sender == *owner) => Ok(owner.to_string()),
            _ => Err(rejected("this is for obexd")),
        }
    }

    /// The name of the device at the other end of a session.
    async fn device(&self, session: &OwnedObjectPath) -> String {
        let named = async {
            let address = prop::<String>(&properties(&self.user, session, SESSION).await?, "Destination");
            let objects = ObjectManagerProxy::new(&self.system, BLUEZ, "/").await?.get_managed_objects().await?;
            let mut devices = objects.into_values().filter_map(|mut object| object.remove("org.bluez.Device1"));
            let device = devices.find(|device| address.is_some() && prop::<String>(device, "Address") == address);
            zbus::Result::Ok(label(&device.unwrap_or_default()))
        };
        named.await.unwrap_or_else(|_| label(&Props::new()))
    }

    /// Asks the user, and says whether that is for all that the session sends.
    async fn ask(&self, device: &str, file: &str, size: Option<u64>) -> Result<bool, Failed> {
        let (ends, ended) = async_channel::bounded::<()>(1);
        {
            let mut state = self.state();
            state.asks.retain(|ask| !ask.is_closed());
            state.asks.push(ends);
        }
        let mut asked = self.asker.ask(Question {
            kind: Kind::Receive,
            about: Some(About::File { device: device.to_owned(), file: file.to_owned(), size, more: 0, code: None }),
            title: format!("Take a File from \u{201c}{device}\u{201d}?"),
            message: size.map_or_else(|| file.to_owned(), |size| format!("{file}, {}", bytes(size))),
            checks: vec![Check { label: "Take all that it sends now".into(), on: false }],
            choices: vec!["Accept".into()],
            cancel: Some("Decline".into()),
            timeout: Some(PATIENCE),
            ..Question::default()
        });
        let over = async {
            ended.recv().await.ok();
            None
        };
        let answer = future::or(asked.answer(), over).await;
        answer.map(|answer| answer.checks.first() == Some(&true)).ok_or_else(|| rejected("the user does not take it"))
    }
}

/// A size as a file manager has it.
pub fn bytes(size: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "kB", "MB", "GB", "TB"];
    let (mut size, mut unit) = (size as f64, 0);
    while size >= 999.95 && unit + 1 < UNITS.len() {
        size /= 1000.;
        unit += 1;
    }
    if unit == 0 { format!("{size} {}", UNITS[unit]) } else { format!("{size:.1} {}", UNITS[unit]) }
}

#[interface(name = "org.bluez.obex.Agent1")]
impl Agent {
    async fn release(&self, #[zbus(header)] header: Header<'_>) -> Result<(), Failed> {
        self.cancel(header).await
    }

    async fn cancel(&self, #[zbus(header)] header: Header<'_>) -> Result<(), Failed> {
        self.obex(&header).await?;
        // To drop them is to end what waits.
        self.state().asks.clear();
        Ok(())
    }

    /// Whether to take a file, and where to.
    async fn authorize_push(
        &self,
        transfer: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<String, Failed> {
        let obex = self.obex(&header).await?;
        let gone = |_| rejected("the transfer is not there");
        let about = properties(&self.user, &transfer, TRANSFER).await.map_err(gone)?;
        let (name, size) = (safe(&prop::<String>(&about, "Name").unwrap_or_default()), prop::<u64>(&about, "Size"));
        let of =
            (obex.clone(), prop::<OwnedObjectPath>(&about, "Session").ok_or_else(|| rejected("it has no session"))?);
        let device = self.device(&of.1).await;
        let is_taken = self.state().taken.contains(&of);
        if !is_taken && self.ask(&device, &name, size).await? {
            self.state().taken.push(of);
        }
        let signals = Signals::new(&self.user, obex, Some(transfer.clone())).await.map_err(gone)?;
        let part = begin(&self.folder, &name).map_err(|error| {
            tracing::warn!("a file is not taken: {}", error.kind());
            rejected("there is no room for it")
        })?;
        let Some(path) = part.to_str().map(str::to_owned) else {
            fs::remove_file(&part).ok();
            return Err(rejected("the folder has no name that can be written"));
        };
        let (user, asker, folder) = (self.user.clone(), self.asker.clone(), self.folder.clone());
        let taking = Taking { user, asker, id: transfer, device, name, size, folder, part, signals: Some(signals) };
        self.user.executor().spawn(taking.run(), "a file from a device").detach();
        Ok(path)
    }
}

/// A file that the user has taken.
struct Taking {
    user: Connection,
    asker: Asker,
    id: OwnedObjectPath,
    device: String,
    name: String,
    size: Option<u64>,
    folder: PathBuf,
    /// Where obexd writes.
    part: PathBuf,
    signals: Option<Signals>,
}

impl Taking {
    fn says(&self, progress: Progress) {
        let (id, device, file) = (self.id.clone(), self.device.clone(), self.name.clone());
        self.asker.tell(Event::Received(Transfer { id, device, file, way: Way::In, progress }));
    }

    async fn run(mut self) {
        let mut notice = Notice::new(&self.user, ICON, format!("Receiving from {}", self.device));
        match self.comes(&mut notice).await {
            Ok(path) => {
                self.says(Progress::Done(path.clone()));
                self.offers(&notice.id, &path).await;
            }
            Err(error) => {
                self.says(Progress::Failed(error));
                let why = match error {
                    TransferError::Cancelled => return notify::close(&self.user, &notice.id).await,
                    TransferError::NotSaved => "It could not be saved in the Downloads folder.",
                    _ => "The device has ended the transfer.",
                };
                notice.ends(format!("Not Received from {}", self.device), why, &[]).await;
            }
        }
    }

    /// Waits until all of it is there, and gives it its name.
    async fn comes(&mut self, notice: &mut Notice) -> Result<PathBuf, TransferError> {
        self.says(Progress::Runs(0, self.size));
        // Whoever ends it at once is heard as well.
        let presses = Presses::new(&self.user).await;
        notice.runs(&self.name, 0, self.size).await;
        let mut signals = self.signals.take().ok_or(TransferError::Stopped)?;
        let this = &*self;
        let (tells, whole) = (|done| this.says(Progress::Runs(done, this.size)), (0, this.size));
        let done = match presses {
            Ok(mut presses) => {
                follow(&this.user, &this.id, &mut signals, &mut presses, notice, &this.name, whole, tells).await
            }
            Err(_) => Err(TransferError::Stopped),
        };
        if done.is_err() {
            // obexd leaves what has come of one whose size it was not told.
            fs::remove_file(&self.part).ok();
        }
        done?;
        finish(&self.part, &self.folder, &self.name).map_err(|error| {
            tracing::warn!("a file that was received is not saved: {}", error.kind());
            TransferError::NotSaved
        })
    }

    /// Says that it is there in the place of another notification, with a button that shows it, until that is pressed or the
    /// notification is gone.
    async fn offers(&self, replaces: &Shown, path: &Path) {
        let (title, body) = (format!("Received from {}", self.device), file_name(path));
        let buttons: Buttons = &[["default", SHOW[1]], SHOW];
        let what = Notification {
            replaces: Some(replaces),
            icon: ICON,
            title: &title,
            body: &body,
            buttons,
            ..Notification::default()
        };
        let Some(offer) = Offer::new(&self.user, what).await else { return };
        let Some(Outcome::Pressed { token, .. }) = offer.outcome().await else { return };
        if let Err(error) = show(&self.user, &[path], &token).await {
            tracing::warn!("a file that was received is not shown: {}", name_of(&error));
        }
    }
}

/// Has the user's file manager show files in their folder.
pub(crate) async fn show(user: &Connection, files: &[impl AsRef<Path>], token: &str) -> zbus::Result<()> {
    let uris: Vec<_> = files.iter().filter_map(|file| url::Url::from_file_path(file).ok()).collect();
    let uris: Vec<_> = uris.iter().map(url::Url::as_str).collect();
    if uris.is_empty() {
        return Ok(());
    }
    let (name, path) = ("org.freedesktop.FileManager1", "/org/freedesktop/FileManager1");
    user.call_method(Some(name), path, Some(name), "ShowItems", &(uris, token)).await.map(drop)
}

/// Asks the user about each file that a device sends, and puts what they take into the folder, which is [`downloads`]. It
/// has obexd run for as long as there is a BlueZ, since a device finds nothing to send to otherwise.
pub async fn receive(system: &Connection, user: &Connection, asker: &Asker, folder: PathBuf) -> zbus::Result<()> {
    let (own, state) = (user.clone(), Mutex::default());
    let agent = Agent { system: system.clone(), user: own, asker: asker.clone(), folder, state };
    user.object_server().at(PATH, agent).await?;
    let owner = |of: &'static str| {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender("org.freedesktop.DBus")?;
        zbus::Result::Ok(rule.member("NameOwnerChanged")?.arg(0, of)?.build())
    };
    let mut radios = MessageStream::for_match_rule(owner(BLUEZ)?, system, None).await?;
    let mut services = MessageStream::for_match_rule(owner(OBEX)?, user, None).await?;
    if DBusProxy::new(user).await?.name_has_owner(OBEX.try_into()?).await? {
        register(user).await;
    }
    if DBusProxy::new(system).await?.name_has_owner(BLUEZ.try_into()?).await? {
        bus::start(user, OBEX).await;
    }
    loop {
        let radio = async { radios.next().await.map(|change| (true, change)) };
        let service = async { services.next().await.map(|change| (false, change)) };
        let Some((is_radio, change)) = future::or(radio, service).await else { return Ok(()) };
        let (_, _, new): (String, String, String) = change?.body().deserialize()?;
        match is_radio {
            _ if new.is_empty() => {}
            true => bus::start(user, OBEX).await,
            false => register(user).await,
        }
    }
}

async fn register(user: &Connection) {
    let registers = async {
        let path = OwnedObjectPath::try_from(PATH)?;
        call(user, ROOT, MANAGER, "RegisterAgent", &path).await
    };
    if let Err(error) = registers.await {
        tracing::warn!("obexd asks somebody else about files: {}", name_of(&error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::tests::{answer, ask, by_hand, flooded, left, nothing, owned, private, signal, steps};
    use zbus::connection::Builder;

    const CHANGED: [&str; 3] = ["/transfer", "org.freedesktop.DBus.Properties", "PropertiesChanged"];

    fn says(what: &'static str, value: impl Into<Value<'static>>) -> (&'static str, Changes, Vec<String>) {
        (TRANSFER, HashMap::from([(what, value.into())]), Vec::new())
    }

    type Changes = HashMap<&'static str, Value<'static>>;

    #[test]
    fn a_transfer_that_says_much_holds_up_no_answer() {
        flooded(OBEX, CHANGED, &says("Transferred", 7_u64), nothing, async |user| {
            let transfer = OwnedObjectPath::try_from(CHANGED[0]).unwrap();
            let mut signals = Signals::new(user, obexd(user).await.unwrap(), None).await.unwrap();
            ask(user, OBEX).await;
            let now = Moved { bytes: Some(7), status: None };
            assert_eq!(signals.next(&transfer).await, News::Moved(now));
        });
    }

    #[test]
    fn an_end_stays_however_much_comes_after_it() {
        let transfer = |n: u32| OwnedObjectPath::try_from(format!("/transfer{n}")).unwrap();
        let mut all =
            Transfers { obexd: ":1.1".into(), within: None, all: VecDeque::new(), has_left: false, is_missed: false };
        let put = |all: &mut Transfers, from: &str, n: u32, body: &(&'static str, Changes, Vec<String>)| {
            all.put(&signal(from, [transfer(n).as_str(), CHANGED[1], CHANGED[2]], body));
        };
        put(&mut all, ":1.1", 0, &says("Status", "complete"));
        for bytes in 0..1000_u64 {
            put(&mut all, ":1.1", 0, &says("Transferred", bytes));
        }
        put(&mut all, ":1.9", 0, &says("Status", "error"));
        put(&mut all, ":1.1", 0, &says("Status", "active"));
        all.put(&owned(":1.1", ""));
        let now = Moved { bytes: Some(999), status: Some(Status::Complete) };
        assert_eq!(all.take(&transfer(0)), Some(News::Moved(now)));
        assert_eq!(all.take(&transfer(0)), Some(News::Gone));

        all.has_left = false;
        for n in 0..1000 {
            put(&mut all, ":1.1", n, &says("Status", "complete"));
        }
        assert_eq!(all.all.len(), MAX_TRANSFERS);
        assert_eq!(all.take(&transfer(0)), Some(News::Unknown), "it is asked for again");
    }

    #[test]
    fn the_transfers_of_others_take_no_room_of_a_session() {
        flooded(OBEX, CHANGED, &says("Transferred", 7_u64), nothing, async |user| {
            let path = |of: &str| OwnedObjectPath::try_from(of).unwrap();
            let signals = Signals::new(user, obexd(user).await.unwrap(), None).await.unwrap();
            let put = |of: &str| {
                let message = signal(&signals.obexd, [of, CHANGED[1], CHANGED[2]], &says("Status", "complete"));
                signals.heard.with(|all| all.put(&message));
            };
            put("/client/session1/transfer1");
            signals.follow_only(&path("/client/session1"));
            for n in 0..1000 {
                put(&format!("/client/session11/transfer{n}"));
            }
            let now = Moved { bytes: None, status: Some(Status::Complete) };
            let of = path("/client/session1/transfer1");
            assert_eq!(signals.heard.with(|all| (all.all.len(), all.take(&of))), (1, Some(News::Moved(now))));
        });
    }

    /// A file that is there and an obexd that leaves at once, in either order, before the shell reads any of it.
    fn ends(does: impl AsyncFn(&Connection)) {
        private(async |address| {
            for _ in 0..12 {
                let folder = tempfile::tempdir().unwrap();
                let connect = async || Builder::address(address).unwrap().build().await.unwrap();
                let (user, service, other) = (by_hand(address).await, connect().await, connect().await);
                service.request_name(OBEX).await.unwrap();
                let obexd = service.unique_name().unwrap().to_string();
                let id = OwnedObjectPath::try_from(CHANGED[0]).unwrap();
                let signals = Signals::new(&user, obexd.clone(), Some(id.clone()));
                let signals = Some(steps(&user, signals).await.unwrap());
                let (asker, _events) = crate::agents::channel();
                let part = begin(folder.path(), "Photo.jpg").unwrap();
                fs::write(&part, "all of it").unwrap();
                let mut taking = Taking {
                    user: user.clone(),
                    asker,
                    id,
                    device: "Phone".into(),
                    name: "Photo.jpg".into(),
                    size: Some(9),
                    folder: folder.path().into(),
                    part,
                    signals,
                };
                let mut calls = MessageStream::from(&service);
                let leaves = async {
                    // It runs still when it is asked, and all of the rest comes after that.
                    loop {
                        let call = calls.next().await.unwrap().unwrap();
                        if call.message_type() == Type::MethodCall {
                            let about = HashMap::from([("Status", Value::from("active"))]);
                            service.send(&answer(&call, &about)).await.unwrap();
                            break;
                        }
                    }
                };
                let mut notice = Notice::new(&user, ICON, "Receiving from Phone".into());
                let mut comes = Box::pin(taking.comes(&mut notice));
                let begun = async {
                    leaves.await;
                    async_io::Timer::after(Duration::from_millis(20)).await;
                    None
                };
                let early = steps(&user, future::or(async { Some(comes.as_mut().await) }, begun)).await;
                assert_eq!(early, None);
                does(&service).await;
                service.close().await.unwrap();
                left(&other, &obexd).await;
                let path = steps(&user, comes).await.expect("the file is not kept");
                assert_eq!(fs::read_to_string(path).unwrap(), "all of it");
            }
        });
    }

    async fn completes(service: &Connection) {
        let [path, interface, member] = CHANGED;
        service.emit_signal(None::<()>, path, interface, member, &says("Status", "complete")).await.unwrap();
    }

    #[test]
    fn a_file_that_is_there_before_obexd_leaves_is_kept() {
        ends(completes);
    }

    #[test]
    fn a_file_that_is_there_after_obexd_gave_its_name_back_is_kept() {
        ends(async |service| {
            assert!(service.release_name(OBEX).await.unwrap());
            completes(service).await;
        });
    }

    #[test]
    fn show_in_folder_is_heard_among_the_ends_of_other_notifications() {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let shell = connect().await;
            let (name, files) = ("org.freedesktop.Notifications", "org.freedesktop.FileManager1");
            for name in [name, files] {
                shell.request_name(name).await.unwrap();
            }
            for _ in 0..12 {
                let user = by_hand(address).await;
                let (asker, _events) = crate::agents::channel();
                let taking = Taking {
                    user: user.clone(),
                    asker,
                    id: OwnedObjectPath::try_from(CHANGED[0]).unwrap(),
                    device: "Phone".into(),
                    name: "Photo.jpg".into(),
                    size: None,
                    folder: "/".into(),
                    part: "/".into(),
                    signals: None,
                };
                let mut calls = MessageStream::from(&shell);
                let mut call = async |method: &str| loop {
                    let call = calls.next().await.unwrap().unwrap();
                    if call.header().member().is_some_and(|member| member.as_str() == method) {
                        return call;
                    }
                };
                let none = Shown::default();
                let offers = taking.offers(&none, Path::new("/Photo.jpg"));
                let mut offers = Box::pin(offers);
                let shows = async {
                    let shown = call("Notify").await;
                    shell.send(&answer(&shown, &7_u32)).await.unwrap();
                    async_io::Timer::after(Duration::from_millis(20)).await;
                };
                steps(&user, future::or(offers.as_mut(), shows)).await;
                let path = "/org/freedesktop/Notifications";
                let says = async |member: &str, body: &(u32, &str)| {
                    shell.emit_signal(None::<()>, path, name, member, body).await.unwrap();
                };
                let ends = async |id: u32| {
                    shell.emit_signal(None::<()>, path, name, "NotificationClosed", &(id, 2_u32)).await.unwrap();
                };
                ends(6).await;
                says("ActivationToken", &(7, "token")).await;
                says("ActionInvoked", &(7, "show")).await;
                ends(7).await;
                let opened = async {
                    let call = call("ShowItems").await;
                    shell.send(&nothing(&call)).await.unwrap();
                    call.body().deserialize::<(Vec<String>, String)>().unwrap()
                };
                let given_up = async {
                    offers.await;
                    panic!("the press is lost");
                };
                let (items, token) = steps(&user, future::or(opened, given_up)).await;
                assert_eq!((&*items[0], &*token), ("file:///Photo.jpg", "token"));
            }
        });
    }

    #[test]
    fn a_name_from_a_device_stays_in_the_folder_and_is_seen() {
        for (name, is) in [
            ("Photo.jpg", "Photo.jpg"),
            ("../../.bashrc", "bashrc"),
            ("C:\\Users\\me\\Report.pdf", "Report.pdf"),
            ("..", "File"),
            ("", "File"),
            ("a\nb.txt", "ab.txt"),
        ] {
            assert_eq!(safe(name), is, "{name:?}");
        }
        let long = safe(&format!("{}.jpg", "\u{e9}".repeat(300)));
        assert!(long.len() <= 204 && long.ends_with("\u{e9}.jpg"));
    }

    #[test]
    fn a_file_takes_no_other_ones_place() {
        let folder = tempfile::tempdir().unwrap();
        let read = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
        for text in ["first", "second"] {
            let part = begin(folder.path(), "Photo.jpg").unwrap();
            assert_ne!(begin(folder.path(), "Photo.jpg").unwrap(), part, "two can come at once");
            fs::write(&part, text).unwrap();
            finish(&part, folder.path(), "Photo.jpg").unwrap();
        }
        assert_eq!((read("Photo.jpg"), read("Photo (2).jpg")), ("first".into(), "second".into()));
    }

    #[test]
    fn the_folder_is_the_one_of_the_user() {
        let of = |dirs: &str| downloads_in(dirs, Path::new("/home/me"));
        assert_eq!(of("# x\nXDG_DOWNLOAD_DIR=\"$HOME/My Files\"\n"), Some("/home/me/My Files".into()));
        assert_eq!(of("XDG_DOWNLOAD_DIR=\"/data/in\"\n"), Some("/data/in".into()));
        assert_eq!(of("XDG_DESKTOP_DIR=\"$HOME/x\"\n"), None);
    }

    #[test]
    fn a_size_is_short() {
        assert_eq!(
            [bytes(12), bytes(1500), bytes(999_999), bytes(2_400_000)],
            ["12 bytes", "1.5 kB", "1.0 MB", "2.4 MB"]
        );
    }
}

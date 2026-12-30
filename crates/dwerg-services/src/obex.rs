//! Files over Bluetooth, by obexd: [`send`] brings them to a device, and [`receive`] asks the user about each that comes
//! and puts it into their Downloads folder. Each is a notification that says how far it is.
//!
//! The names of devices and files are the user's, and go into no log.

use std::{
    collections::HashMap,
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
    Connection, MatchRule, MessageStream,
    fdo::{DBusProxy, ObjectManagerProxy},
    interface,
    message::{Header, Type},
    zvariant::{OwnedObjectPath, Value},
};

use crate::{
    agents::{About, Asker, Check, Event, Kind, Question},
    bluetooth_agent::{BLUEZ, PATIENCE, label},
    bus::{self, name_of},
    notify::{self, Notification, Presses},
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
const STOP: [&str; 2] = ["cancel", "Cancel"];
const SHOW: [&str; 2] = ["show", "Show in Folder"];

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

/// Everything that obexd says of its transfers and sessions, and its end.
struct Signals {
    signals: MessageStream,
    owners: MessageStream,
}

impl Signals {
    async fn new(bus: &Connection) -> zbus::Result<Self> {
        let rule = || MatchRule::builder().msg_type(Type::Signal);
        let signals = rule().sender(OBEX)?.build();
        let owners = rule().sender("org.freedesktop.DBus")?.member("NameOwnerChanged")?.arg(0, OBEX)?.build();
        Ok(Self {
            signals: MessageStream::for_match_rule(signals, bus, None).await?,
            owners: MessageStream::for_match_rule(owners, bus, None).await?,
        })
    }

    /// What has changed of a transfer, or nothing once it is gone.
    async fn next(&mut self, transfer: &OwnedObjectPath) -> Option<Props> {
        loop {
            let message = future::or(async { self.signals.next().await?.ok() }, async {
                self.owners.next().await;
                None
            });
            let message = message.await?;
            let (header, body) = (message.header(), message.body());
            match header.member().map(|member| member.as_str()) {
                Some("PropertiesChanged") if header.path().is_some_and(|path| *path == **transfer) => {
                    let read = body.deserialize::<(String, Props, Vec<String>)>();
                    if let Ok((_, now, _)) = read {
                        return Some(now);
                    }
                }
                Some("InterfacesRemoved") => {
                    let read = body.deserialize::<(OwnedObjectPath, Vec<String>)>();
                    if read.is_ok_and(|(path, _)| path == *transfer) {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
}

/// Those of a notification. They live for ever, or the compiler could not send what shows them to another thread.
type Buttons = &'static [[&'static str; 2]];

/// The notification of what goes on.
struct Notice {
    user: Connection,
    id: u32,
    title: String,
    /// When it was shown last, and with how much.
    last: Option<(Instant, u8)>,
}

impl Notice {
    fn new(user: &Connection, title: String) -> Self {
        Self { user: user.clone(), id: 0, title, last: None }
    }

    /// Says how much of it is done, though not each time that it is told.
    async fn runs(&mut self, body: &str, done: u64, all: Option<u64>) {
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
        let (replaces, title) = (self.id, &*self.title);
        let what = Notification { replaces, icon: ICON, title, body, buttons, progress, ..Notification::default() };
        self.id = notify::show(&self.user, what).await;
    }

    async fn ends(&mut self, title: String, body: &str, buttons: Buttons) {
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
    let mut now = properties(user, transfer, TRANSFER).await.unwrap_or_default();
    loop {
        if let Some(done) = prop::<u64>(&now, "Transferred") {
            tell(done);
            notice.runs(name, before + done, all).await;
        }
        match prop::<String>(&now, "Status").as_deref() {
            Some("complete") => return Ok(()),
            Some("error") => return Err(TransferError::Stopped),
            _ => {}
        }
        enum Happened {
            Changed(Option<Props>),
            Pressed,
        }
        let changed = async { Happened::Changed(signals.next(transfer).await) };
        let pressed = async {
            loop {
                match presses.next().await {
                    Some(press) if press.notice == notice.id && press.action == STOP[0] => return Happened::Pressed,
                    Some(_) => {}
                    None => return future::pending().await,
                }
            }
        };
        let happened = future::or(changed, pressed).await;
        match happened {
            Happened::Changed(Some(changed)) => now = changed,
            Happened::Changed(None) => return Err(TransferError::Stopped),
            Happened::Pressed => {
                call(user, transfer, TRANSFER, "Cancel", &()).await.ok();
                return Err(TransferError::Cancelled);
            }
        }
    }
}

/// A session with a device. obexd ends it and what it still sends where this is dropped, and so does the notification.
struct Sends {
    user: Connection,
    /// The session that obexd still makes. It can be there after whoever wanted it has gone, and only the answer says which.
    begins: Option<zbus::Task<zbus::Result<OwnedObjectPath>>>,
    session: Option<OwnedObjectPath>,
    notice: u32,
}

impl Drop for Sends {
    fn drop(&mut self) {
        let (user, notice) = (self.user.clone(), self.notice);
        let (begins, session) = (self.begins.take(), self.session.take());
        let ends = async move {
            notify::close(&user, notice).await;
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

fn many(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

fn file_name(path: &Path) -> String {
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
    let mut notice = Notice::new(user, format!("Sending to {}", to.name));
    let all: u64 = sizes.iter().sum();
    notice.runs("Connecting", 0, None).await;
    let mut sends = Sends { user: user.clone(), begins: None, session: None, notice: notice.id };
    let mut sent = 0;
    let done = async {
        let mut signals = Signals::new(user).await.map_err(failed)?;
        let (own, address) = (user.clone(), to.address.clone());
        let begins = async move {
            let options = HashMap::from([("Target", Value::from("opp"))]);
            call(&own, ROOT, CLIENT, "CreateSession", &(address, options)).await?.body().deserialize()
        };
        let begins = sends.begins.insert(user.executor().spawn(begins, "begins a session of files"));
        let begins = async { begins.await.map_err(zbus::Error::from).flatten().map_err(failed) };
        let ends = async {
            while let Some(press) = presses.next().await {
                if press.notice == notice.id && press.action == STOP[0] {
                    return Err(TransferError::Cancelled);
                }
            }
            future::pending().await
        };
        let session = future::or(begins, ends).await;
        // One that was ended meanwhile is waited for where this is dropped.
        if session != Err(TransferError::Cancelled) {
            sends.begins = None;
        }
        let session = session?;
        sends.session = Some(session.clone());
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
    sends.notice = 0;
    match done {
        Ok(()) => notice.ends(format!("Sent to {}", to.name), &many(files.len()), &[]).await,
        Err(TransferError::Cancelled) => notify::close(user, notice.id).await,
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
            about: Some(About::File { device: device.to_owned(), file: file.to_owned(), size }),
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
        let of = (obex, prop::<OwnedObjectPath>(&about, "Session").ok_or_else(|| rejected("it has no session"))?);
        let device = self.device(&of.1).await;
        let is_taken = self.state().taken.contains(&of);
        if !is_taken && self.ask(&device, &name, size).await? {
            self.state().taken.push(of);
        }
        let signals = Signals::new(&self.user).await.map_err(gone)?;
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
        let mut notice = Notice::new(&self.user, format!("Receiving from {}", self.device));
        match self.comes(&mut notice).await {
            Ok(path) => {
                self.says(Progress::Done(path.clone()));
                self.offers(notice, &path).await;
            }
            Err(error) => {
                self.says(Progress::Failed(error));
                let why = match error {
                    TransferError::Cancelled => return notify::close(&self.user, notice.id).await,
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

    /// Says that it is there, with a button that shows it, until that is pressed or the notification is gone.
    async fn offers(&self, mut notice: Notice, path: &Path) {
        // Whoever presses it at once is heard as well.
        let heard = async { zbus::Result::Ok((Presses::new(&self.user).await?, notify::closed(&self.user).await?)) };
        let heard = heard.await;
        let title = format!("Received from {}", self.device);
        notice.ends(title, &file_name(path), &[["default", SHOW[1]], SHOW]).await;
        let (Ok((mut presses, mut closed)), true) = (heard, notice.id != 0) else { return };
        let pressed = async {
            loop {
                let press = presses.next().await?;
                if press.notice == notice.id {
                    return Some(press.token);
                }
            }
        };
        let gone = async {
            while closed.next().await.is_some_and(|id| id != notice.id) {}
            None
        };
        let Some(token) = future::or(pressed, gone).await else { return };
        if let Err(error) = show(&self.user, path, &token).await {
            tracing::warn!("a file that was received is not shown: {}", name_of(&error));
        }
    }
}

/// Has the user's file manager show a file in its folder.
async fn show(user: &Connection, file: &Path, token: &str) -> zbus::Result<()> {
    let Ok(uri) = url::Url::from_file_path(file) else { return Ok(()) };
    let (name, path) = ("org.freedesktop.FileManager1", "/org/freedesktop/FileManager1");
    user.call_method(Some(name), path, Some(name), "ShowItems", &(vec![uri.as_str()], token)).await.map(drop)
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

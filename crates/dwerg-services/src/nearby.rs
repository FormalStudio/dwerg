//! AirDrop and Quick Share by PolyDrop, a service of its own: [`follow`] shows the computer to the devices near it, asks the
//! user about each file that one sends, and hides the computer on lock and before sleep. [`settings`] is for the settings.
//!
//! Nothing here starts PolyDrop unless the user opens something that shows it. Its interface has no version, so an answer of
//! another form than is known here makes it [`Now::Unsupported`].
//!
//! The names of devices and files are the user's, and go into no log.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io,
    os::fd::AsFd,
    path::PathBuf,
    pin::{Pin, pin},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use fs_dbus::{Props, prop};
use futures_lite::future;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, StatxFlags, statx};
use zbus::{
    Connection, MatchRule, Message,
    message::Type,
    names::OwnedUniqueName,
    zvariant::{DynamicType, OwnedFd, Value},
};

use crate::{
    agents::{About, Asker, Kind, Question},
    bus::{self, Again, Heard, Inbox, hear, hear_from, name_of, owner},
    notify::{self, Notification, Offer, Outcome, Presses},
    obex::{self, Buttons, Notice, SHOW, STOP, file_name, many},
    text::{clean, one_line},
};

/// The connection of one PolyDrop, which no other one ever has.
pub type Who = OwnedUniqueName;

const NAME: &str = "io.github.v4sj4n.PolyDrop";
const PATH: &str = "/io/github/v4sj4n/PolyDrop";
const INTERFACE: &str = "io.github.v4sj4n.PolyDrop1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const LOGIND: [&str; 3] = ["/org/freedesktop/login1", "org.freedesktop.login1.Manager", "Inhibit"];

/// How long the computer is shown, which is the most that PolyDrop allows for AirDrop.
const SHOWN: u32 = 600;
/// How long PolyDrop takes for an answer at most, where it works. It begins what takes longer and answers before that.
const SOON: Duration = Duration::from_secs(5);
/// How long all may take before sleep. logind waits for 5 s.
const BEFORE_SLEEP: Duration = Duration::from_secs(4);
/// How long PolyDrop leaves a request open.
const PATIENCE: u64 = 30;
/// How long after the user has asked for it the computer may be shown, where PolyDrop has to start first.
const WISH: Duration = Duration::from_secs(30);
/// How long the sentence of an end may come after the end itself.
const SENTENCE: Duration = Duration::from_secs(2);

const ICON: &str = "folder-publicshare-symbolic";
const OPEN: [&str; 2] = ["open", "Open"];
const SILENT: &str = "PolyDrop does not answer.";
const UNVERIFIED: &str = "AirDrop does not verify this name";

/// Whose devices a file comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    /// Apple's.
    AirDrop,
    /// Android's, and Windows with Google's program.
    QuickShare,
}

impl Protocol {
    /// In the order in which they are shown.
    pub const ALL: [Self; 2] = [Self::AirDrop, Self::QuickShare];

    /// What it is called.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AirDrop => "AirDrop",
            Self::QuickShare => "Quick Share",
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::AirDrop => "airdrop",
            Self::QuickShare => "quickshare",
        }
    }

    const fn switch(self) -> &'static str {
        match self {
            Self::AirDrop => "AirdropEnabled",
            Self::QuickShare => "QuickShareEnabled",
        }
    }
}

/// Whether the devices near the computer see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seen {
    /// They do not.
    #[default]
    Hidden,
    /// They will, once the radio runs.
    Starting,
    /// They do until this time, in seconds since 1970.
    Until(u64),
}

/// How one protocol does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Side {
    /// Whether the user has switched it on.
    pub is_on: bool,
    /// Why it cannot run on this computer, where it cannot.
    pub lacks: Option<String>,
    /// Whether the computer is shown by it.
    pub seen: Seen,
    /// What went wrong when the computer was to be shown.
    pub trouble: Option<String>,
}

impl Side {
    /// Whether the computer can be shown by it.
    pub fn is_usable(&self) -> bool {
        self.is_on && self.lacks.is_none()
    }
}

/// What PolyDrop says of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sharing {
    /// The connection of the PolyDrop that this is of.
    pub who: Option<Who>,
    /// How AirDrop does.
    pub airdrop: Side,
    /// How Quick Share does.
    pub quick_share: Side,
    /// What the computer is called on other devices.
    pub name: String,
    /// The folder for what comes.
    pub folder: String,
}

impl Sharing {
    /// How one of them does.
    pub fn of(&self, protocol: Protocol) -> &Side {
        match protocol {
            Protocol::AirDrop => &self.airdrop,
            Protocol::QuickShare => &self.quick_share,
        }
    }

    fn of_mut(&mut self, protocol: Protocol) -> &mut Side {
        match protocol {
            Protocol::AirDrop => &mut self.airdrop,
            Protocol::QuickShare => &mut self.quick_share,
        }
    }
}

/// Whether there is a PolyDrop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Now {
    /// The machine has none.
    #[default]
    Absent,
    /// It is installed and does not run.
    Rests,
    /// It answers in a form that is not known here.
    Unsupported,
    /// It runs.
    Runs(Box<Sharing>),
}

/// What the shell wants of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// The user looks at something that shows it, so it is started.
    Open,
    /// To show the computer for ten minutes, by one or by each that the user has switched on.
    Show(Option<Protocol>),
    /// To hide it, by one or by each.
    Hide(Option<Protocol>),
}

/// Whether anything keeps the computer from being shown and the user from being asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shut {
    is_locked: bool,
    is_asleep: bool,
    /// How often either has begun. What the user wanted or answered before that counts no more.
    times: u64,
    /// How often the machine went to sleep, which nobody has to have seen before it is back.
    sleeps: u64,
}

impl Shut {
    fn is_shut(self) -> bool {
        self.is_locked || self.is_asleep
    }
}

/// The lock and the sleep, as a state that everybody reads right before asking, accepting or showing. As an order they would
/// wait behind whatever PolyDrop has not answered yet.
#[derive(Clone)]
struct Gate {
    shut: Arc<Mutex<Shut>>,
    stirs: Sender<()>,
}

impl Gate {
    fn read(&self) -> Shut {
        *self.shut.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn turns(&self, which: fn(&mut Shut) -> &mut bool, is: bool) {
        let mut shut = self.shut.lock().unwrap_or_else(PoisonError::into_inner);
        let was = *shut;
        if std::mem::replace(which(&mut shut), is) == is {
            return;
        }
        shut.times += u64::from(is);
        shut.sleeps += u64::from(is && shut.is_asleep && !was.is_asleep);
        drop(shut);
        self.stirs();
    }

    /// Lets the one who follows look at all again.
    fn stirs(&self) {
        // One that waits already is enough.
        self.stirs.try_send(()).ok();
    }

    /// Does something if nothing was shut since that time. What shuts it meanwhile comes after it.
    fn passes<T>(&self, times: u64, does: impl FnOnce() -> T) -> Option<T> {
        let shut = self.shut.lock().unwrap_or_else(PoisonError::into_inner);
        (!shut.is_shut() && shut.times == times).then(does)
    }
}

/// An order, with how often it had been shut when the user gave it and whose state they saw then.
struct Given {
    order: Order,
    times: u64,
    who: Option<Who>,
}

/// What the shell tells [`follow`].
pub struct Orders {
    gate: Gate,
    gives: Sender<Given>,
}

/// What [`follow`] hears of the shell.
pub struct Ordered {
    gate: Gate,
    given: Receiver<Given>,
    stirred: Receiver<()>,
}

/// From the shell to [`follow`].
pub fn orders() -> (Orders, Ordered) {
    let ((gives, given), (stirs, stirred)) = (async_channel::unbounded(), async_channel::bounded(1));
    let gate = Gate { shut: Arc::default(), stirs };
    (Orders { gate: gate.clone(), gives }, Ordered { gate, given, stirred })
}

impl Orders {
    /// What the user wants of the one that they see. Nothing is shown while the screen is locked, or after it was. Where they
    /// saw none that runs, it is for the next one.
    pub fn give(&self, order: Order, seen: &Now) {
        let shut = self.gate.read();
        if !shut.is_shut() || !matches!(order, Order::Show(_)) {
            // It has no end, and after the one who takes them has gone nothing is shown that gives any.
            let who = if let Now::Runs(sharing) = seen { sharing.who.clone() } else { None };
            self.gives.try_send(Given { order, times: shut.times, who }).ok();
        }
    }

    /// Whether the screen is locked, which counts when this returns.
    pub fn locks(&self, is_locked: bool) {
        self.gate.turns(|shut| &mut shut.is_locked, is_locked);
    }
}

/// What the user changes in the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The page is shown, so it is started.
    Open,
    /// Whether a protocol is used.
    Use(Protocol, bool),
    /// What the computer is called on other devices. Nothing is its own name again.
    Name(String),
    /// The folder for what comes.
    Folder(String),
}

/// How a file does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Waits,
    Runs,
    Over(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum End {
    Done,
    Declined,
    Expired,
    Cancelled,
    Failed,
}

impl Phase {
    fn of(state: &str) -> Option<Self> {
        Some(match state {
            "waiting" => Self::Waits,
            "transferring" => Self::Runs,
            "completed" => Self::Over(End::Done),
            "declined" => Self::Over(End::Declined),
            "expired" => Self::Over(End::Expired),
            "cancelled" => Self::Over(End::Cancelled),
            "failed" => Self::Over(End::Failed),
            _ => return None,
        })
    }

    fn is_over(self) -> bool {
        matches!(self, Self::Over(_))
    }
}

/// One or more files between this computer and a device.
#[derive(Clone, Debug)]
struct Transfer {
    id: String,
    comes: bool,
    protocol: Protocol,
    device: String,
    files: Vec<String>,
    size: u64,
    done: u64,
    phase: Phase,
    code: Option<String>,
    expires: u64,
    paths: Vec<String>,
}

/// A sentence or a name of somebody else, in one line and not longer than can be read.
fn line(text: &str, longest: usize) -> String {
    let text = one_line(text);
    match text.char_indices().nth(longest) {
        Some((at, _)) => format!("{}\u{2026}", text[..at].trim_end()),
        None => text,
    }
}

impl Transfer {
    /// None where it does not have the form that is known.
    fn read(props: &Props) -> Option<Self> {
        let text = |key| prop::<String>(props, key);
        let id = text("id")?;
        let protocol = text("protocol")?;
        let code = text("code").map(|code| line(&code, 12)).filter(|code| !code.is_empty());
        Some(Self {
            comes: match &*text("direction")? {
                "incoming" => true,
                "outgoing" => false,
                _ => return None,
            },
            protocol: Protocol::ALL.into_iter().find(|one| one.id() == protocol)?,
            device: Some(line(&text("device")?, 100)).filter(|name| !name.is_empty()).unwrap_or("A Device".into()),
            files: prop::<Vec<String>>(props, "files")?.iter().map(|file| clean(file, 200)).collect(),
            size: prop(props, "size")?,
            done: prop(props, "done")?,
            phase: Phase::of(&text("state")?)?,
            code,
            expires: prop(props, "expires").unwrap_or_default(),
            paths: prop(props, "paths").unwrap_or_default(),
            id,
        })
    }

    fn file(&self) -> String {
        self.files.first().filter(|file| !file.is_empty()).cloned().unwrap_or_else(|| "A file".into())
    }

    /// What is on its way, in a few words.
    fn what(&self) -> String {
        if self.files.len() > 1 { many(self.files.len()) } else { self.file() }
    }

    fn question(&self) -> Question {
        let (device, file, more) = (&self.device, self.file(), self.files.len().saturating_sub(1));
        let size = Some(self.size).filter(|size| *size > 0);
        let what = match more {
            0 => "a File".into(),
            more => format!("{} Files", more + 1),
        };
        let mut message = if more == 0 { file.clone() } else { format!("{file} and {more} more") };
        if let Some(size) = size {
            message = format!("{message}, {}", obex::bytes(size));
        }
        let left = self.expires.checked_sub(now()).map_or(PATIENCE, |left| left.min(PATIENCE));
        Question {
            kind: Kind::Receive,
            title: format!("Receive {what} from \u{201c}{device}\u{201d}?"),
            message,
            note: (self.protocol == Protocol::AirDrop).then(|| UNVERIFIED.into()),
            about: Some(About::File { device: device.clone(), file, size, more, code: self.code.clone() }),
            choices: vec!["Accept".into()],
            cancel: Some("Decline".into()),
            timeout: Some(Duration::from_secs(left)),
            ..Question::default()
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// What PolyDrop says, or nothing where it has another form than is known here. A transfer that cannot be read is left out,
/// and PolyDrop's own window has it.
fn read(props: &Props) -> Option<(Sharing, Vec<Transfer>)> {
    let can = prop::<Props>(props, "Capabilities")?;
    let seen = prop::<HashMap<String, u64>>(props, "Visibility")?;
    let transfers = prop::<Vec<Props>>(props, "Transfers")?;
    let radio = prop::<String>(props, "AirdropStatus")?;
    let side = |protocol: Protocol| {
        let can = prop::<Props>(&can, protocol.id())?;
        let lacks = (!prop::<bool>(&can, "available")?).then(|| {
            let why = prop::<String>(&can, "reason").map(|why| line(&why, 300)).filter(|why| !why.is_empty());
            why.unwrap_or_else(|| format!("{} cannot run on this computer.", protocol.name()))
        });
        let mut side = Side { is_on: prop(props, protocol.switch())?, lacks, ..Side::default() };
        side.seen = match seen.get(protocol.id()) {
            Some(until) if *until > 0 => Seen::Until(*until),
            _ => Seen::Hidden,
        };
        if protocol == Protocol::AirDrop && side.seen == Seen::Hidden {
            match &*radio {
                "" | "stopping" => {}
                "starting" => side.seen = Seen::Starting,
                why => side.trouble = Some(line(why, 300)),
            }
        }
        Some(side)
    };
    let sharing = Sharing {
        who: None,
        airdrop: side(Protocol::AirDrop)?,
        quick_share: side(Protocol::QuickShare)?,
        name: prop(props, "DeviceName")?,
        folder: prop(props, "DownloadDir")?,
    };
    Some((sharing, transfers.iter().filter_map(Transfer::read).collect()))
}

/// Asks the PolyDrop that runs. Nobody is started by it.
async fn ask(
    bus: &Connection,
    who: &Who,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + DynamicType + Sync),
    within: Duration,
) -> zbus::Result<Message> {
    let late = async {
        Timer::after(within).await;
        Err(zbus::Error::Failure("PolyDrop does not answer".into()))
    };
    future::or(dwerg_calls::ask(bus, who, [PATH, interface, method], body), late).await
}

/// PolyDrop's own sentence, where it has sent one.
fn sentence(error: &zbus::Error) -> String {
    let said = match error {
        zbus::Error::MethodError(_, Some(why), _) => line(why, 300),
        _ => String::new(),
    };
    if said.is_empty() { SILENT.into() } else { said }
}

enum Look {
    /// It does not answer now, which says nothing of what it does.
    Silent,
    Unsupported,
    Runs(Box<Sharing>, Vec<Transfer>),
}

async fn look(bus: &Connection, who: &Who) -> Look {
    match ask(bus, who, PROPERTIES, "GetAll", &(INTERFACE,), SOON).await {
        Ok(all) => match all.body().deserialize::<Props>().ok().as_ref().and_then(read) {
            Some((sharing, transfers)) => {
                Look::Runs(Box::new(Sharing { who: Some(who.clone()), ..sharing }), transfers)
            }
            None => Look::Unsupported,
        },
        // No such object, interface or method.
        Err(zbus::Error::MethodError(name, ..)) if name.starts_with("org.freedesktop.DBus.Error.Unknown") => {
            Look::Unsupported
        }
        Err(error) => {
            tracing::info!("PolyDrop cannot be read: {}", name_of(&error));
            Look::Silent
        }
    }
}

/// Whether the bus can start it.
async fn is_installed(bus: &Connection) -> bool {
    let names = async { zbus::fdo::DBusProxy::new(bus).await?.list_activatable_names().await };
    names.await.is_ok_and(|names| names.iter().any(|name| name.as_str() == NAME))
}

fn rule() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.path(PATH)?.build())
}

fn is_member(message: &Message, member: &str) -> bool {
    message.header().member().is_some_and(|it| it.as_str() == member)
}

/// Whether PolyDrop has to be read again.
fn matters(message: &Message) -> bool {
    owner(message).is_some() || is_member(message, "PropertiesChanged")
}

/// All transfers, where a signal has them.
fn listed(message: &Message) -> Option<Vec<Props>> {
    let (_, changed, _) = message.body().deserialize::<(String, Props, Vec<String>)>().ok()?;
    prop(&changed, "Transfers")
}

/// The end of a transfer, with PolyDrop's sentence and where the files are.
fn ended(message: &Message) -> Option<(String, Phase, String, Vec<String>)> {
    let (id, state, said, paths) = message.body().deserialize::<(String, String, String, Vec<String>)>().ok()?;
    Phase::of(&state).filter(|phase| phase.is_over()).map(|end| (id, end, said, paths))
}

/// What is heard of one transfer.
struct One {
    /// Whose it is. The next PolyDrop begins again with the first number.
    who: Who,
    id: String,
    phase: Phase,
    /// How much is there, and how much there is.
    done: (u64, u64),
    paths: Vec<String>,
    /// PolyDrop's sentence to the end.
    said: Option<String>,
    is_gone: bool,
    is_new: bool,
}

impl One {
    fn of(transfer: &Transfer, who: &Who) -> Self {
        let (id, done) = (transfer.id.clone(), (transfer.done, transfer.size));
        let (phase, paths) = (transfer.phase, transfer.paths.clone());
        Self { who: who.clone(), id, phase, done, paths, said: None, is_gone: false, is_new: true }
    }

    /// Whether the user can still say something to it.
    fn waits(&self) -> bool {
        self.phase == Phase::Waits && !self.is_gone
    }

    /// Takes in what PolyDrop has of it. An answer can be older than a signal that came before it.
    fn finds(&mut self, transfers: &[Props]) {
        let mine = transfers.iter().find(|one| prop::<String>(one, "id").is_some_and(|id| id == self.id));
        let Some(transfer) = mine.and_then(Transfer::read).filter(|_| !self.is_gone) else { return };
        if transfer.phase > self.phase && !self.phase.is_over() {
            (self.phase, self.paths) = (transfer.phase, transfer.paths);
        }
        self.done = (self.done.0.max(transfer.done), transfer.size);
        self.is_new = true;
    }
}

impl Inbox for One {
    fn put(&mut self, message: &Message) {
        let is_other = match owner(message) {
            Some((_, new)) => new != self.who.as_str(),
            None => message.header().sender().is_none_or(|sender| sender.as_str() != self.who.as_str()),
        };
        self.is_gone |= is_other;
        if self.is_gone {
            return;
        }
        if is_member(message, "TransferProgress") {
            if let Ok((id, done, all, _)) = message.body().deserialize::<(String, u64, u64, u64)>()
                && id == self.id
            {
                self.done = (self.done.0.max(done), all);
                self.is_new = true;
            }
        } else if is_member(message, "TransferFinished") {
            if let Some((_, end, said, paths)) = ended(message).filter(|(id, ..)| *id == self.id) {
                (self.phase, self.said, self.paths) = (end, Some(line(&said, 300)), paths);
            }
        } else if is_member(message, "PropertiesChanged")
            && let Some(transfers) = listed(message)
        {
            self.finds(&transfers);
        }
    }
}

/// What a transfer that is followed and who follows all of them know of each other.
#[derive(Default)]
struct Shared {
    /// The user is asked.
    is_asking: bool,
    /// The user has taken it, though PolyDrop may not have begun.
    is_taken: bool,
    /// The question came too late. Whoever takes the file elsewhere sees here how far it is, by another one of these.
    is_void: bool,
    /// It was ended before sleep: this closes when the machine is back, and only then the user is told.
    wakes: Option<Receiver<()>>,
}

/// A transfer that is followed, until this is dropped.
struct Followed {
    _runs: zbus::Task<()>,
    shared: Arc<Mutex<Shared>>,
}

fn shared(all: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    all.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Followed {
    /// The task has the other one for as long as it runs.
    fn is_over(&self) -> bool {
        Arc::strong_count(&self.shared) == 1
    }
}

/// What came of a question.
enum Said {
    Taken,
    NotTaken,
    /// It was answered elsewhere, or there is nobody any more to take an answer.
    Elsewhere,
    /// The screen was locked or the machine has slept since. Who follows all declines it.
    Void,
}

/// What follows one.
struct Follows {
    bus: Connection,
    asker: Asker,
    gate: Gate,
    who: Who,
    transfer: Transfer,
    /// How often it had been shut when the file came.
    times: u64,
    shared: Arc<Mutex<Shared>>,
}

impl Follows {
    async fn run(self) {
        if let Err(error) = self.follows().await {
            tracing::warn!("a file from a device is not followed: {}", name_of(&error));
        }
    }

    async fn call(&self, method: &str) -> zbus::Result<Message> {
        ask(&self.bus, &self.who, INTERFACE, method, &(&*self.transfer.id,), SOON).await
    }

    async fn follows(&self) -> zbus::Result<()> {
        let mut heard = hear_from(&self.bus, NAME, [rule()?], One::of(&self.transfer, &self.who)).await?;
        // It can have gone on before anybody heard, and so can the name.
        let all = ask(&self.bus, &self.who, PROPERTIES, "Get", &(INTERFACE, "Transfers"), SOON).await;
        if dwerg_calls::owner(&self.bus, NAME).await?.as_ref() != Some(&self.who) {
            heard.with(|one| one.is_gone = true);
        } else if let Ok(all) = all {
            let all = Props::from([("all".into(), all.body().deserialize()?)]);
            heard.with(|one| one.finds(&prop::<Vec<Props>>(&all, "all").unwrap_or_default()));
        }
        let mut is_taken = self.transfer.phase != Phase::Waits;
        if heard.with(|one| one.waits()) {
            match self.asks(&mut heard).await {
                Said::Taken => is_taken = true,
                Said::NotTaken | Said::Elsewhere => {}
                Said::Void => {
                    shared(&self.shared).is_void = true;
                    return Ok(());
                }
            }
        }
        let begins = heard.next_of(|one| (one.phase > Phase::Waits || one.is_gone).then_some(one.phase)).await;
        let is_running = begins == Some(Phase::Runs);
        let mut notice = Notice::new(&self.bus, ICON, format!("Receiving from {}", self.transfer.device));
        let mut is_ended_here = false;
        if is_running {
            is_ended_here = self.runs(&mut heard, &mut notice).await?;
        }
        let Some((phase, said, paths)) = self.ends(&mut heard).await else { return Ok(()) };
        if phase == Phase::Over(End::Done) {
            return self.offers(&notice, &paths).await;
        }
        if is_ended_here {
            notify::close(&self.bus, &notice.id).await;
            return Ok(());
        }
        // Who was asked and has taken nothing sees no more of it, unless something went wrong.
        if !is_taken && !is_running && phase != Phase::Over(End::Failed) {
            return Ok(());
        }
        let slept = shared(&self.shared).wakes.take();
        let why = match phase {
            _ if slept.is_some() => "It was cancelled because the computer went to sleep.",
            _ if !said.is_empty() => &said,
            Phase::Over(End::Cancelled) => "The transfer was cancelled.",
            Phase::Over(_) => "The transfer has failed.",
            _ => "PolyDrop has stopped.",
        };
        if let Some(wakes) = slept {
            // Nothing is ever sent.
            wakes.recv().await.ok();
        }
        notice.ends(format!("Not Received from {}", self.transfer.device), why, &[]).await;
        Ok(())
    }

    /// Asks the user, and tells PolyDrop what they say.
    async fn asks(&self, heard: &mut Heard<One>) -> Said {
        let asks = || {
            shared(&self.shared).is_asking = true;
            self.asker.ask(self.transfer.question())
        };
        let Some(mut asked) = self.gate.passes(self.times, asks) else { return Said::Void };
        let elsewhere = async {
            heard.next_of(|one| (!one.waits()).then_some(())).await;
            None
        };
        let answer = future::or(elsewhere, async { Some(asked.answer().await) }).await;
        let Some(answer) = answer else {
            shared(&self.shared).is_asking = false;
            return Said::Elsewhere;
        };
        let is_taken = answer.is_some();
        // One that is taken before the lock is a file under way, and one that is not is declined at it.
        let answers = || {
            let is_open = heard.with(|one| one.waits());
            let mut shared = shared(&self.shared);
            (shared.is_asking, shared.is_taken) = (false, is_taken && is_open);
            is_open
        };
        match self.gate.passes(self.times, answers) {
            None => return Said::Void,
            Some(false) => return Said::Elsewhere,
            Some(true) => {}
        }
        if !is_taken && asked.is_late() {
            return Said::NotTaken;
        }
        drop(asked);
        let called = self.call(if is_taken { "AcceptTransfer" } else { "RejectTransfer" }).await;
        let said = if is_taken { Said::Taken } else { Said::NotTaken };
        let Err(error) = called else { return said };
        tracing::info!("PolyDrop takes no answer for a file: {}", name_of(&error));
        // What has ended it meanwhile is said there.
        if !is_taken || !heard.with(|one| one.waits()) {
            return said;
        }
        let mut notice = Notice::new(&self.bus, ICON, String::new());
        notice.ends(format!("Not Received from {}", self.transfer.device), &sentence(&error), &[]).await;
        // A lock that has waited for this file waits no longer.
        shared(&self.shared).is_taken = false;
        self.gate.stirs();
        Said::NotTaken
    }

    /// Says how far it is until it ends, and whether the user has ended it here. PolyDrop agrees to that before the other
    /// device has heard of it, so only its own word for the end says that it came of that.
    async fn runs(&self, heard: &mut Heard<One>, notice: &mut Notice) -> zbus::Result<bool> {
        enum Happened {
            Over(Phase),
            Moved((u64, u64)),
            Pressed,
            Stopped(zbus::Result<Message>),
        }
        let mut presses = Presses::new(&self.bus).await?;
        let what = self.transfer.what();
        let mut stops: Option<Pin<Box<dyn Future<Output = zbus::Result<Message>> + Send + '_>>> = None;
        let mut is_agreed = false;
        loop {
            let news = heard.next_of(|one| {
                if one.is_gone || one.phase.is_over() {
                    return Some(Happened::Over(one.phase));
                }
                std::mem::take(&mut one.is_new).then_some(Happened::Moved(one.done))
            });
            let news = async { news.await.unwrap_or(Happened::Over(Phase::Runs)) };
            let can_stop = stops.is_none();
            let shown = notice.id.clone();
            let pressed = async {
                while let Some(press) = presses.next().await {
                    if can_stop && press.notice == shown && press.action == STOP[0] {
                        return Happened::Pressed;
                    }
                }
                future::pending().await
            };
            let stopped = async {
                match &mut stops {
                    Some(stops) => Happened::Stopped(stops.await),
                    None => future::pending().await,
                }
            };
            match future::or(news, future::or(stopped, pressed)).await {
                Happened::Over(phase) => {
                    return Ok((is_agreed || stops.is_some()) && phase == Phase::Over(End::Cancelled));
                }
                Happened::Moved((done, all)) => notice.runs(&what, done, Some(all)).await,
                Happened::Pressed => stops = Some(Box::pin(self.call("CancelTransfer"))),
                Happened::Stopped(answer) => {
                    stops = None;
                    is_agreed |= answer.is_ok();
                    if let Err(error) = answer {
                        tracing::info!("PolyDrop does not cancel a file: {}", name_of(&error));
                    }
                }
            }
        }
    }

    /// Waits for the end: how it is, PolyDrop's sentence, which comes after it, and where the files are.
    async fn ends(&self, heard: &mut Heard<One>) -> Option<(Phase, String, Vec<String>)> {
        heard.next_of(|one| (one.phase.is_over() || one.is_gone).then_some(())).await?;
        let late = async {
            Timer::after(SENTENCE).await;
            Some(())
        };
        future::or(heard.next_of(|one| (one.said.is_some() || one.is_gone).then_some(())), late).await?;
        Some(heard.with(|one| (one.phase, one.said.take().unwrap_or_default(), std::mem::take(&mut one.paths))))
    }

    /// Says that it is there, with buttons for it, until one is pressed or the notification is gone.
    async fn offers(&self, notice: &Notice, paths: &[String]) -> zbus::Result<()> {
        let paths: Vec<_> = paths.iter().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
        let files: Vec<_> = paths.iter().map(|path| File::at(path.clone())).collect();
        let (title, buttons): (_, Buttons) = match &*paths {
            [] => (format!("Received {}", self.transfer.what()), &[]),
            [one] => (format!("Received {}", clean(&file_name(one), 200)), &[["default", OPEN[1]], OPEN, SHOW]),
            all => (format!("Received {} Files", all.len()), &[["default", SHOW[1]], OPEN, SHOW]),
        };
        let what = Notification {
            replaces: Some(&notice.id),
            icon: ICON,
            title: &title,
            body: &format!("From {}", self.transfer.device),
            buttons,
            ..Notification::default()
        };
        let Some(offer) = Offer::new(&self.bus, what).await else { return Ok(()) };
        let Some(Outcome::Pressed { key, token }) = offer.outcome().await else { return Ok(()) };
        let is_shown = key == SHOW[0] || key != OPEN[0] && paths.len() > 1;
        if is_shown && let Err(error) = obex::show(&self.bus, &paths, &token).await {
            tracing::warn!("a file that was received is not shown: {}", name_of(&error));
        }
        // It is good for one app.
        let mut token = token;
        for file in files.iter().filter(|_| !is_shown) {
            match file.opens(&self.bus, &token).await {
                Ok(()) => token.clear(),
                Err(error) => tracing::warn!("a file that was received is not opened: {}", name_of(&error)),
            }
        }
        Ok(())
    }
}

/// A file that was received.
struct File {
    path: PathBuf,
    is: Option<Identity>,
}

/// Which file it is, wherever its path leads by now: the disk, its number there, and when it was made, since the number goes
/// to another one once it is gone.
#[derive(PartialEq, Eq)]
struct Identity {
    disk: (u32, u32),
    number: u64,
    made: (i64, u32),
}

impl Identity {
    fn of(file: impl AsFd) -> io::Result<Self> {
        let about = statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::BASIC_STATS | StatxFlags::BTIME)?;
        if !FileType::from_raw_mode(about.stx_mode.into()).is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Zeros where the disk does not keep it.
        let made = (about.stx_btime.tv_sec, about.stx_btime.tv_nsec);
        Ok(Self { disk: (about.stx_dev_major, about.stx_dev_minor), number: about.stx_ino, made })
    }
}

impl File {
    /// The one that is there now. The folder can be a link, as the user has chosen it.
    fn at(path: PathBuf) -> Self {
        let file = rustix::fs::open(&path, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty());
        let is = file.map_err(io::Error::from).and_then(Identity::of).ok();
        Self { path, is }
    }

    /// Opens it in the app that the user has chosen for its kind. Something else can be in its place by now, or in that of its
    /// folder.
    async fn opens(&self, user: &Connection, token: &str) -> zbus::Result<()> {
        // A pipe waits for somebody to write into it.
        let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let file = rustix::fs::open(&self.path, how, Mode::empty()).map_err(io::Error::from)?;
        if self.is.is_none() || self.is != Identity::of(&file).ok() {
            return Err(zbus::Error::Failure("the file is not there any more".into()));
        }
        let file = OwnedFd::from(file);
        let mut options = HashMap::<&str, Value<'_>>::new();
        if !token.is_empty() {
            options.insert("activation_token", token.into());
        }
        let (path, interface) = ("/org/freedesktop/portal/desktop", "org.freedesktop.portal.OpenURI");
        let portal = Some("org.freedesktop.portal.Desktop");
        user.call_method(portal, path, Some(interface), "OpenFile", &("", file, options)).await.map(drop)
    }
}

/// Tells everybody at once that the machine goes to sleep or is back.
struct Sleeps(Gate);

impl Inbox for Sleeps {
    fn put(&mut self, message: &Message) {
        if let Ok(is_asleep) = message.body().deserialize() {
            self.0.turns(|shut| &mut shut.is_asleep, is_asleep);
        }
    }
}

/// How many ends are kept for whoever is busy. PolyDrop has to be read for those before.
const ENDS: usize = 64;

/// What PolyDrop has said since somebody last looked at this.
#[derive(Default)]
struct News {
    /// Who has the name since.
    who: Option<String>,
    transfers: Vec<Transfer>,
    ends: VecDeque<(String, Phase)>,
    is_due: bool,
}

impl News {
    fn take(&mut self) -> Option<Self> {
        let is_new = self.who.is_some() || self.is_due || !self.ends.is_empty();
        is_new.then(|| std::mem::take(self))
    }
}

impl Inbox for News {
    fn put(&mut self, message: &Message) {
        if let Some((_, who)) = owner(message) {
            // The transfers were those of another.
            *self = Self { who: Some(who), is_due: true, ..Self::default() };
        } else if is_member(message, "PropertiesChanged") {
            self.is_due = true;
            if let Some(transfers) = listed(message) {
                self.transfers = transfers.iter().filter_map(Transfer::read).collect();
            }
        } else if let Some((id, end, ..)) = ended(message).filter(|_| is_member(message, "TransferFinished")) {
            if self.ends.len() == ENDS {
                self.ends.pop_front();
                self.is_due = true;
            }
            self.ends.push_back((id, end));
        }
    }
}

/// How far the last call is for something that has to be so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    /// There was none.
    #[default]
    Due,
    Sent,
    /// PolyDrop has said that it does it, which is not yet that it has.
    Agreed,
    /// It does not, or has said nothing.
    Refused,
}

/// Something that has to be so. It stands until PolyDrop says of itself that it is, whatever it has answered.
#[derive(Clone, Copy, Debug, Default)]
struct Duty {
    step: Step,
    /// The number of the last call for it, whose answer is the only one that counts.
    call: u64,
    /// How much had happened when that was sent, or when PolyDrop agreed.
    events: u64,
}

impl Duty {
    /// Whether to call for it. Each time that something happens gives it one more try, so that a PolyDrop that always refuses
    /// is left in peace while nothing does.
    fn is_due(&self, events: u64) -> bool {
        match self.step {
            Step::Due => true,
            Step::Sent => false,
            Step::Agreed | Step::Refused => self.events < events,
        }
    }

    fn is_sent(&mut self, call: u64, events: u64) {
        *self = Self { step: Step::Sent, call, events };
    }

    /// Whether the answer is the one that it has waited for. What has happened since the call gives one that is refused
    /// another try at once.
    fn hears(&mut self, call: u64, is_agreed: bool, events: u64) -> bool {
        if (self.step, self.call) != (Step::Sent, call) {
            return false;
        }
        if is_agreed {
            (self.step, self.events) = (Step::Agreed, events);
        } else {
            self.step = Step::Refused;
        }
        true
    }
}

/// The computer has to be hidden by one of them.
#[derive(Clone, Copy, Debug)]
struct Hide {
    duty: Duty,
    /// What is on its way comes first.
    waits: bool,
    /// What was read before this says nothing of it: when PolyDrop agreed, or when the lock and the sleep were over.
    since: u64,
    /// How much had happened when PolyDrop had agreed and the computer was visible all the same. Whoever has shown it in
    /// between has one answer, and a PolyDrop that does not do what it says gets no second one.
    doubted: Option<u64>,
}

impl Hide {
    fn new(waits: bool) -> Self {
        Self { duty: Duty::default(), waits, since: 0, doubted: None }
    }
}

/// The user wants to show the computer.
#[derive(Clone, Debug)]
struct Wish {
    times: u64,
    /// Whose it is. Nobody's until PolyDrop has started for it.
    who: Option<Who>,
    until: Instant,
    /// What was read before this does not count.
    since: u64,
}

/// A call to show the computer that PolyDrop has not answered.
struct Show {
    call: u64,
    /// It should have been by now. PolyDrop can still do it.
    is_late: bool,
}

/// A transfer that has to end, by this method.
struct Ending {
    method: &'static str,
    duty: Duty,
}

const REJECT: &str = "RejectTransfer";
const CANCEL: &str = "CancelTransfer";

/// The machine sleeps, is about to or was. This is over when PolyDrop was read after it: all that was on its way until then
/// is cancelled, known before or not.
struct Sleep {
    /// Its end is what those wait for who tell the user something. Nobody has it once the machine is back.
    slept: Option<Sender<()>>,
    wakes: Receiver<()>,
    until: Instant,
    /// When the machine was back.
    since: Option<u64>,
    /// What the user was asked about after that.
    spared: HashSet<String>,
}

impl Sleep {
    fn new() -> Self {
        let (slept, wakes) = async_channel::bounded(1);
        let until = Instant::now() + BEFORE_SLEEP;
        Self { slept: Some(slept), wakes, until, since: None, spared: HashSet::new() }
    }
}

/// What comes back from whatever was started.
enum Done {
    /// PolyDrop was read, or what is installed where nobody has the name.
    Looked {
        who: Option<Who>,
        since: u64,
        found: Found,
    },
    Hidden {
        at: usize,
        call: u64,
        is_agreed: bool,
    },
    /// There is no answer to one that shows it.
    Late(usize, u64),
    Shown(usize, u64, zbus::Result<()>),
    Ended {
        id: String,
        call: u64,
        is_agreed: bool,
    },
    Holds(Option<OwnedFd>),
}

enum Found {
    Nobody { is_installed: bool },
    Somebody(Look),
}

/// It never waits: each call is a task that says through `tells_done` what came of it. [`Client::acts`] compares what has to
/// be so with what PolyDrop has said of itself, and calls for the difference.
struct Client<'a> {
    bus: &'a Connection,
    system: Option<&'a Connection>,
    asker: &'a Asker,
    gate: Gate,
    tells: Sender<Now>,
    tells_done: Sender<Done>,
    now: Option<Now>,
    told: Option<Now>,
    who: Option<Who>,
    /// What this owner has said of itself.
    sharing: Option<Sharing>,
    /// All that are known of this owner. Only it can take one away, and no answer that fails to come.
    transfers: Vec<Transfer>,
    /// By whose they are and their number.
    followed: HashMap<(Who, String), Followed>,
    /// Those that have to end.
    endings: HashMap<String, Ending>,
    /// By which the computer has to be hidden. Only a wish of the user takes one away before it is.
    hides: [Option<Hide>; 2],
    shows: [Vec<Show>; 2],
    wishes: [Option<Wish>; 2],
    /// When the user has wanted it to run, and how often it had been shut, which matters for a wish only.
    starts: Option<(u64, Option<u64>)>,
    troubles: [Option<String>; 2],
    /// What the gate was when that was last seen.
    seen: Shut,
    sleep: Option<Sleep>,
    /// Holds sleep up until the computer is hidden.
    holds: Option<OwnedFd>,
    holding: Duty,
    /// Counts what makes an older answer worth nothing.
    moment: u64,
    /// Since when the last answer counts.
    read: u64,
    /// Counts the calls.
    calls: u64,
    /// Counts what happens here and what PolyDrop says anew. No answer that refuses something is among it.
    events: u64,
    is_due: bool,
    is_looking: bool,
}

impl Client<'_> {
    /// Something is another one now, so that PolyDrop has to be read again.
    fn changed(&mut self) {
        self.moment += 1;
        self.is_due = true;
    }

    /// Calls it without waiting, and says which call it is.
    fn calls<B>(
        &mut self,
        who: &Who,
        method: &'static str,
        body: B,
        late: impl FnOnce(u64) -> Option<Done>,
        done: impl FnOnce(u64, zbus::Result<()>) -> Done + Send + 'static,
    ) -> u64
    where
        B: serde::Serialize + DynamicType + Send + Sync + 'static,
    {
        self.calls += 1;
        let (call, late) = (self.calls, late(self.calls));
        let (bus, who, tells) = (self.bus.clone(), who.clone(), self.tells_done.clone());
        let calls = async move {
            // One that is given up too early is done by PolyDrop when nobody thinks of it any more.
            let mut answers = pin!(ask(&bus, &who, INTERFACE, method, &body, bus::PATIENCE));
            let waits = async {
                Timer::after(SOON).await;
                None
            };
            let answer = match future::or(async { Some(answers.as_mut().await) }, waits).await {
                Some(answer) => answer,
                None => {
                    if let Some(late) = late {
                        tells.try_send(late).ok();
                    }
                    answers.await
                }
            };
            if let Err(error) = &answer {
                tracing::info!("PolyDrop does not do {method}: {}", name_of(error));
            }
            tells.try_send(done(call, answer.map(drop))).ok();
        };
        self.bus.executor().spawn(calls, "calls PolyDrop").detach();
        call
    }

    /// Somebody else has the name, or nobody.
    fn belongs_to(&mut self, who: Option<Who>) {
        if self.who == who {
            return;
        }
        self.who = who;
        (self.now, self.sharing, self.shows, self.troubles) = (None, None, Default::default(), [None, None]);
        (self.is_looking, self.transfers, self.endings) = (false, Vec::new(), HashMap::new());
        self.hides = self.hides.map(|hide| hide.map(|hide| Hide::new(hide.waits)));
        for wish in &mut self.wishes {
            // The first one is who was started for it.
            if let Some(wish) = wish.as_mut().filter(|wish| wish.who.is_none()) {
                wish.who.clone_from(&self.who);
            } else {
                *wish = None;
            }
        }
        if self.gate.read().is_shut() {
            self.hides_all();
        }
        self.changed();
    }

    fn hides_all(&mut self) {
        for at in 0..2 {
            self.hide(at, self.sleep.is_none());
        }
    }

    /// From now on the computer has to be hidden by this one.
    fn hide(&mut self, at: usize, waits: bool) {
        self.wishes[at] = None;
        if self.who.is_none() {
            return;
        }
        let hide = self.hides[at].get_or_insert(Hide::new(waits));
        hide.waits &= waits;
        if hide.duty.step != Step::Sent {
            hide.duty = Duty::default();
        }
    }

    /// Takes in transfers of this owner, and says whether any is another than before. What comes out of order never takes
    /// one back to where it was.
    fn finds(&mut self, transfers: Vec<Transfer>, is_all: bool) -> bool {
        let phases = |all: &[Transfer]| all.iter().map(|one| (one.id.clone(), one.phase)).collect::<BTreeMap<_, _>>();
        let mut old = std::mem::take(&mut self.transfers);
        let before = phases(&old);
        for mut transfer in transfers {
            if let Some(at) = old.iter().position(|one| one.id == transfer.id) {
                transfer.phase = transfer.phase.max(old.swap_remove(at).phase);
            }
            self.transfers.push(transfer);
        }
        if !is_all {
            self.transfers.append(&mut old);
        }
        phases(&self.transfers) != before
    }

    fn hears(&mut self, news: News) {
        if let Some(who) = news.who {
            self.belongs_to(Who::try_from(who).ok());
            self.events += 1;
        }
        // One whose form is not known, or not yet, has only what is read of it.
        if self.sharing.is_some() && self.finds(news.transfers, false) {
            self.events += 1;
        }
        for (id, end) in news.ends {
            if let Some(transfer) = self.transfers.iter_mut().find(|one| one.id == id && one.phase < end) {
                transfer.phase = end;
                self.events += 1;
            }
        }
        if news.is_due {
            self.changed();
        }
    }

    fn obeys(&mut self, Given { order, times, who }: Given) {
        self.events += 1;
        self.changed();
        let of = |one: Option<Protocol>| (0..2).filter(move |at| one.is_none_or(|one| Protocol::ALL[*at] == one));
        match order {
            Order::Open => self.starts = Some((self.moment, None)),
            // It was for one that has gone.
            Order::Show(_) if who.is_some() && who != self.who => {}
            Order::Show(one) => {
                let (until, since) = (Instant::now() + WISH, self.moment);
                for at in of(one) {
                    self.wishes[at] = Some(Wish { times, who: self.who.clone(), until, since });
                }
                if who.is_none() {
                    self.starts = Some((since, Some(times)));
                }
            }
            // The user hides the computer, whatever is on its way.
            Order::Hide(one) => {
                for at in of(one) {
                    self.hide(at, false);
                }
                if self.wishes.iter().all(Option::is_none) {
                    self.starts = self.starts.filter(|(_, times)| times.is_none());
                }
            }
        }
    }

    fn takes(&mut self, done: Done) {
        match done {
            Done::Looked { who, since, found } if who == self.who => {
                self.is_looking = false;
                self.looked(since, found);
            }
            Done::Hidden { at, call, is_agreed } => {
                let hide = self.hides[at].as_mut().filter(|hide| hide.duty.call == call);
                let Some(hide) = hide else { return };
                if hide.duty.hears(call, is_agreed, self.events) && is_agreed {
                    self.changed();
                    if let Some(hide) = &mut self.hides[at] {
                        hide.since = self.moment;
                    }
                    // What the user wanted meanwhile goes by what is there after this.
                    if let Some(wish) = &mut self.wishes[at] {
                        wish.since = self.moment;
                    }
                }
            }
            Done::Late(at, call) => {
                let Some(show) = self.shows[at].iter_mut().find(|show| show.call == call) else { return };
                show.is_late = true;
                self.shown(at, call, Some(SILENT.into()));
            }
            Done::Shown(at, call, answer) => {
                if !self.shows[at].iter().any(|show| show.call == call) {
                    return;
                }
                self.shown(at, call, answer.as_ref().err().map(sentence));
                // Without an answer it can still be done.
                if !matches!(answer, Ok(()) | Err(zbus::Error::MethodError(..))) {
                    return;
                }
                self.shows[at].retain(|show| show.call != call);
                if let Some(hide) = self.hides[at].as_mut().filter(|_| answer.is_ok()) {
                    // A call to hide it that is on its way may have come before this one.
                    hide.duty = Duty::default();
                }
            }
            Done::Ended { id, call, is_agreed } => {
                if let Some(ending) = self.endings.get_mut(&id) {
                    ending.duty.hears(call, is_agreed, self.events);
                }
            }
            // One that comes too late holds nothing up.
            Done::Holds(_) if self.gate.read().is_asleep || self.who.is_none() => self.holding = Duty::default(),
            Done::Holds(holds) => {
                self.holding.hears(self.holding.call, holds.is_some(), self.events);
                self.holds = holds;
            }
            Done::Looked { .. } => {}
        }
    }

    /// What came of showing it, where the user still wants that and has not asked again.
    fn shown(&mut self, at: usize, call: u64, trouble: Option<String>) {
        if self.hides[at].is_none() && self.shows[at].last().is_some_and(|show| show.call == call) {
            self.troubles[at] = trouble;
        }
    }

    fn looked(&mut self, since: u64, found: Found) {
        let (now, sharing) = match found {
            Found::Nobody { is_installed: true } => (Now::Rests, None),
            Found::Nobody { is_installed: false } => (Now::Absent, None),
            Found::Somebody(Look::Unsupported) => (Now::Unsupported, None),
            Found::Somebody(Look::Silent) => {
                self.now.get_or_insert(Now::Rests);
                return;
            }
            Found::Somebody(Look::Runs(sharing, transfers)) => {
                let is_new = self.finds(transfers, since == self.moment);
                let seen = |sharing: &Sharing| Protocol::ALL.map(|one| sharing.of(one).seen);
                if is_new || self.sharing.as_ref().map(seen) != Some(seen(&sharing)) {
                    self.events += 1;
                }
                (Now::Runs(sharing.clone()), Some(*sharing))
            }
        };
        (self.now, self.sharing, self.read) = (Some(now), sharing, since);
    }

    /// Does all that is due, by what is known now.
    fn acts(&mut self) {
        self.shuts();
        self.looks();
        self.ends();
        self.shows();
        self.hides();
        self.starts();
        self.holds_sleep();
        self.says();
    }

    /// Takes in a lock and a sleep. What was there before is void, also when either is over already.
    fn shuts(&mut self) {
        let (shut, seen) = (self.gate.read(), self.seen);
        self.seen = shut;
        self.events += u64::from(shut != seen);
        if shut.sleeps != seen.sleeps {
            self.sleep = Some(Sleep::new());
        }
        if shut.times != seen.times {
            self.hides_all();
            // That takes the dialogs away, however long PolyDrop takes for what follows.
            self.followed.retain(|_, one| !shared(&one.shared).is_asking);
            let waiting: Vec<_> =
                self.transfers.iter().filter(|one| self.waits(one)).map(|one| one.id.clone()).collect();
            for id in waiting {
                self.endings.entry(id).or_insert(Ending { method: REJECT, duty: Duty::default() });
            }
            // There can be a file that nobody has heard of yet.
            self.changed();
        }
        if seen.is_shut() && !shut.is_shut() {
            self.changed();
            for hide in self.hides.iter_mut().flatten() {
                hide.since = self.moment;
            }
        }
        if !shut.is_asleep && self.sleep.as_ref().is_some_and(|sleep| sleep.since.is_none()) {
            self.changed();
            if let Some(sleep) = &mut self.sleep {
                (sleep.slept, sleep.since) = (None, Some(self.moment));
            }
        }
    }

    fn looks(&mut self) {
        if !self.is_due || self.is_looking {
            return;
        }
        (self.is_due, self.is_looking) = (false, true);
        let (bus, who, since, tells) = (self.bus.clone(), self.who.clone(), self.moment, self.tells_done.clone());
        let looks = async move {
            let found = match &who {
                Some(who) => Found::Somebody(look(&bus, who).await),
                None => Found::Nobody { is_installed: is_installed(&bus).await },
            };
            tells.try_send(Done::Looked { who, since, found }).ok();
        };
        self.bus.executor().spawn(looks, "reads PolyDrop").detach();
    }

    fn is_taken(&self, transfer: &Transfer) -> bool {
        let Some(who) = self.who.clone() else { return false };
        self.followed.get(&(who, transfer.id.clone())).is_some_and(|one| shared(&one.shared).is_taken)
    }

    /// Whether the user has still to say whether it may come.
    fn waits(&self, transfer: &Transfer) -> bool {
        transfer.comes && transfer.phase == Phase::Waits && !self.is_taken(transfer)
    }

    /// Whether files of a protocol are on their way, or the user waits for a device to take one.
    fn is_busy(&self, protocol: Protocol) -> bool {
        let mut mine = self.transfers.iter().filter(|one| one.protocol == protocol);
        mine.any(|one| !one.phase.is_over() && !self.waits(one))
    }

    /// Asks about what has come, or declines it where nobody can be asked. For sleep it ends the others as well.
    fn ends(&mut self) {
        let who = self.who.clone();
        let is_there = |id: &str| self.transfers.iter().any(|one| one.id == id && !one.phase.is_over());
        // One that was asked about is not taken for a new one before its end is read.
        self.followed.retain(|(of, id), one| {
            !one.is_over() || who.as_ref() == Some(of) && is_there(id) && !shared(&one.shared).is_void
        });
        self.endings.retain(|id, _| is_there(id));
        if let Some(who) = &who {
            for transfer in self.transfers.clone().iter().filter(|one| !one.phase.is_over()) {
                self.goes_on(who, transfer);
            }
            let due = self.endings.iter().filter(|(_, ending)| ending.duty.is_due(self.events));
            for (id, method) in due.map(|(id, ending)| (id.clone(), ending.method)).collect::<Vec<_>>() {
                let of = id.clone();
                let done = |call, answer: zbus::Result<()>| Done::Ended { id: of, call, is_agreed: answer.is_ok() };
                let call = self.calls(who, method, (id.clone(),), |_| None, done);
                if let Some(ending) = self.endings.get_mut(&id) {
                    ending.duty.is_sent(call, self.events);
                }
            }
        }
        let is_known = self.sharing.is_some() || who.is_none();
        self.sleep.take_if(|sleep| is_known && sleep.since.is_some_and(|since| self.read >= since));
    }

    /// Whether a transfer may, and who follows it.
    fn goes_on(&mut self, who: &Who, transfer: &Transfer) {
        let (key, id) = ((who.clone(), transfer.id.clone()), || transfer.id.clone());
        let is_waiting = self.waits(transfer);
        if is_waiting {
            if self.gate.read().is_shut() || self.endings.contains_key(&transfer.id) {
                self.followed.remove(&key);
                self.endings.entry(id()).or_insert(Ending { method: REJECT, duty: Duty::default() });
                return;
            }
        } else if self.endings.get(&transfer.id).is_some_and(|ending| ending.method == REJECT) {
            // Somebody else has taken it before that.
            self.endings.remove(&transfer.id);
        }
        if transfer.comes && !self.followed.contains_key(&key) {
            self.follows(key.clone(), transfer.clone());
        }
        let Some(sleep) = &mut self.sleep else { return };
        if is_waiting {
            sleep.spared.insert(id());
        } else if !sleep.spared.contains(&transfer.id) && !self.endings.contains_key(&transfer.id) {
            if let Some(one) = self.followed.get(&key) {
                shared(&one.shared).wakes = Some(sleep.wakes.clone());
            }
            self.endings.insert(id(), Ending { method: CANCEL, duty: Duty::default() });
        }
    }

    fn follows(&mut self, key: (Who, String), transfer: Transfer) {
        let shared = Arc::<Mutex<Shared>>::default();
        let follows = Follows {
            bus: self.bus.clone(),
            asker: self.asker.clone(),
            gate: self.gate.clone(),
            who: key.0.clone(),
            transfer,
            times: self.seen.times,
            shared: shared.clone(),
        };
        let runs = self.bus.executor().spawn(follows.run(), "follows a file from a device");
        self.followed.insert(key, Followed { _runs: runs, shared });
    }

    /// Calls for each that has to be hidden and is not.
    fn hides(&mut self) {
        let Some(who) = self.who.clone() else { return };
        for (at, protocol) in Protocol::ALL.into_iter().enumerate() {
            let Some(hide) = self.hides[at] else { continue };
            let (is_agreed, mut is_due) = (hide.duty.step == Step::Agreed, hide.duty.is_due(self.events));
            if is_agreed {
                if self.read < hide.since {
                    continue;
                }
                // AirDrop says nothing of itself while it is paused, so what it says counts only after it has agreed.
                if self.sharing.as_ref().is_none_or(|sharing| sharing.of(protocol).seen == Seen::Hidden) {
                    // One that it has not answered can still show the computer, and so can another program on a locked screen.
                    self.hides[at] = (self.seen.is_shut() || !self.shows[at].is_empty()).then_some(hide);
                    continue;
                }
                is_due |= hide.doubted != Some(self.events);
            }
            if !is_due || hide.waits && self.is_busy(protocol) {
                continue;
            }
            let done = move |call, answer: zbus::Result<()>| Done::Hidden { at, call, is_agreed: answer.is_ok() };
            let call = self.calls(&who, "SetVisibility", (protocol.id(), 0_u32), |_| None, done);
            if let Some(hide) = &mut self.hides[at] {
                hide.duty.is_sent(call, self.events);
                hide.doubted = is_agreed.then_some(self.events);
            }
        }
    }

    fn shows(&mut self) {
        let Some(who) = self.who.clone() else { return };
        for (at, protocol) in Protocol::ALL.into_iter().enumerate() {
            let Some(wish) = self.wishes[at].take() else { continue };
            if wish.until < Instant::now() || wish.who.as_ref() != Some(&who) {
                continue;
            }
            let is_open = self.hides[at].is_some_and(|hide| hide.duty.step == Step::Sent)
                || self.shows[at].iter().any(|show| !show.is_late);
            let Some(sharing) = self.sharing.as_ref().filter(|_| self.read >= wish.since && !is_open) else {
                self.wishes[at] = Some(wish);
                continue;
            };
            let side = sharing.of(protocol);
            if !side.is_usable() {
                continue;
            }
            // AirDrop refuses a second call while it is visible or on its way there, and then the user has what they want.
            let is_there = protocol == Protocol::AirDrop && side.seen != Seen::Hidden;
            let gate = self.gate.clone();
            let shows = || {
                (self.hides[at], self.troubles[at]) = (None, None);
                if !is_there {
                    let done = move |call, answer| Done::Shown(at, call, answer);
                    let late = |call| Some(Done::Late(at, call));
                    let call = self.calls(&who, "SetVisibility", (protocol.id(), SHOWN), late, done);
                    self.shows[at].push(Show { call, is_late: false });
                }
            };
            gate.passes(wish.times, shows);
        }
    }

    /// Starts it when the user wants that and it is known that it does not run.
    fn starts(&mut self) {
        let Some((_, times)) = self.starts.filter(|(since, _)| self.read >= *since) else { return };
        self.starts = None;
        if self.who.is_some() || self.now != Some(Now::Rests) {
            return;
        }
        let starts = || {
            // Its name on the bus says that it runs.
            let bus = self.bus.clone();
            self.bus.executor().spawn(async move { bus::start(&bus, NAME).await }, "starts PolyDrop").detach();
        };
        match times {
            Some(times) => _ = self.gate.passes(times, starts),
            None => starts(),
        }
    }

    /// Whether nothing more comes of waiting. What PolyDrop refuses does not hold sleep up.
    fn is_done(&self) -> bool {
        let hides = self.hides.iter().flatten().any(|hide| matches!(hide.duty.step, Step::Due | Step::Sent));
        let ends = self.endings.values().any(|ending| ending.duty.step != Step::Refused);
        let shows = self.shows.iter().any(|shows| !shows.is_empty());
        self.who.is_none() || !(hides || ends || shows || self.is_due || self.is_looking)
    }

    fn lets_sleep(&mut self) {
        // The answer to a call that is on its way finds out by itself.
        if self.holds.take().is_some() {
            self.holding = Duty::default();
        }
    }

    fn holds_sleep(&mut self) {
        if self.seen.is_asleep {
            if self.is_done() || self.sleep.as_ref().is_none_or(|sleep| sleep.until <= Instant::now()) {
                self.lets_sleep();
            }
            return;
        }
        let Some(system) = self.system.filter(|_| self.who.is_some()) else { return self.lets_sleep() };
        if self.holds.is_some() || !self.holding.is_due(self.events) {
            return;
        }
        self.holding.is_sent(0, self.events);
        let (system, tells) = (system.clone(), self.tells_done.clone());
        let holds = async move {
            let [path, interface, method] = LOGIND;
            let what = ("sleep", "Dwerg", "Hides the computer from devices nearby", "delay");
            let holds = async {
                let asks = system.call_method(Some("org.freedesktop.login1"), path, Some(interface), method, &what);
                asks.await?.body().deserialize::<OwnedFd>()
            };
            let late = async {
                Timer::after(SOON).await;
                Err(zbus::Error::Failure("logind does not answer".into()))
            };
            let holds = future::or(holds, late).await;
            if let Err(error) = &holds {
                tracing::info!("the computer can sleep before it is hidden: {}", name_of(error));
            }
            tells.try_send(Done::Holds(holds.ok())).ok();
        };
        self.bus.executor().spawn(holds, "holds sleep up").detach();
    }

    fn says(&mut self) {
        let Some(mut now) = self.now.clone() else { return };
        if let Now::Runs(sharing) = &mut now {
            for (protocol, trouble) in Protocol::ALL.into_iter().zip(&self.troubles) {
                let side = sharing.of_mut(protocol);
                // One that came late is there all the same.
                if trouble.is_some() && side.seen == Seen::Hidden {
                    side.trouble.clone_from(trouble);
                }
            }
        }
        if self.told.as_ref() != Some(&now) {
            self.tells.try_send(now.clone()).ok();
            self.told = Some(now);
        }
    }
}

/// Does what the shell orders, asks the user about what comes, and says how PolyDrop does. It ends with the orders or with
/// the bus. Without the machine's bus the computer stays visible when it goes to sleep.
pub async fn follow(
    session: &Connection,
    system: Option<&Connection>,
    asker: &Asker,
    orders: Ordered,
    tells: Sender<Now>,
) -> zbus::Result<()> {
    enum Happened {
        /// It was locked or unlocked, or something else is to be looked at again.
        Stirred,
        News(News),
        Done(Done),
        Ordered(Given),
        Late,
    }
    let Ordered { gate, given, stirred } = orders;
    let mut news = hear_from(session, NAME, [rule()?], News::default()).await?;
    let _sleeps = match system {
        Some(system) => {
            let rule = MatchRule::builder().msg_type(Type::Signal).sender("org.freedesktop.login1")?;
            let rule = rule.interface(LOGIND[1])?.member("PrepareForSleep")?.build();
            hear(system, [rule], Sleeps(gate.clone())).await.ok()
        }
        None => None,
    };
    let (tells_done, done) = async_channel::unbounded();
    let mut client = Client {
        bus: session,
        system,
        asker,
        gate,
        tells,
        tells_done,
        now: None,
        told: None,
        who: None,
        sharing: None,
        transfers: Vec::new(),
        followed: HashMap::new(),
        endings: HashMap::new(),
        hides: [None; 2],
        shows: Default::default(),
        wishes: [None, None],
        starts: None,
        troubles: [None, None],
        seen: Shut::default(),
        sleep: None,
        holds: None,
        holding: Duty::default(),
        moment: 1,
        read: 0,
        calls: 0,
        events: 0,
        is_due: true,
        is_looking: false,
    };
    client.belongs_to(dwerg_calls::owner(session, NAME).await?);
    loop {
        client.acts();
        let heard = async { news.next_of(News::take).await.map(Happened::News) };
        let stirred = async { stirred.recv().await.ok().map(|()| Happened::Stirred) };
        let done = async { done.recv().await.ok().map(Happened::Done) };
        let ordered = async { given.recv().await.ok().map(Happened::Ordered) };
        let is_held = client.seen.is_asleep && client.holds.is_some();
        let until = client.sleep.as_ref().filter(|_| is_held).map(|sleep| sleep.until);
        let late = async {
            match until {
                Some(until) => Timer::at(until).await,
                None => future::pending().await,
            };
            Some(Happened::Late)
        };
        let happened = future::or(stirred, future::or(heard, future::or(done, future::or(ordered, late)))).await;
        match happened {
            Some(Happened::News(news)) => client.hears(news),
            Some(Happened::Done(done)) => client.takes(done),
            Some(Happened::Ordered(given)) => client.obeys(given),
            Some(Happened::Stirred | Happened::Late) => {}
            None => return Ok(()),
        }
    }
}

/// Says how PolyDrop does and changes what the user changes there. With each state comes what went wrong with the last change,
/// if it did. It ends with the changes or with the bus.
pub async fn settings(
    session: &Connection,
    changes: Receiver<Change>,
    tells: Sender<(Now, Option<String>)>,
) -> zbus::Result<()> {
    let mut news = hear_from(session, NAME, [rule()?], Again::when(matters)).await?;
    let (mut wrong, mut known) = (None, (None, Now::Rests));
    loop {
        let who = dwerg_calls::owner(session, NAME).await?;
        let now = match &who {
            Some(one) => match look(session, one).await {
                Look::Runs(sharing, _) => Now::Runs(sharing),
                Look::Unsupported => Now::Unsupported,
                Look::Silent if known.0 == who => known.1,
                Look::Silent => Now::Rests,
            },
            None if is_installed(session).await => Now::Rests,
            None => Now::Absent,
        };
        known = (who.clone(), now.clone());
        let can_start = now == Now::Rests;
        if tells.send((now, wrong.clone())).await.is_err() {
            return Ok(());
        }
        let changed = async { news.next_of(|all| all.take().then_some(None)).await };
        let asked = async { changes.recv().await.ok().map(Some) };
        let Some(change) = future::or(changed, asked).await else { return Ok(()) };
        // What PolyDrop changes by itself leaves the sentence for who reads it.
        let Some(change) = change else { continue };
        wrong = None;
        let (key, value) = match change {
            Change::Open => {
                if can_start {
                    bus::start(session, NAME).await;
                    let runs = dwerg_calls::owner(session, NAME).await?.is_some();
                    wrong = (!runs).then(|| "PolyDrop could not start.".into());
                }
                continue;
            }
            Change::Use(protocol, is_on) => (protocol.switch(), Value::from(is_on)),
            Change::Name(name) => ("DeviceName", Value::from(name)),
            Change::Folder(folder) => ("DownloadDir", Value::from(folder)),
        };
        let Some(who) = who else { continue };
        if let Err(error) = ask(session, &who, PROPERTIES, "Set", &(INTERFACE, key, value), SOON).await {
            wrong = Some(sentence(&error));
        }
    }
}

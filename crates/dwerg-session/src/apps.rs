//! Apps that show nothing and play nothing run on the efficient cores until they do again, and everybody else on all.
//!
//! The compositor says what is seen and the shell what is heard, over the user's bus. systemd has each app in a unit of its
//! own, and gives that the cores.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{
    Connection,
    fdo::{self, DBusProxy},
    interface,
    message::{Flags, Header, Message, Type},
    names::{BusName, UniqueName},
    proxy,
    zvariant::Value,
};

use crate::{
    systemd::{ListedUnit, ManagerProxy},
    topology::{Topology, cores, mask},
};

pub const NAME: &str = "org.dwerg.Housekeeping";
pub const PATH: &str = "/org/dwerg/Housekeeping";

/// How long nothing of an app is seen or heard before it goes. The compositor waits before it says that a window is not
/// seen, so this is for the pause between two songs.
const QUIET: Duration = Duration::from_secs(2);

/// How often the apps on the efficient cores are looked at for a terminal, and logind is asked what holds the machine. The
/// kernel tells nobody of a process that comes, and logind can stop to answer.
const RECHECK: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(10) };

/// How long logind may take for an answer.
const PATIENCE: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(5) };

/// How long systemd may take to say that it has given cores back, before it is asked again.
const ANSWER: Duration = Duration::from_secs(1);
/// The first pause after it refused, and the longest. Each is twice the one before.
const AGAIN: Duration = Duration::from_millis(100);
const AT_MOST: Duration = Duration::from_secs(10);

/// What systemd calls the cores of a unit.
const PROPERTY: &str = "AllowedCPUs";
const NO_UNIT: &str = "org.freedesktop.systemd1.NoSuchUnit";

type Who = UniqueName<'static>;

#[derive(Clone, Debug)]
pub enum Heard {
    /// All apps with a window or a hold: the unit, whether it needs every core, and whether it is a game.
    Windows(Who, u32, Vec<(String, bool, bool)>),
    /// The units that play or record, and whether that is all of them.
    Sounds(Who, u32, BTreeSet<String>, bool),
    /// A connection has ended.
    Gone(Who),
    /// The units that hold the machine at logind, or none when it does not say so.
    Held(Option<BTreeSet<String>>),
    /// What the user wants.
    Allowed(bool),
}

/// Which cores a unit gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cores {
    Efficient,
    /// All of them by name. The unit stays one that has cores of its own, so that the way back is short.
    Every,
    /// Whatever it had before us.
    Usual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum App {
    Awake,
    /// Nothing of it is seen or heard since then.
    Quiet(Instant),
    /// With its control group.
    Rests(String),
    /// It would go now, but stays where it is until it was needed once more.
    Stays,
}

/// What somebody says, with who it is and the number of the message. Two of them can be read in the wrong order.
struct Said<T> {
    who: Who,
    serial: u32,
    what: T,
}

fn newer<T>(last: Option<&Said<T>>, who: &Who, serial: u32) -> bool {
    last.is_none_or(|last| last.who != *who || last.serial < serial)
}

/// All that decides where an app runs.
#[derive(Default)]
pub struct Apps {
    windows: Option<Said<BTreeMap<String, bool>>>,
    sounds: Option<Said<(BTreeSet<String>, bool)>>,
    held: Option<BTreeSet<String>>,
    /// A game stays one for as long as its unit is there, also between two windows.
    games: BTreeSet<String>,
    is_allowed: bool,
    apps: BTreeMap<String, App>,
    /// Those that got cores from us.
    ours: BTreeSet<String>,
}

impl Apps {
    /// What is to be done now.
    pub fn hear(&mut self, heard: Heard, now: Instant) -> Vec<(String, Cores)> {
        match heard {
            Heard::Windows(who, serial, all) if newer(self.windows.as_ref(), &who, serial) => {
                self.games.extend(all.iter().filter(|(.., game)| *game).map(|(unit, ..)| unit.clone()));
                let what = all.into_iter().map(|(unit, every_core, _)| (unit, every_core)).collect();
                self.windows = Some(Said { who, serial, what });
            }
            Heard::Sounds(who, serial, units, is_all) if newer(self.sounds.as_ref(), &who, serial) => {
                self.sounds = Some(Said { who, serial, what: (units, is_all) });
            }
            Heard::Windows(..) | Heard::Sounds(..) => {}
            Heard::Gone(who) => {
                self.windows.take_if(|said| said.who == who);
                self.sounds.take_if(|said| said.who == who);
            }
            Heard::Held(units) => self.held = units,
            Heard::Allowed(is_allowed) => self.is_allowed = is_allowed,
        }
        self.settle(now)
    }

    fn settle(&mut self, now: Instant) -> Vec<(String, Cores)> {
        let windows = self.windows.iter().flat_map(|said| said.what.keys());
        for unit in windows.chain(self.sounds.iter().flat_map(|said| &said.what.0)) {
            if is_an_app(unit) && !self.apps.contains_key(unit) {
                self.apps.insert(unit.clone(), App::Awake);
            }
        }
        let units: Vec<_> = self.apps.keys().cloned().collect();
        let mut orders = Vec::new();
        for unit in units {
            let is_needed = self.needs_every_core(&unit);
            let Some(app) = self.apps.get_mut(&unit) else { continue };
            match app {
                App::Awake if !is_needed => *app = App::Quiet(now),
                App::Awake => {}
                _ if !is_needed => {}
                App::Rests(_) => {
                    *app = App::Awake;
                    orders.push((unit, Cores::Every));
                }
                App::Quiet(_) | App::Stays => *app = App::Awake,
            }
        }
        if !self.is_allowed {
            orders = std::mem::take(&mut self.ours).into_iter().map(|unit| (unit, Cores::Usual)).collect();
        }
        orders
    }

    /// Also when it is not known what is seen or heard, or what holds the machine.
    fn needs_every_core(&self, unit: &str) -> bool {
        let is_seen =
            self.windows.as_ref().is_none_or(|said| said.what.get(unit).is_some_and(|every_core| *every_core));
        let is_heard =
            self.sounds.as_ref().is_none_or(|Said { what: (units, is_all), .. }| !is_all || units.contains(unit));
        let is_held = self.held.as_ref().is_none_or(|held| held.contains(unit));
        !self.is_allowed || is_seen || is_heard || is_held || self.games.contains(unit)
    }

    /// The next one that goes, and when.
    pub fn next(&self) -> Option<(Instant, String)> {
        let quiet = self.apps.iter().filter_map(|(unit, app)| match app {
            App::Quiet(since) => Some((*since + QUIET, unit)),
            _ => None,
        });
        quiet.min().map(|(at, unit)| (at, unit.clone()))
    }

    /// It has the efficient cores from now on.
    pub fn rests(&mut self, unit: &str, group: String) {
        self.apps.insert(unit.to_owned(), App::Rests(group));
        self.ours.insert(unit.to_owned());
    }

    /// It stays where it is, until it was needed once more.
    pub fn stays(&mut self, unit: &str) {
        self.apps.insert(unit.to_owned(), App::Stays);
    }

    /// Those on the efficient cores, with their control groups.
    fn resting(&self) -> impl Iterator<Item = (&String, &String)> {
        self.apps.iter().filter_map(|(unit, app)| match app {
            App::Rests(group) => Some((unit, group)),
            _ => None,
        })
    }

    /// Those that it could be over with.
    fn at_rest(&self) -> impl Iterator<Item = &String> {
        self.apps.iter().filter(|(_, app)| matches!(app, App::Rests(_) | App::Stays)).map(|(unit, _)| unit)
    }

    /// It is not there any more.
    pub fn forget(&mut self, unit: &str) {
        self.apps.remove(unit);
        self.ours.remove(unit);
        self.games.remove(unit);
    }
}

/// Whether a unit is one that an app was started in, by us, another launcher, Flatpak or the bus. Not the desktop's own.
fn is_an_app(unit: &str) -> bool {
    unit.starts_with("app-") || unit.starts_with("dbus-:")
}

struct Service(Sender<Heard>);

impl Service {
    fn tell(&self, header: &Header<'_>, heard: impl FnOnce(Who, u32) -> Heard) -> fdo::Result<()> {
        let who = header.sender().ok_or_else(|| fdo::Error::Failed("nobody has sent this".into()))?;
        self.0.try_send(heard(who.to_owned(), header.primary().serial_num().get())).ok();
        Ok(())
    }
}

#[interface(name = "org.dwerg.Housekeeping")]
impl Service {
    /// The compositor's: all apps with a window or a hold.
    fn windows(&self, apps: Vec<(String, bool, bool)>, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.tell(&header, |who, serial| Heard::Windows(who, serial, apps))
    }

    /// The shell's: the units that play or record, and whether that is all of them.
    fn sounds(&self, units: Vec<String>, is_all: bool, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.tell(&header, |who, serial| Heard::Sounds(who, serial, units.into_iter().collect(), is_all))
    }
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
trait Logind {
    /// What, who, why, how, the user and the process of each.
    fn list_inhibitors(&self) -> zbus::Result<Vec<(String, String, String, String, u32, u32)>>;
    #[zbus(property)]
    fn block_inhibited(&self) -> zbus::Result<String>;
}

/// Where the kernel shows what it knows, which is `/` but for a test.
pub struct Machine<'a> {
    pub root: &'a Path,
    pub topology: Topology,
}

impl Machine<'_> {
    /// Whether the user's systemd may give out cores. It has that from the system's.
    pub fn has_cores_to_give(&self) -> bool {
        let own = fs::read_to_string(self.root.join("proc/self/cgroup")).unwrap_or_default();
        let manager = own.lines().find_map(|line| line.strip_prefix("0::/")).and_then(|path| {
            let mut parts = path.split_inclusive('/').scan(0, |end, part| {
                *end += part.len();
                Some((*end, part.trim_end_matches('/')))
            });
            let (end, _) = parts.find(|(_, part)| part.starts_with("user@") && part.ends_with(".service"))?;
            path.get(..end)
        });
        let file = manager.map(|manager| self.root.join("sys/fs/cgroup").join(manager).join("cgroup.controllers"));
        let controllers = file.and_then(|file| fs::read_to_string(file).ok()).unwrap_or_default();
        controllers.split_ascii_whitespace().any(|controller| controller == "cpuset")
    }

    /// Whether something in a unit is in a terminal: a build that nobody looks at is still waited for.
    fn has_terminal(&self, group: &str) -> bool {
        if group.is_empty() {
            return false;
        }
        let folder = self.root.join("sys/fs/cgroup").join(group.trim_start_matches('/'));
        let processes = fs::read_to_string(folder.join("cgroup.procs")).unwrap_or_default();
        let in_one = |process: &str| {
            let stat = fs::read_to_string(self.root.join("proc").join(process).join("stat")).ok()?;
            // The name of the program is in brackets, and can have spaces and brackets of its own.
            Some(stat.rsplit_once(')')?.1.split_ascii_whitespace().nth(4)? != "0")
        };
        let inner = fs::read_dir(&folder).into_iter().flatten().flatten();
        let inner = inner.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        processes.lines().any(|process| in_one(process) == Some(true))
            || inner
                .filter_map(|entry| Some(format!("{group}/{}", entry.file_name().to_str()?)))
                .any(|it| self.has_terminal(&it))
    }

    fn unit_of(&self, process: u32) -> Option<String> {
        let groups = fs::read_to_string(self.root.join(format!("proc/{process}/cgroup"))).ok()?;
        let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
        path.rsplit('/').find(|name| name.ends_with(".service") || name.ends_with(".scope")).map(Into::into)
    }

    /// The units that hold the machine with a lock that keeps something from happening. One that only delays it is no work:
    /// every app that wants to hear of the machine's sleep has it for as long as it runs, as many made with Electron do.
    async fn held(&self, logind: &LogindProxy<'_>) -> zbus::Result<BTreeSet<String>> {
        let all = logind.list_inhibitors().await?.into_iter().filter(|(.., how, _, _)| how.starts_with("block"));
        Ok(all.filter_map(|(.., process)| self.unit_of(process)).collect())
    }
}

/// What becomes of an app that is not needed.
enum Fate {
    Rests(String),
    Stays,
    Ended,
    /// What holds the machine is not what was known.
    Held(Option<BTreeSet<String>>),
}

/// Cores that systemd was asked to give back and has not said that it did.
struct Owed {
    cores: Cores,
    /// The number of the message that asked last, while there can be an answer to it.
    serial: Option<u32>,
    /// When it is asked again.
    at: Instant,
    pause: Duration,
}

struct Keeper<'a> {
    bus: &'a Connection,
    manager: ManagerProxy<'a>,
    logind: Option<LogindProxy<'a>>,
    machine: &'a Machine<'a>,
}

impl Keeper<'_> {
    /// Asks for it, and for cores that are given back writes down that an answer is owed. systemd does what it is asked in
    /// the order in which it was, so nobody waits for that, and the last word about a unit is the one that counts.
    async fn give(&self, owed: &mut BTreeMap<String, Owed>, unit: &str, cores: Cores) -> zbus::Result<()> {
        let serial = self.ask(unit, cores).await?;
        if cores == Cores::Efficient {
            owed.remove(unit);
        } else {
            let at = Instant::now() + ANSWER;
            owed.insert(unit.to_owned(), Owed { cores, serial: Some(serial), at, pause: AGAIN });
        }
        Ok(())
    }

    /// Gives the number of the message.
    async fn ask(&self, unit: &str, cores: Cores) -> zbus::Result<u32> {
        let Topology { all, efficient } = &self.machine.topology;
        let mask = match cores {
            Cores::Efficient => mask(efficient),
            Cores::Every => mask(all),
            Cores::Usual => Vec::new(),
        };
        tracing::debug!(unit, ?cores, "has these from now on");
        let manager = self.manager.inner();
        let message = Message::method_call(manager.path(), "SetUnitProperties")?
            .destination(manager.destination())?
            .interface(manager.interface())?
            .with_flags(Flags::NoAutoStart)?
            .build(&(unit, true, vec![(PROPERTY, Value::from(mask))]))?;
        self.bus.send(&message).await?;
        Ok(message.primary_header().serial_num().get())
    }

    /// The units that hold the machine, or none when logind does not say so in time. `until` is when that is over.
    async fn held(&self, until: Instant) -> Option<BTreeSet<String>> {
        let asks = async {
            let held = self.machine.held(self.logind.as_ref()?).await;
            held.inspect_err(|error| tracing::warn!("it is not known what holds the machine: {error}")).ok()
        };
        let late = async {
            Timer::at(until).await;
            tracing::warn!("it is not known what holds the machine: logind does not answer");
            None
        };
        future::or(asks, late).await
    }

    /// Looks at one that would go now. With it comes which of the others have ended.
    async fn look(&self, unit: &str, others: &[String]) -> zbus::Result<(Fate, Vec<String>)> {
        let names: Vec<_> = others.iter().map(String::as_str).chain([unit]).collect();
        let listed = self.manager.list_units_by_names(&names).await?;
        let runs = |listed: &&ListedUnit| matches!(&*listed.3, "active" | "activating" | "reloading" | "deactivating");
        let there: BTreeMap<_, _> = listed.iter().filter(runs).map(|listed| (&*listed.0, &listed.6)).collect();
        let ended = others.iter().filter(|unit| !there.contains_key(&***unit)).cloned().collect();
        let Some(path) = there.get(unit) else { return Ok((Fate::Ended, ended)) };
        let kind = if unit.ends_with(".scope") { "Scope" } else { "Service" };
        let kind = format!("org.freedesktop.systemd1.{kind}");
        let about = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(self.bus)
            .destination("org.freedesktop.systemd1")?
            .path(path.as_str())?
            .interface(kind)?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?;
        let given: Vec<u8> = about.get_property(PROPERTY).await?;
        let Topology { all, efficient } = &self.machine.topology;
        if !given.is_empty() && ![all, efficient].iter().any(|ours| same(&given, &mask(ours))) {
            // Somebody else has chosen them.
            return Ok((Fate::Stays, ended));
        }
        let group: String = about.get_property("ControlGroup").await?;
        if self.machine.has_terminal(&group) {
            return Ok((Fate::Stays, ended));
        }
        let held = self.held(Instant::now() + PATIENCE).await;
        let is_free = held.as_ref().is_some_and(|held| !held.contains(unit));
        Ok((if is_free { Fate::Rests(group) } else { Fate::Held(held) }, ended))
    }
}

/// Without the empty bytes at the end, of which systemd has some.
fn same(one: &[u8], other: &[u8]) -> bool {
    let long = one.len().max(other.len());
    (0..long).all(|at| one.get(at).unwrap_or(&0) == other.get(at).unwrap_or(&0))
}

/// Sees to the apps until the bus ends.
pub async fn keep(
    bus: &Connection,
    system: Option<&Connection>,
    machine: &Machine<'_>,
    (tell, hear): (Sender<Heard>, Receiver<Heard>),
) -> zbus::Result<()> {
    let names = DBusProxy::new(bus).await?;
    let mut ends = names.receive_name_owner_changed_with_args(&[(2, "")]).await?;
    bus.object_server().at(PATH, Service(tell.clone())).await?;
    let logind = match system {
        Some(system) => Some(LogindProxy::new(system).await?),
        None => None,
    };
    let keeper = Keeper { bus, manager: ManagerProxy::new(bus).await?, logind: logind.clone(), machine };
    bus.request_name(NAME).await?;
    let gone = async {
        while let Some(end) = ends.next().await {
            if let BusName::Unique(name) = end.args()?.name() {
                tell.try_send(Heard::Gone(name.to_owned())).ok();
            }
        }
        Err(zbus::Error::InputOutput(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into()))
    };
    let holds = async {
        // Without it nobody goes to the efficient cores.
        let Some(logind) = &logind else { return future::pending().await };
        let mut changes = logind.receive_block_inhibited_changed().await;
        loop {
            tell.try_send(Heard::Held(keeper.held(Instant::now() + PATIENCE).await)).ok();
            if changes.next().await.is_none() {
                return future::pending().await;
            }
        }
    };
    future::or(future::or(gone, holds), serve(&keeper, &hear)).await
}

enum Next {
    Heard(Heard),
    Looked(String, zbus::Result<(Fate, Vec<String>)>),
    Recheck(Option<BTreeSet<String>>),
    /// systemd has answered: the number of what it was asked, and the error's name when it did not do it.
    Answered(u32, Option<String>),
    /// It has to be asked again for this unit.
    Again(String),
}

async fn serve(keeper: &Keeper<'_>, hear: &Receiver<Heard>) -> zbus::Result<()> {
    let mut apps = Apps::default();
    let mut owed = BTreeMap::<String, Owed>::new();
    let mut messages = zbus::MessageStream::from(keeper.bus);
    let (mut recheck, mut was_checked) = (Instant::now(), false);
    loop {
        let next = apps.next();
        let others: Vec<_> = apps.at_rest().cloned().collect();
        // Once logind was not there, nobody else sees that it is again.
        let is_checked = apps.resting().next().is_some() || (keeper.logind.is_some() && apps.held.is_none());
        if is_checked && !was_checked {
            recheck = Instant::now() + RECHECK;
        }
        was_checked = is_checked;
        let again = owed.iter().map(|(unit, owed)| (owed.at, unit.clone())).min();
        let is_awaited = |serial| owed.values().any(|owed| owed.serial == Some(serial));
        let answers = async {
            while let Some(message) = messages.next().await {
                let Ok(message) = message else { break };
                let header = message.header();
                let Some(serial) = header.reply_serial().map(|serial| serial.get()).filter(|it| is_awaited(*it)) else {
                    continue;
                };
                let error = (message.message_type() == Type::Error)
                    .then(|| header.error_name().map(ToString::to_string).unwrap_or_default());
                return Ok(Next::Answered(serial, error));
            }
            future::pending().await
        };
        let repeats = async {
            let Some((at, unit)) = again else { return future::pending().await };
            Timer::at(at).await;
            Ok(Next::Again(unit))
        };
        let news = async { hear.recv().await.map(Next::Heard) };
        let goes = async {
            let Some((at, unit)) = next else { return future::pending().await };
            Timer::at(at).await;
            let looked = keeper.look(&unit, &others).await;
            Ok(Next::Looked(unit, looked))
        };
        let checks = async {
            if !is_checked {
                return future::pending().await;
            }
            Timer::at(recheck).await;
            Ok(Next::Recheck(keeper.held(recheck + PATIENCE).await))
        };
        // What is told goes first, so an app that is shown never waits for another one to be looked at.
        let rest = future::or(future::or(answers, repeats), future::or(checks, goes));
        match future::or(news, rest).await {
            Ok(Next::Heard(heard)) => {
                for (unit, cores) in apps.hear(heard, Instant::now()) {
                    keeper.give(&mut owed, &unit, cores).await?;
                }
            }
            Ok(Next::Answered(serial, error)) => {
                let Some(unit) =
                    owed.iter().find(|(_, owed)| owed.serial == Some(serial)).map(|(unit, _)| unit.clone())
                else {
                    continue;
                };
                match error.as_deref() {
                    None => drop(owed.remove(&unit)),
                    Some(NO_UNIT) => {
                        owed.remove(&unit);
                        apps.forget(&unit);
                    }
                    Some(error) => {
                        tracing::warn!(unit, "does not have its cores back yet: {error}");
                        if let Some(owed) = owed.get_mut(&unit) {
                            (owed.serial, owed.at) = (None, Instant::now() + owed.pause);
                            owed.pause = (owed.pause * 2).min(AT_MOST);
                        }
                    }
                }
            }
            Ok(Next::Again(unit)) => {
                if let Some(owed) = owed.get_mut(&unit) {
                    owed.serial = Some(keeper.ask(&unit, owed.cores).await?);
                    owed.at = Instant::now() + ANSWER.max(owed.pause);
                    owed.pause = (owed.pause * 2).min(AT_MOST);
                }
            }
            Ok(Next::Recheck(held)) => {
                recheck = Instant::now() + RECHECK;
                for (unit, cores) in apps.hear(Heard::Held(held), Instant::now()) {
                    keeper.give(&mut owed, &unit, cores).await?;
                }
                let has_terminal =
                    |(unit, group): (&String, &String)| keeper.machine.has_terminal(group).then(|| unit.clone());
                for unit in apps.resting().filter_map(has_terminal).collect::<Vec<_>>() {
                    keeper.give(&mut owed, &unit, Cores::Every).await?;
                    apps.stays(&unit);
                }
            }
            Ok(Next::Looked(unit, looked)) => {
                let (fate, ended) = looked.unwrap_or_else(|error| {
                    tracing::debug!(unit, "stays where it is: {error}");
                    (Fate::Stays, Vec::new())
                });
                ended.iter().for_each(|unit| apps.forget(unit));
                match fate {
                    Fate::Rests(group) => {
                        keeper.give(&mut owed, &unit, Cores::Efficient).await?;
                        apps.rests(&unit, group);
                    }
                    Fate::Stays => apps.stays(&unit),
                    Fate::Ended => apps.forget(&unit),
                    Fate::Held(units) => {
                        for (unit, cores) in apps.hear(Heard::Held(units), Instant::now()) {
                            keeper.give(&mut owed, &unit, cores).await?;
                        }
                    }
                }
            }
            Err(_) => return Ok(()),
        }
    }
}

/// Gives back what a service that ended has left, by the files in which systemd keeps it. `runtime` is `XDG_RUNTIME_DIR`.
pub async fn take_back(bus: &Connection, runtime: &Path, topology: &Topology) -> zbus::Result<()> {
    let units = left(runtime, topology);
    if units.is_empty() {
        return Ok(());
    }
    let manager = ManagerProxy::new(bus).await?;
    for unit in units {
        let nothing = [(PROPERTY, Value::from(Vec::<u8>::new()))];
        for pause in [AGAIN, AGAIN * 2, AGAIN * 4, AGAIN * 8] {
            let late = async {
                Timer::after(ANSWER).await;
                Err(zbus::Error::InputOutput(std::io::Error::from(std::io::ErrorKind::TimedOut).into()))
            };
            let Err(error) = future::or(manager.set_unit_properties(&unit, true, &nothing), late).await else { break };
            if matches!(&error, zbus::Error::MethodError(name, ..) if *name == NO_UNIT) {
                break;
            }
            tracing::warn!(unit, "does not have its cores back yet: {error}");
            Timer::after(pause).await;
        }
    }
    Ok(())
}

fn left(runtime: &Path, topology: &Topology) -> BTreeSet<String> {
    let folders = ["user.control", "transient"].map(|folder| runtime.join("systemd").join(folder));
    let entries = folders.iter().flat_map(fs::read_dir).flatten().flatten();
    let is_ours = |folder: &Path| {
        let text = fs::read_to_string(folder.join(format!("50-{PROPERTY}.conf"))).unwrap_or_default();
        let last = text.lines().filter_map(|line| line.strip_prefix(PROPERTY)?.strip_prefix('=')).next_back();
        last.map(cores).is_some_and(|last| [&topology.all, &topology.efficient].contains(&&last))
    };
    let units = entries.filter_map(|entry| {
        let unit = entry.file_name().to_str()?.strip_suffix(".d")?.to_owned();
        (is_an_app(&unit) && is_ours(&entry.path())).then_some(unit)
    });
    units.collect()
}

#[cfg(test)]
#[path = "apps/tests.rs"]
mod tests;

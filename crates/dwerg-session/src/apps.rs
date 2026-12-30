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
    message::Header,
    names::{BusName, UniqueName},
    proxy,
    proxy::MethodFlags,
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

/// What systemd calls the cores of a unit.
const PROPERTY: &str = "AllowedCPUs";

type Who = UniqueName<'static>;

#[derive(Clone, Debug)]
pub enum Heard {
    /// All apps with a window or a hold: the unit, whether it needs every core, and whether it is a game.
    Windows(Who, u32, Vec<(String, bool, bool)>),
    /// The units that play or record, and whether that is all of them.
    Sounds(Who, u32, BTreeSet<String>, bool),
    /// A connection has ended.
    Gone(Who),
    /// The units that hold the machine at logind.
    Held(BTreeSet<String>),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum App {
    Awake,
    /// Nothing of it is seen or heard since then.
    Quiet(Instant),
    Rests,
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
    held: BTreeSet<String>,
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
                App::Rests => {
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

    /// Also when it is not known what is seen or heard.
    fn needs_every_core(&self, unit: &str) -> bool {
        let is_seen =
            self.windows.as_ref().is_none_or(|said| said.what.get(unit).is_some_and(|every_core| *every_core));
        let is_heard =
            self.sounds.as_ref().is_none_or(|Said { what: (units, is_all), .. }| !is_all || units.contains(unit));
        !self.is_allowed || is_seen || is_heard || self.held.contains(unit) || self.games.contains(unit)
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
    pub fn rests(&mut self, unit: &str) {
        self.apps.insert(unit.to_owned(), App::Rests);
        self.ours.insert(unit.to_owned());
    }

    /// It stays where it is, until it was needed once more.
    pub fn stays(&mut self, unit: &str) {
        self.apps.insert(unit.to_owned(), App::Stays);
    }

    /// Those that it could be over with.
    fn at_rest(&self) -> impl Iterator<Item = &String> {
        self.apps.iter().filter(|(_, app)| matches!(app, App::Rests | App::Stays)).map(|(unit, _)| unit)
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

    /// The units that hold the machine with a lock that keeps something from happening. One that only delays it is held by
    /// everybody who wants to hear of it.
    async fn held(&self, logind: Option<&LogindProxy<'_>>) -> zbus::Result<BTreeSet<String>> {
        let Some(logind) = logind else { return Ok(BTreeSet::new()) };
        let all = logind.list_inhibitors().await?.into_iter().filter(|(.., how, _, _)| how.starts_with("block"));
        Ok(all.filter_map(|(.., process)| self.unit_of(process)).collect())
    }
}

/// What becomes of an app that is not needed.
enum Fate {
    Rests,
    Stays,
    Ended,
    Held(BTreeSet<String>),
}

struct Keeper<'a> {
    bus: &'a Connection,
    manager: ManagerProxy<'a>,
    logind: Option<LogindProxy<'a>>,
    machine: &'a Machine<'a>,
}

impl Keeper<'_> {
    /// systemd does what it is asked in the order in which it was, so nobody waits for an answer.
    async fn give(&self, unit: &str, cores: Cores) -> zbus::Result<()> {
        let Topology { all, efficient } = &self.machine.topology;
        let mask = match cores {
            Cores::Efficient => mask(efficient),
            Cores::Every => mask(all),
            Cores::Usual => Vec::new(),
        };
        tracing::debug!(unit, ?cores, "has these from now on");
        let flags = MethodFlags::NoReplyExpected | MethodFlags::NoAutoStart;
        let body = (unit, true, vec![(PROPERTY, Value::from(mask))]);
        self.manager.inner().call_with_flags::<_, _, ()>("SetUnitProperties", flags, &body).await.map(drop)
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
        if !group.is_empty() && self.machine.has_terminal(&group) {
            return Ok((Fate::Stays, ended));
        }
        let held = self.machine.held(self.logind.as_ref()).await?;
        Ok((if held.contains(unit) { Fate::Held(held) } else { Fate::Rests }, ended))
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
        let Some(logind) = &logind else { return future::pending().await };
        let mut changes = logind.receive_block_inhibited_changed().await;
        while changes.next().await.is_some() {
            match machine.held(Some(logind)).await {
                Ok(held) => drop(tell.try_send(Heard::Held(held))),
                Err(error) => tracing::debug!("it is not known what holds the machine: {error}"),
            }
        }
        future::pending().await
    };
    future::or(future::or(gone, holds), serve(&keeper, &hear)).await
}

async fn serve(keeper: &Keeper<'_>, hear: &Receiver<Heard>) -> zbus::Result<()> {
    let mut apps = Apps::default();
    loop {
        let next = apps.next();
        let others: Vec<_> = apps.at_rest().cloned().collect();
        let news = async { hear.recv().await.map(Err) };
        let goes = async {
            let Some((at, unit)) = next else { return future::pending().await };
            Timer::at(at).await;
            let looked = keeper.look(&unit, &others).await;
            Ok(Ok((unit, looked)))
        };
        // What is told goes first, so an app that is shown never waits for another one to be looked at.
        match future::or(news, goes).await {
            Ok(Err(heard)) => {
                for (unit, cores) in apps.hear(heard, Instant::now()) {
                    keeper.give(&unit, cores).await?;
                }
            }
            Ok(Ok((unit, looked))) => {
                let (fate, ended) = looked.unwrap_or_else(|error| {
                    tracing::debug!(unit, "stays where it is: {error}");
                    (Fate::Stays, Vec::new())
                });
                ended.iter().for_each(|unit| apps.forget(unit));
                match fate {
                    Fate::Rests => {
                        keeper.give(&unit, Cores::Efficient).await?;
                        apps.rests(&unit);
                    }
                    Fate::Stays => apps.stays(&unit),
                    Fate::Ended => apps.forget(&unit),
                    Fate::Held(units) => {
                        for (unit, cores) in apps.hear(Heard::Held(units), Instant::now()) {
                            keeper.give(&unit, cores).await?;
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
        if let Err(error) = manager.set_unit_properties(&unit, true, &[(PROPERTY, Value::from(Vec::<u8>::new()))]).await
        {
            tracing::debug!(unit, "keeps its cores: {error}");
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

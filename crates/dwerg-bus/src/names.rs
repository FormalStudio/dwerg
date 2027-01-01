//! The names by which programs ask that the displays stay on or the machine awake: `org.freedesktop.ScreenSaver` and the
//! four calls of `org.gnome.SessionManager`. What a program asked for goes when its connection does. Until then it has an
//! object that says what it is, which the shell reads before a session ends. By `org.gnome.ScreenSaver` they lock the
//! session and hear of the lock.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use async_io::{Async, Timer};
use dwerg_comp::{
    access::Program,
    bus::{News, Teller},
    idle::Asked,
    lock::Why,
};
use rustix::fd::OwnedFd;
use zbus::{
    Connection, ObjectServer,
    export::ordered_stream::OrderedStreamExt,
    fdo::{self, DBusProxy, RequestNameFlags, RequestNameReply},
    interface,
    message::Header,
    names::{BusName, UniqueName},
    object_server::SignalEmitter,
    zvariant::OwnedObjectPath,
};

use crate::{Facts, first, wake, woken};

/// How much one program can ask for at a time, and how many programs.
const MOST: usize = 64;
const PROGRAMS: usize = 256;

/// The compositor hears of changes this often at most, however fast a program takes and drops.
pub const REST: Duration = Duration::from_millis(100);

/// GNOME's flags for what is not to happen.
const SUSPEND: u32 = 4;
const IDLE: u32 = 8;

const MANAGER: &str = "/org/gnome/SessionManager";
pub const LOCK: &str = "/org/gnome/ScreenSaver";
const LOCK_NAME: &str = "org.gnome.ScreenSaver";

/// How many letters of what a program says are kept.
const LETTERS: usize = 400;

struct Hold {
    cookie: u32,
    /// The app it is for, in the words of who asks. The portal asks for others.
    app: String,
    flags: u32,
}

/// Where what somebody holds with this number is.
fn path(cookie: u32) -> String {
    format!("{MANAGER}/Inhibitor{cookie}")
}

/// One that is held, in the words of who does.
struct Inhibitor {
    app_id: String,
    reason: String,
    flags: u32,
}

impl Inhibitor {
    fn new(app_id: &str, reason: &str, flags: u32) -> Self {
        let [app_id, reason] = [app_id, reason].map(|text| text.chars().take(LETTERS).collect());
        Self { app_id, reason, flags }
    }
}

#[interface(name = "org.gnome.SessionManager.Inhibitor")]
impl Inhibitor {
    fn get_app_id(&self) -> &str {
        &self.app_id
    }

    fn get_reason(&self) -> &str {
        &self.reason
    }

    fn get_flags(&self) -> u32 {
        self.flags
    }
}

#[derive(Default)]
struct Asker {
    holds: Vec<Hold>,
    /// Who it is, once that was looked up.
    program: Program,
}

#[derive(Default)]
struct Askers {
    by: HashMap<UniqueName<'static>, Asker>,
    last: u32,
}

/// What everybody asks for, whichever name it was asked by.
struct List {
    askers: Mutex<Askers>,
    changed: Async<OwnedFd>,
}

impl List {
    fn askers(&self) -> MutexGuard<'_, Askers> {
        self.askers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn add(&self, bus: &Connection, header: &Header<'_>, held: Inhibitor) -> fdo::Result<u32> {
        let (name, flags, app) = (sender(header)?, held.flags, held.app_id.clone());
        let (cookie, is_new) = {
            let mut askers = self.askers();
            let count = askers.by.len();
            askers.last = askers.last.checked_add(1).unwrap_or(1);
            let cookie = askers.last;
            let is_new = !askers.by.contains_key(&name);
            if is_new && count >= PROGRAMS {
                return Err(fdo::Error::LimitsExceeded(format!("{PROGRAMS} programs ask for something already")));
            }
            let asker = askers.by.entry(name.clone()).or_default();
            if asker.holds.len() >= MOST {
                return Err(fdo::Error::LimitsExceeded(format!("{MOST} inhibitors are held already")));
            }
            asker.holds.push(Hold { cookie, app, flags });
            (cookie, is_new)
        };
        if is_new {
            // It is in the list by now, so its end is not missed.
            let known = DBusProxy::new(bus).await?.get_connection_credentials(BusName::from(name.clone())).await;
            match known.ok().and_then(|known| known.process_id()) {
                Some(pid) => {
                    let program = Program::of_process(pid);
                    if let Some(asker) = self.askers().by.get_mut(&name) {
                        asker.program = program;
                    }
                }
                None => drop(self.askers().by.remove(&name)),
            }
        }
        let server = bus.object_server();
        server.at(path(cookie), held).await?;
        // Its end can have come before the object.
        let is_there =
            self.askers().by.get(&name).is_some_and(|asker| asker.holds.iter().any(|hold| hold.cookie == cookie));
        if !is_there {
            remove(server, &path(cookie)).await;
        }
        wake(&self.changed);
        Ok(cookie)
    }

    /// Nothing happens for a number that is not the caller's own.
    async fn drop_one(&self, server: &ObjectServer, header: &Header<'_>, cookie: u32) -> fdo::Result<()> {
        let name = sender(header)?;
        let was_there = {
            let mut askers = self.askers();
            let Some(asker) = askers.by.get_mut(&name) else { return Ok(()) };
            let before = asker.holds.len();
            asker.holds.retain(|hold| hold.cookie != cookie);
            let was_there = asker.holds.len() < before;
            if asker.holds.is_empty() {
                askers.by.remove(&name);
            }
            was_there
        };
        if was_there {
            wake(&self.changed);
            remove(server, &path(cookie)).await;
        }
        Ok(())
    }

    fn all(&self) -> Vec<Asked> {
        let ask = |asker: &Asker| {
            let has = |flag| asker.holds.iter().any(|hold| hold.flags & flag != 0);
            let apps = asker.holds.iter().map(|hold| hold.app.clone()).collect();
            Asked { displays: has(IDLE), machine: has(SUSPEND), program: asker.program.clone(), apps }
        };
        self.askers().by.values().map(ask).collect()
    }
}

async fn remove(server: &ObjectServer, path: &str) {
    if let Err(error) = server.remove::<Inhibitor, _>(path).await {
        tracing::warn!("an inhibitor stays on the bus: {error}");
    }
}

pub fn sender(header: &Header<'_>) -> fdo::Result<UniqueName<'static>> {
    header.sender().map(|name| name.to_owned()).ok_or_else(|| fdo::Error::Failed("nobody has sent this".into()))
}

struct ScreenSaver(Arc<List>);

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    async fn inhibit(
        &self,
        application_name: &str,
        reason_for_inhibit: &str,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        tracing::debug!(application_name, reason_for_inhibit, "the displays are to stay on");
        self.0.add(bus, &header, Inhibitor::new(application_name, reason_for_inhibit, IDLE)).await
    }

    #[zbus(name = "UnInhibit")]
    async fn uninhibit(
        &self,
        cookie: u32,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.0.drop_one(server, &header, cookie).await
    }
}

struct SessionManager(Arc<List>);

#[interface(name = "org.gnome.SessionManager")]
impl SessionManager {
    async fn inhibit(
        &self,
        app_id: &str,
        _toplevel_xid: u32,
        reason: &str,
        flags: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        tracing::debug!(app_id, reason, flags, "something is not to happen");
        self.0.add(bus, &header, Inhibitor::new(app_id, reason, flags)).await
    }

    async fn uninhibit(
        &self,
        inhibit_cookie: u32,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.0.drop_one(server, &header, inhibit_cookie).await
    }

    /// Whether anybody holds one of these off.
    fn is_inhibited(&self, flags: u32) -> bool {
        self.0.askers().by.values().flat_map(|asker| &asker.holds).any(|hold| hold.flags & flags != 0)
    }

    fn get_inhibitors(&self) -> Vec<OwnedObjectPath> {
        let askers = self.0.askers();
        let holds = askers.by.values().flat_map(|asker| &asker.holds);
        holds.filter_map(|hold| path(hold.cookie).try_into().ok()).collect()
    }
}

/// The lock, for everybody on the bus. Nobody ends it here.
///
/// GNOME's own service for this name ends at once without GNOME's shell, often before it has the name. dbus-broker then waits
/// for it as long as the bus is there, and so does whoever asks in the user's next session.
pub struct Lock {
    pub facts: Arc<Facts>,
    pub teller: Teller,
}

impl Lock {
    fn since(&self) -> Option<Instant> {
        *self.facts.since.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[interface(name = "org.gnome.ScreenSaver")]
impl Lock {
    fn lock(&self) {
        self.teller.tell(News::Lock(Why::Bus));
    }

    /// As GNOME's, whose own screensaver counts before it locks. Only the user ends the lock, at the lock itself.
    fn set_active(&self, value: bool) {
        if value {
            self.lock();
        }
    }

    fn get_active(&self) -> bool {
        self.since().is_some()
    }

    /// In seconds.
    fn get_active_time(&self) -> u32 {
        self.since().map_or(0, |since| since.elapsed().as_secs().try_into().unwrap_or(u32::MAX))
    }

    #[zbus(signal)]
    async fn active_changed(emitter: &SignalEmitter<'_>, new_value: bool) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn wake_up_screen(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Without a flag that lets others replace this one, or any program could answer for the lock.
pub async fn take(bus: &Connection, name: &str, flags: &[RequestNameFlags]) -> zbus::Result<()> {
    match bus.request_name_with_flags(name, flags.iter().copied().collect()).await {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(()),
        Ok(_) | Err(zbus::Error::NameTaken) => {
            tracing::warn!("another program has {name}, so nobody can ask us by it");
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Whether the lock's name is free, or with the login's process, which has it again when this one ends. The user can have
/// GNOME on another terminal, whose service would let anybody replace it.
async fn is_ours_to_take(names: &DBusProxy<'_>) -> zbus::Result<bool> {
    let owner = async |name: &str| match names.get_name_owner(name.try_into()?).await {
        Ok(owner) => Ok(Some(owner)),
        Err(fdo::Error::NameHasNoOwner(_)) => Ok(None),
        Err(error) => Err(zbus::Error::from(error)),
    };
    Ok(match owner(LOCK_NAME).await? {
        Some(has) => owner("org.dwerg.Login").await? == Some(has),
        None => owner("org.gnome.Shell").await?.is_none(),
    })
}

/// Answers to the names, on a bus that has the [`Lock`] already, until the bus ends, or without an error until the compositor has gone.
pub async fn serve(
    bus: &Connection,
    changed: Async<OwnedFd>,
    facts: &Arc<Facts>,
    teller: &Teller,
    works: impl FnOnce(),
) -> zbus::Result<()> {
    let list = Arc::new(List { askers: Mutex::default(), changed });
    let names = DBusProxy::new(bus).await?;
    // Of the connections that end, which is the only time their unique name has no owner any more.
    let mut ends = names.receive_name_owner_changed_with_args(&[(2, "")]).await?;
    let server = bus.object_server();
    // Programs know it at both.
    server.at("/org/freedesktop/ScreenSaver", ScreenSaver(list.clone())).await?;
    server.at("/ScreenSaver", ScreenSaver(list.clone())).await?;
    server.at(MANAGER, SessionManager(list.clone())).await?;
    let alone = RequestNameFlags::DoNotQueue;
    if is_ours_to_take(&names).await? {
        take(bus, LOCK_NAME, &[alone, RequestNameFlags::ReplaceExisting]).await?;
    } else {
        tracing::warn!("another desktop has {LOCK_NAME}, so programs ask that one for the lock");
    }
    for name in ["org.freedesktop.ScreenSaver", "org.gnome.SessionManager"] {
        take(bus, name, &[alone]).await?;
    }
    works();
    let leaves = async {
        while let Some(end) = ends.next().await {
            let BusName::Unique(name) = end.args()?.name().to_owned() else { continue };
            let gone = list.askers().by.remove(&name);
            if let Some(gone) = gone {
                wake(&list.changed);
                for hold in gone.holds {
                    remove(server, &path(hold.cookie)).await;
                }
            }
        }
        Err(zbus::Error::InputOutput(Arc::new(std::io::ErrorKind::BrokenPipe.into())))
    };
    let tells = async {
        let mut told = Vec::new();
        loop {
            woken(&list.changed).await?;
            let all = list.all();
            if all != told {
                if !teller.tell(News::Asked(all.clone())) {
                    return Ok(());
                }
                told = all;
            }
            Timer::after(REST).await;
        }
    };
    let lock = server.interface::<_, Lock>(LOCK).await?;
    let locks = async {
        let mut told = lock.get().await.get_active();
        loop {
            woken(&facts.lock_changed).await?;
            let active = lock.get().await.get_active();
            if std::mem::replace(&mut told, active) != active {
                Lock::active_changed(lock.signal_emitter(), active).await?;
            }
        }
    };
    let wakes = async {
        loop {
            woken(&facts.lit).await?;
            Lock::wake_up_screen(lock.signal_emitter()).await?;
        }
    };
    first(first(leaves, tells), first(locks, wakes)).await
}

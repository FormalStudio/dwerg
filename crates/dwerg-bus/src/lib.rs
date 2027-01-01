//! The compositor's end of D-Bus, on one thread of its own: logind, which asks for the lock and hears of it, and has the
//! machine sleep, the names by which programs ask that nothing goes to sleep, and what the user has to know of the
//! compositor, as a notification. Must never hold up the compositor, and knows nothing of Wayland or a display: only
//! facts pass between the two ([`dwerg_comp::bus`]).
//!
//! A bus that is not there, does not answer or goes away costs nothing but what it would have asked for. It is looked for
//! again after a while.
#![warn(missing_docs)]

mod a11y;
mod housekeeping;
mod logind;
mod names;
mod notice;
mod words;

use std::{
    cell::{Cell, RefCell},
    future::{Future, pending, poll_fn},
    io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};

use async_io::{Async, Timer};
use dwerg_comp::{
    a11y::keys::KeyEvent,
    bus::{Bus, End, Needs, News, Sleep, Teller},
};
use rustix::{
    event::{EventfdFlags, eventfd},
    fd::OwnedFd,
};
use zbus::{Connection, connection::Builder, names::UniqueName, proxy::MethodFlags};

/// How long to wait for a bus that is not there, at first and at most.
const AGAIN: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(60)];

const PORTAL: &str = "org.freedesktop.impl.portal.desktop.dwerg";
/// How long the portal may take to tell the apps of the end.
const PORTAL_ANSWERS: Duration = Duration::from_millis(500);

/// Where the buses are, and which session this is.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// The address of the system bus, or none for the machine's own.
    pub system: Option<String>,
    /// The address of the user's own bus, or none for the one that `DBUS_SESSION_BUS_ADDRESS` has.
    pub user: Option<String>,
    /// logind's name of the session, which `XDG_SESSION_ID` has. The process cannot be asked for it: it runs under the
    /// user's manager, which is in no session.
    pub session: Option<String>,
}

/// What the compositor said last.
struct Facts {
    locked: AtomicBool,
    /// The screensaver is on.
    saver: AtomicBool,
    /// Since when it is locked or the screensaver is on, for the programs of the session. They hear of each change.
    since: Mutex<Option<Instant>>,
    lock_changed: Async<OwnedFd>,
    /// Somebody woke the displays at the lock.
    lit: Async<OwnedFd>,
    /// logind has the machine sleep when the lid is closed.
    lid_is_loginds: AtomicBool,
    /// How often the machine was about to sleep, over all connections.
    nights: AtomicU64,
    /// The one of them that nothing of the session is seen in, so that the machine need not wait any longer.
    may_sleep: AtomicU64,
    /// The one of them that the compositor wants to know of whether it still comes.
    asked: AtomicU64,
    /// Wakes the thread.
    changed: Async<OwnedFd>,
    /// The compositor has asked.
    asks: Async<OwnedFd>,
    /// The machine is to sleep.
    suspend: Async<OwnedFd>,
    sleep: Mutex<Sleep>,
    /// It is to be turned off.
    power_off: Async<OwnedFd>,
    shut_down: Async<OwnedFd>,
    restart: AtomicBool,
    log_out: Async<OwnedFd>,
    /// As often as it is written to, the input method did not answer.
    method_hangs: Async<OwnedFd>,
    restart_refused: Async<OwnedFd>,
    power_off_refused: Async<OwnedFd>,
    /// The keys that a screen reader has not heard of yet.
    keys: Mutex<Vec<KeyEvent>>,
    key: Async<OwnedFd>,
    /// Who has asked for keys.
    readers: Mutex<Vec<UniqueName<'static>>>,
    /// All apps with a window, and what they need.
    apps: Mutex<Vec<Needs>>,
    apps_changed: Async<OwnedFd>,
}

impl Facts {
    fn apps(&self) -> MutexGuard<'_, Vec<Needs>> {
        self.apps.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Told(Arc<Facts>);

impl Told {
    fn active_changed(&self) {
        let is_active = [&self.0.locked, &self.0.saver].iter().any(|one| one.load(Ordering::Acquire));
        let mut since = self.0.since.lock().unwrap_or_else(PoisonError::into_inner);
        *since = is_active.then(|| since.unwrap_or_else(Instant::now));
        drop(since);
        wake(&self.0.lock_changed);
    }
}

impl Bus for Told {
    fn locked(&mut self, locked: bool) {
        self.0.locked.store(locked, Ordering::Release);
        wake(&self.0.changed);
        self.active_changed();
    }

    fn screensaver(&mut self, is_on: bool) {
        self.0.saver.store(is_on, Ordering::Release);
        self.active_changed();
    }

    fn may_sleep(&mut self, night: u64) {
        self.0.may_sleep.store(night, Ordering::Release);
        wake(&self.0.changed);
    }

    fn lid_is_yours(&mut self, yours: bool) {
        self.0.lid_is_loginds.store(yours, Ordering::Release);
        wake(&self.0.changed);
    }

    fn is_asleep(&mut self, night: u64) {
        self.0.asked.store(night, Ordering::Release);
        wake(&self.0.asks);
    }

    fn suspend(&mut self, how: Sleep) {
        *self.0.sleep.lock().unwrap_or_else(PoisonError::into_inner) = how;
        wake(&self.0.suspend);
    }

    fn power_off(&mut self) {
        wake(&self.0.power_off);
    }

    fn end_session(&mut self, how: End) {
        match how {
            End::LogOut => wake(&self.0.log_out),
            End::Restart | End::PowerOff => {
                self.0.restart.store(how == End::Restart, Ordering::Release);
                wake(&self.0.shut_down);
            }
            _ => {}
        }
    }

    fn lit_at_lock(&mut self) {
        wake(&self.0.lit);
    }

    fn input_method_hangs(&mut self) {
        wake(&self.0.method_hangs);
    }

    fn apps_need(&mut self, apps: Vec<Needs>) {
        *self.0.apps() = apps;
        wake(&self.0.apps_changed);
    }

    fn key(&mut self, event: KeyEvent) {
        self.0.key(event);
    }
}

fn wake(event: &Async<OwnedFd>) {
    // It is only refused when 2^64 of them were not looked at, and then the thread is woken already.
    rustix::io::write(event, &1u64.to_ne_bytes()).ok();
}

/// Returns when something was woken with this since the last time.
async fn woken(event: &Async<OwnedFd>) -> io::Result<()> {
    event.read_with(|event| Ok(rustix::io::read(event, &mut [0; 8]).map(drop)?)).await
}

fn event() -> io::Result<Async<OwnedFd>> {
    Async::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?)
}

/// Forgets what was woken with this. The user wanted it of the machine then, and it would come out of nowhere later.
fn forget(event: &Async<OwnedFd>) {
    rustix::io::read(event, &mut [0; 8]).ok();
}

/// Starts the thread. What it hears goes to `teller`.
pub fn start(places: Places, teller: Teller) -> io::Result<Box<dyn Bus>> {
    let (locked, lid_is_loginds, nights, may_sleep, asked) = Default::default();
    let [changed, asks, suspend, power_off, method_hangs] = [event()?, event()?, event()?, event()?, event()?];
    let facts = Facts {
        saver: AtomicBool::new(false),
        since: Mutex::default(),
        lock_changed: event()?,
        lit: event()?,
        shut_down: event()?,
        restart: AtomicBool::new(false),
        log_out: event()?,
        locked,
        lid_is_loginds,
        nights,
        may_sleep,
        asked,
        changed,
        asks,
        suspend,
        sleep: Mutex::default(),
        power_off,
        method_hangs,
        restart_refused: event()?,
        power_off_refused: event()?,
        keys: Mutex::default(),
        key: event()?,
        readers: Mutex::default(),
        apps: Mutex::default(),
        apps_changed: event()?,
    };
    let facts = Arc::new(facts);
    let told = Told(facts.clone());
    thread::Builder::new().name("bus".into()).spawn(move || async_io::block_on(serve(&places, &facts, &teller)))?;
    Ok(Box::new(told))
}

/// Stays with both buses for as long as the compositor is there.
async fn serve(places: &Places, facts: &Arc<Facts>, teller: &Teller) {
    let user = || places.user.as_deref().map_or_else(Builder::session, Builder::address);
    let system = || places.system.as_deref().map_or_else(Builder::system, Builder::address);
    let machine = async {
        let Some(session) = &places.session else {
            tracing::warn!("there is no XDG_SESSION_ID, so logind cannot ask for the lock and hears nothing of it");
            return pending().await;
        };
        stay("logind", system, async |bus, wait| {
            let ended = logind::serve(bus, session, facts, teller, || wait.set(AGAIN[0])).await;
            if ended.is_err() {
                // Nobody else will say so.
                teller.tell(News::Woke);
                teller.tell(News::IdleHeld(false));
            }
            ended
        })
        .await;
    };
    // A call that comes right behind a name is lost for ever unless something was served before the connection was there.
    let lock = || user()?.serve_at(names::LOCK, names::Lock { facts: facts.clone(), teller: teller.clone() });
    // The portal takes it from nobody but who has our names.
    let named = RefCell::new(None);
    let names = stay("the session's bus", lock, async |bus, wait| {
        named.replace(Some(bus.clone()));
        let names = names::serve(bus, event()?, facts, teller, || wait.set(AGAIN[0]));
        let others = first(a11y::serve(bus, facts, teller), housekeeping::serve(bus, facts));
        let ended = first(names, others).await;
        named.take();
        if ended.is_err() {
            facts.readers_leave(None, teller);
            // Whoever asked for something is not heard of any more.
            teller.tell(News::Asked(Vec::new()));
        }
        ended
    });
    let tells = |what| {
        let bus = named.borrow().clone();
        async move { tell_apps(bus, what).await }
    };
    let leaving = async {
        let off = || async { woken(&facts.shut_down).await.map(|()| true) };
        let logout = || async { woken(&facts.log_out).await.map(|()| false) };
        while let Ok(off) = first(off(), logout()).await {
            if off {
                let restart = facts.restart.load(Ordering::Acquire);
                tells("Ends").await;
                let request = async {
                    let bus = connect(system()).await?;
                    beside(&bus, logind::shut_down(&bus, restart)).await
                };
                if let Err(error) = request.await {
                    tracing::warn!("the machine stays on: {error}");
                    tells("Stays").await;
                    teller.tell(News::EndRefused);
                    wake(if restart { &facts.restart_refused } else { &facts.power_off_refused });
                }
            } else {
                tells("Ends").await;
                if let Err(error) = log_out(user()).await {
                    tracing::warn!("the session manager could not be told to stop: {error}");
                }
            }
        }
        pending().await
    };
    first(first(leaving, notice::serve(user, facts)), first(machine, names)).await;
}

/// Has the portal tell the apps that follow the session that it ends, or stays after all. Without a portal none does, and one
/// that hangs holds up nothing.
async fn tell_apps(bus: Option<Connection>, what: &str) {
    let tells = async {
        let bus = bus.ok_or_else(|| zbus::Error::Failure("the session's bus is not there".into()))?;
        let portal =
            zbus::Proxy::new(&bus, PORTAL, "/org/freedesktop/portal/desktop", "org.dwerg.Portal.SessionEnd").await?;
        portal.call_with_flags::<_, _, ()>(what, MethodFlags::NoAutoStart.into(), &()).await.map(drop)
    };
    let late = async {
        Timer::after(PORTAL_ANSWERS).await;
        Err(zbus::Error::InputOutput(Arc::new(io::ErrorKind::TimedOut.into())))
    };
    if let Err(error) = first(tells, late).await {
        tracing::debug!("no app hears from the portal what becomes of the session: {error}");
    }
}

/// The apps still have their display until systemd sends SIGTERM to the compositor itself.
async fn log_out(place: zbus::Result<Builder<'_>>) -> zbus::Result<()> {
    let bus = connect(place).await?;
    beside(&bus, async {
        let manager = zbus::Proxy::new(
            &bus,
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
        )
        .await?;
        // systemd looks up the caller on the bus before it accepts the job.
        let unit = ("graphical-session.target", "replace");
        let _: zbus::zvariant::OwnedObjectPath = manager.call("StopUnit", &unit).await?;
        Ok(())
    })
    .await
}

/// Does something with a bus, and looks for it again after a while when it is not there or ends. Until that ends without
/// an error. What it does says when the bus works.
async fn stay<'a>(
    what: &str,
    place: impl Fn() -> zbus::Result<Builder<'a>>,
    work: impl AsyncFn(&Connection, &Cell<Duration>) -> zbus::Result<()>,
) {
    let wait = Cell::new(AGAIN[0]);
    loop {
        let done = async {
            let bus = connect(place()).await?;
            beside(&bus, work(&bus, &wait)).await
        };
        match done.await {
            Ok(()) => return,
            Err(error) => tracing::warn!("{what}: {error}"),
        }
        Timer::after(wait.get()).await;
        wait.set(AGAIN[1].min(wait.get() * 2));
    }
}

async fn connect(bus: zbus::Result<Builder<'_>>) -> zbus::Result<Connection> {
    // Its own executor would be one more thread.
    bus?.internal_executor(false).build().await
}

/// Does something with a connection while it reads and writes.
async fn beside<T>(bus: &Connection, work: impl Future<Output = T>) -> T {
    let reads = async {
        loop {
            bus.executor().tick().await;
        }
    };
    first(reads, work).await
}

/// Runs both until the second is done, or the first.
async fn first<T>(a: impl Future<Output = T>, b: impl Future<Output = T>) -> T {
    // `pin!` would keep a second place for each. These are inside each other, so that doubles with every one, up to more
    // than a thread has.
    let (mut a, mut b) = (Box::pin(a), Box::pin(b));
    poll_fn(|context| match a.as_mut().poll(context) {
        Poll::Pending => b.as_mut().poll(context),
        ready => ready,
    })
    .await
}

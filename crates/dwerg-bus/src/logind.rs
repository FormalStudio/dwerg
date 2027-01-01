//! logind: what asks for the lock comes as a signal of the session, everybody can read there whether it is locked, and the
//! machine sleeps only once we have said that nothing of the session is on a display.

use std::{
    cell::Cell,
    future::{pending, poll_fn},
    pin::Pin,
    sync::{Arc, PoisonError, atomic::Ordering},
    time::Duration,
};

use async_io::Timer;
use dwerg_comp::{
    bus::{News, Sleep, Teller},
    lock::Why,
};
use zbus::{
    Connection,
    export::{futures_core::Stream, ordered_stream::OrderedStreamExt},
    fdo::DBusProxy,
    proxy,
    zvariant::{OwnedFd, OwnedObjectPath},
};

use crate::{AGAIN, Facts, first, forget, names::REST, woken};

const LOGIND: &str = "org.freedesktop.login1";

/// How long an inhibitor of ours goes unseen that comes or goes while another user has one. logind says only when the first
/// comes and the last goes.
const LOOKS: Duration = Duration::from_secs(10);

/// What for, who, why, how, and the user and the process that have it.
type Inhibitor = (String, String, String, String, u32, u32);

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
trait Manager {
    fn get_session(&self, id: &str) -> zbus::Result<OwnedObjectPath>;

    /// It holds for as long as somebody has the file.
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;

    fn suspend(&self, interactive: bool) -> zbus::Result<()>;

    fn hibernate(&self, interactive: bool) -> zbus::Result<()>;

    fn suspend_then_hibernate(&self, interactive: bool) -> zbus::Result<()>;

    fn can_hibernate(&self) -> zbus::Result<String>;

    fn can_suspend_then_hibernate(&self) -> zbus::Result<String>;

    fn power_off(&self, interactive: bool) -> zbus::Result<()>;

    fn reboot(&self, interactive: bool) -> zbus::Result<()>;

    /// Whether it is between the two signals of [`Self::prepare_for_sleep`].
    #[zbus(property(emits_changed_signal = "false"))]
    fn preparing_for_sleep(&self) -> zbus::Result<bool>;

    /// What the inhibitors of all users hold off for as long as somebody has them, with colons between: `sleep:idle`.
    #[zbus(property)]
    fn block_inhibited(&self) -> zbus::Result<String>;

    fn list_inhibitors(&self) -> zbus::Result<Vec<Inhibitor>>;

    /// True before the machine sleeps, and false when it is awake again or did not sleep after all.
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// It has an `Unlock` too, which is not listened to: only who proves at the lock that it is them comes back in.
#[proxy(interface = "org.freedesktop.login1.Session", default_service = "org.freedesktop.login1", gen_blocking = false)]
trait Session {
    #[zbus(signal)]
    fn lock(&self) -> zbus::Result<()>;

    fn set_locked_hint(&self, locked: bool) -> zbus::Result<()>;
}

/// A request from the shell is answered even when the regular connection to logind is down.
pub async fn shut_down(bus: &Connection, restart: bool) -> zbus::Result<()> {
    let manager = ManagerProxy::new(bus).await?;
    if restart { manager.reboot(false).await } else { manager.power_off(false).await }
}

/// Has the machine sleep. Where it can not hibernate, or has no room on a disk for it now, it only sleeps.
async fn sleep(manager: &ManagerProxy<'_>, how: Sleep) -> zbus::Result<()> {
    let can = match how {
        Sleep::Suspend => return manager.suspend(false).await,
        Sleep::ThenHibernate => manager.can_suspend_then_hibernate().await,
        Sleep::Hibernate => manager.can_hibernate().await,
    };
    match (can.as_deref(), how) {
        (Ok("yes"), Sleep::Hibernate) => manager.hibernate(false).await,
        (Ok("yes"), _) => manager.suspend_then_hibernate(false).await,
        _ => {
            tracing::info!("the machine can not hibernate, so it only sleeps: {can:?}");
            manager.suspend(false).await
        }
    }
}

/// Takes one of logind's inhibitors. Without it the machine does what it would have done without us.
async fn inhibit(manager: &ManagerProxy<'_>, what: &str, why: &str, mode: &str) -> Option<OwnedFd> {
    let taken = manager.inhibit(what, "Dwerg", why, mode).await;
    taken.inspect_err(|error| tracing::warn!("logind gives no inhibitor for {what}: {error}")).ok()
}

fn gone() -> zbus::Error {
    zbus::Error::InputOutput(Arc::new(std::io::ErrorKind::BrokenPipe.into()))
}

/// Passes on whether this user or root has an inhibitor against `idle`, over every logind that there is. Ends like [`serve`].
async fn hears_of_idle(bus: &Connection, teller: &Teller) -> zbus::Result<()> {
    let names = DBusProxy::new(bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, LOGIND)]).await?;
    let mut is_there = names.name_has_owner(LOGIND.try_into()?).await?;
    let told = Cell::new(false);
    let tell = |held| told.replace(held) == held || teller.tell(News::IdleHeld(held));
    loop {
        let owner = async { owners.next().await.map(Some).ok_or_else(gone) };
        let hears = async {
            if !is_there {
                return if tell(false) { pending().await } else { Ok(None) };
            }
            let mut wait = AGAIN[0];
            while let Err(error) = hears_of_idle_from_one(bus, tell).await {
                if wait == AGAIN[0] {
                    tracing::warn!("logind does not say what its inhibitors hold off: {error}");
                }
                if !tell(false) {
                    return Ok(None);
                }
                Timer::after(wait).await;
                wait = AGAIN[1].min(wait * 2);
            }
            Ok(None)
        };
        let Some(change) = first(owner, hears).await? else { return Ok(()) };
        is_there = change.args()?.new_owner().is_some();
    }
}

/// The same for the logind that is there now, until it does not answer. A proxy keeps what it heard from one that has been
/// replaced, and hears nothing more once its first read has failed, so each time takes a new one.
async fn hears_of_idle_from_one(bus: &Connection, tell: impl Fn(bool) -> bool) -> zbus::Result<()> {
    let manager = ManagerProxy::new(bus).await?;
    let mut changes = manager.receive_block_inhibited_changed().await;
    let is_idle = |what: &str| what.split(':').any(|what| what == "idle");
    loop {
        let (mut ours, mut others) = (false, false);
        if is_idle(&manager.block_inhibited().await?) {
            let trusted = [0, rustix::process::geteuid().as_raw()];
            for (what, _, _, how, user, _) in manager.list_inhibitors().await? {
                if how == "block" && is_idle(&what) {
                    // Another user's would keep this session from being locked.
                    *if trusted.contains(&user) { &mut ours } else { &mut others } = true;
                }
            }
        }
        if !tell(ours) {
            return Ok(());
        }
        Timer::after(REST).await;
        let changes = async { poll_fn(|cx| Pin::new(&mut changes).poll_next(cx)).await.map(drop).ok_or_else(gone) };
        let looks = async {
            if !others {
                return pending().await;
            }
            Timer::after(LOOKS).await;
            Ok(())
        };
        first(changes, looks).await?;
    }
}

/// Passes on what the session `id` is asked and that the machine sleeps, and says there what the compositor has to say. Ends
/// when the bus does, or without an error when the compositor has gone.
pub async fn serve(
    bus: &Connection,
    id: &str,
    facts: &Facts,
    teller: &Teller,
    mut works: impl FnMut(),
) -> zbus::Result<()> {
    let manager = ManagerProxy::new(bus).await?;
    let session = SessionProxy::builder(bus).path(manager.get_session(id).await?)?.build().await?;
    let mut asked = session.receive_lock().await?;
    let mut sleeps = manager.receive_prepare_for_sleep().await?;
    works();
    forget(&facts.suspend);
    forget(&facts.power_off);
    let delay = || inhibit(&manager, "sleep", "the lock has to be seen first", "delay");
    let ours = |what| inhibit(&manager, what, "the desktop's settings say what it does", "block");
    let _button = ours("handle-power-key").await;
    let holds = Cell::new(delay().await);
    // The sleep that is about to begin, while there is one.
    let night = Cell::new(None);
    let locks = async {
        while asked.next().await.is_some() {
            tracing::info!("logind asks for the lock");
            if !teller.tell(News::Lock(Why::Logind)) {
                return Ok(());
            }
        }
        Err(gone())
    };
    let nights = async {
        while let Some(signal) = sleeps.next().await {
            let starts = signal.args()?.start;
            tracing::info!(starts, "logind says that the machine sleeps");
            night.set(starts.then(|| facts.nights.fetch_add(1, Ordering::Relaxed) + 1));
            if !teller.tell(night.get().map_or(News::Woke, News::Sleeps)) {
                return Ok(());
            }
            if !starts {
                // After the user has the keyboard again, since logind may take its time.
                holds.set(delay().await);
            }
        }
        Err(gone())
    };
    let tells = async {
        // One that ran in this session before, and ended while it was locked, may have left it so.
        let mut told = None;
        let mut lid = None;
        loop {
            // logind looks at a closed lid at once when the inhibitor goes.
            if facts.lid_is_loginds.load(Ordering::Acquire) {
                lid = None;
            } else if lid.is_none() {
                lid = ours("handle-lid-switch").await;
            }
            if night.get() == Some(facts.may_sleep.load(Ordering::Acquire)) {
                holds.set(None);
            }
            let locked = facts.locked.load(Ordering::Acquire);
            if told != Some(locked) {
                // It is only a hint, and a lock that is asked for is heard all the same.
                if let Err(error) = session.set_locked_hint(locked).await {
                    tracing::warn!("logind does not take whether the session is locked: {error}");
                }
                told = Some(locked);
            }
            woken(&facts.changed).await?;
        }
    };
    let tells_of_sleep = async {
        loop {
            woken(&facts.asks).await?;
            let asked = facts.asked.load(Ordering::Acquire);
            match manager.preparing_for_sleep().await {
                // What was so before a signal that was heard meanwhile is so no more.
                _ if night.get() != Some(asked) => {}
                Ok(still) => {
                    if !teller.tell(if still { News::Sleeps(asked) } else { News::Woke }) {
                        return Ok(());
                    }
                }
                Err(error) => tracing::warn!("logind does not say whether the machine sleeps: {error}"),
            }
        }
    };
    // The answer can come after the sleep. Until then others wait to be told something, and whoever has just woken the machine
    // does not want another one.
    let sends_to_sleep = async {
        loop {
            woken(&facts.suspend).await?;
            let how = *facts.sleep.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(error) = sleep(&manager, how).await {
                tracing::warn!("the machine does not sleep: {error}");
            }
            forget(&facts.suspend);
        }
    };
    let turns_off = async {
        loop {
            woken(&facts.power_off).await?;
            if let Err(error) = manager.power_off(false).await {
                tracing::warn!("the machine is not turned off: {error}");
            }
        }
    };
    let hears = first(first(locks, hears_of_idle(bus, teller)), first(nights, tells_of_sleep));
    first(hears, first(tells, first(sends_to_sleep, turns_off))).await
}

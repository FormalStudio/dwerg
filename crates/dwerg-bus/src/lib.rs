//! The compositor's end of D-Bus, on one thread of its own: logind, which asks for the lock and hears of it, and what the
//! user has to know of the compositor, as a notification. Must never hold up the compositor, and knows nothing of Wayland or a display: only facts pass between the two ([`dwerg_comp::bus`]).
//!
//! A bus that is not there, does not answer or goes away costs nothing but what it would have asked for. It is looked for
//! again after a while.
#![warn(missing_docs)]

mod logind;
mod notice;

use std::{
    future::{self, Future, poll_fn},
    io,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    thread,
    time::Duration,
};

use async_io::{Async, Timer};
use dwerg_comp::bus::{Bus, Teller};
use rustix::{
    event::{EventfdFlags, eventfd},
    fd::OwnedFd,
};
use zbus::{Connection, connection::Builder};

/// How long to wait for a bus that is not there, at first and at most.
const AGAIN: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(60)];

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
    /// Wakes what listens for that.
    changed: Async<OwnedFd>,
    /// As often as it is written to, the input method did not answer.
    method_hangs: Async<OwnedFd>,
}

struct Told(Arc<Facts>);

impl Bus for Told {
    fn locked(&mut self, locked: bool) {
        self.0.locked.store(locked, Ordering::Release);
        wake(&self.0.changed);
    }

    fn input_method_hangs(&mut self) {
        wake(&self.0.method_hangs);
    }
}

fn wake(event: &Async<OwnedFd>) {
    // It is only refused when 2^64 of them were not looked at, and then the thread is woken already.
    rustix::io::write(event, &1u64.to_ne_bytes()).ok();
}

/// Returns when it was woken since the last time.
async fn woken(event: &Async<OwnedFd>) -> io::Result<()> {
    event.read_with(|event| Ok(rustix::io::read(event, &mut [0; 8]).map(drop)?)).await
}

/// Starts the thread. What it hears goes to `teller`.
pub fn start(places: Places, teller: Teller) -> io::Result<Box<dyn Bus>> {
    let event = || Async::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
    let facts = Arc::new(Facts { locked: AtomicBool::new(false), changed: event()?, method_hangs: event()? });
    let told = Told(facts.clone());
    thread::Builder::new().name("bus".into()).spawn(move || async_io::block_on(serve(&places, &facts, &teller)))?;
    Ok(Box::new(told))
}

/// Stays with the buses for as long as the compositor is there.
async fn serve(places: &Places, facts: &Facts, teller: &Teller) {
    first(notice::serve(places.user.as_deref(), facts), stay_with_logind(places, facts, teller)).await;
}

async fn stay_with_logind(places: &Places, facts: &Facts, teller: &Teller) {
    let Some(session) = &places.session else {
        tracing::warn!("there is no XDG_SESSION_ID, so logind cannot ask for the lock and hears nothing of it");
        return future::pending().await;
    };
    let [mut wait, most] = AGAIN;
    loop {
        match connect(places.system.as_deref().map_or_else(Builder::system, Builder::address)).await {
            Ok(bus) => {
                let ended = beside(&bus, logind::serve(&bus, session, facts, teller, || wait = AGAIN[0])).await;
                match ended {
                    Ok(()) => return,
                    Err(error) => tracing::warn!("logind: {error}"),
                }
            }
            Err(error) => tracing::warn!("no system bus: {error}"),
        }
        Timer::after(wait).await;
        wait = most.min(wait * 2);
    }
}

async fn connect(bus: zbus::Result<Builder<'_>>) -> zbus::Result<Connection> {
    // Its own would be one more thread.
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
    let (mut a, mut b) = (pin!(a), pin!(b));
    poll_fn(|context| match a.as_mut().poll(context) {
        Poll::Pending => b.as_mut().poll(context),
        ready => ready,
    })
    .await
}

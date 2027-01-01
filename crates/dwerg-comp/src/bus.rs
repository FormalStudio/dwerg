//! What the compositor and the buses of the machine tell each other. The compositor knows no D-Bus: whoever does runs on a
//! thread of its own, passes on facts, and is never waited for. Without one everything works but what only a bus can ask for.

use std::io;

pub use dwerg_protocol::server::dwerg_desktop_v1::End;
use smithay::reexports::calloop::channel::{self, SyncSender};

use crate::{
    Error, State,
    a11y::keys::{KeyEvent, Wants},
    idle::Asked,
    lock::Why,
};

/// How many facts wait at most. More of them hold up the thread that brings them and nothing else.
const WAIT: usize = 16;

/// Something a bus has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// The session has to be locked.
    Lock(Why),
    /// The machine is about to sleep, and waits for [`Bus::may_sleep`] with this number for a few seconds. Also the answer to
    /// [`Bus::is_asleep`] while that is so.
    Sleeps(u64),
    /// It is awake again, or did not sleep after all. Also when there is nobody any more who could say so.
    Woke,
    /// These are all the programs that ask for something on the buses now.
    Asked(Vec<Asked>),
    /// Somebody, of any user, has an inhibitor of logind's against `idle`, or nobody has one any more.
    IdleHeld(bool),
    /// logind refused to end the session.
    EndRefused,
    /// A screen reader, by its name on the bus, wants this of the keys.
    Keys(String, Wants),
}

/// Brings [`News`] to the compositor, from any thread.
#[derive(Clone, Debug)]
pub struct Teller(SyncSender<News>);

impl Teller {
    /// Waits while there is no room. False when the compositor has gone.
    pub fn tell(&self, news: News) -> bool {
        self.0.send(news).is_ok()
    }
}

/// How the machine is to sleep. What it can not do is a plain [`Self::Suspend`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sleep {
    /// With its memory on.
    #[default]
    Suspend,
    /// The same, and it hibernates after a while.
    ThenHibernate,
    /// With its memory on the disk, and off.
    Hibernate,
}

/// What an app needs of the processor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needs {
    /// The systemd unit it runs in.
    pub unit: String,
    /// Something of it is seen, or it holds the displays or the machine. One that is not in the list has no window.
    pub every_core: bool,
    /// Whether it is taken for a game, or starts them.
    pub game: bool,
}

/// Takes what the compositor has to say. Each method returns at once, whatever the bus does.
pub trait Bus {
    /// Every display shows the lock, or the session is there again.
    fn locked(&mut self, locked: bool);

    /// The screensaver is all there is on every display that is on, or it is over.
    fn screensaver(&mut self, _is_on: bool) {}

    /// Nothing of the session is seen any more, so the machine may sleep. The answer to the [`News::Sleeps`] of that number,
    /// and to no other: one that comes late must not have the next sleep begin before the lock is seen.
    fn may_sleep(&mut self, night: u64);

    /// Whether the machine is to sleep whenever its lid is closed. Until this is said nothing comes of that but what the
    /// compositor does.
    fn lid_is_yours(&mut self, yours: bool);

    /// Whether the machine is still about to begin the sleep of this number. [`News::Sleeps`] or [`News::Woke`] is the answer,
    /// if there is one.
    fn is_asleep(&mut self, night: u64);

    /// The machine is to sleep.
    fn suspend(&mut self, how: Sleep);

    /// The machine is to be turned off.
    fn power_off(&mut self);

    /// The last picture is on every display. Ask the session manager or logind to end the session.
    fn end_session(&mut self, how: End);

    /// Somebody is at the lock, whose displays were dark.
    fn lit_at_lock(&mut self);

    /// The input method does not answer, and typing goes on without it. For the user.
    fn input_method_hangs(&mut self);

    /// These are all the apps with a window or a hold, and what each needs.
    fn apps_need(&mut self, apps: Vec<Needs>);

    /// A key went down or up that a screen reader wants to hear of.
    fn key(&mut self, event: KeyEvent);
}

/// The buses, once there are any.
#[derive(Default)]
pub(crate) struct Buses(Option<Box<dyn Bus>>);

impl State {
    pub(crate) fn connect_bus(&mut self, bus: impl FnOnce(Teller) -> io::Result<Box<dyn Bus>>) -> Result<(), Error> {
        let (teller, news) = channel::sync_channel(WAIT);
        let heard = |event, (): &mut (), state: &mut Self| match event {
            channel::Event::Msg(News::Lock(why)) => state.lock(why),
            channel::Event::Msg(News::Sleeps(night)) => state.goes_to_sleep(night),
            channel::Event::Msg(News::Woke) => state.woke(),
            channel::Event::Msg(News::Asked(asked)) => state.asked_on_bus(asked),
            channel::Event::Msg(News::IdleHeld(held)) => state.held_by_logind(held),
            channel::Event::Msg(News::EndRefused) => state.end_refused(),
            channel::Event::Msg(News::Keys(who, wants)) => state.wants_keys(who, wants),
            channel::Event::Closed => {}
        };
        self.handle.insert_source(news, heard).map_err(|error| Error::Loop(error.to_string()))?;
        self.buses.0 = Some(bus(Teller(teller))?);
        Ok(())
    }

    /// Says something to the buses there are.
    pub(crate) fn tell_bus(&mut self, say: impl FnOnce(&mut dyn Bus)) {
        if let Some(bus) = &mut self.buses.0 {
            say(&mut **bus);
        }
    }
}

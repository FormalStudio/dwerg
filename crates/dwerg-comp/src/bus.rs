//! What the compositor and the buses of the machine tell each other. The compositor knows no D-Bus: whoever does runs on a
//! thread of its own, passes on facts, and is never waited for. Without one everything works but what only a bus can ask for.

use std::io;

use smithay::reexports::calloop::channel::{self, SyncSender};

use crate::{Error, State};

/// How many facts wait at most. More of them hold up the thread that brings them and nothing else.
const WAIT: usize = 16;

/// Something a bus has to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The session has to be locked.
    Lock,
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

/// Takes what the compositor has to say. Each method returns at once, whatever the bus does.
pub trait Bus {
    /// Every display shows the lock, or the session is there again.
    fn locked(&mut self, locked: bool);

    /// The input method does not answer, and typing goes on without it. For the user.
    fn input_method_hangs(&mut self);
}

/// The buses, once there are any.
#[derive(Default)]
pub(crate) struct Buses(Option<Box<dyn Bus>>);

impl State {
    pub(crate) fn connect_bus(&mut self, bus: impl FnOnce(Teller) -> io::Result<Box<dyn Bus>>) -> Result<(), Error> {
        let (teller, news) = channel::sync_channel(WAIT);
        let heard = |event, (): &mut (), state: &mut Self| {
            if let channel::Event::Msg(News::Lock) = event {
                state.lock();
            }
        };
        self.handle.insert_source(news, heard).map_err(|error| Error::Loop(error.to_string()))?;
        self.buses.0 = Some(bus(Teller(teller))?);
        Ok(())
    }

    pub(crate) fn tell_locked(&mut self, locked: bool) {
        if let Some(bus) = &mut self.buses.0 {
            bus.locked(locked);
        }
    }

    pub(crate) fn tell_method_hangs(&mut self) {
        if let Some(bus) = &mut self.buses.0 {
            bus.input_method_hangs();
        }
    }
}

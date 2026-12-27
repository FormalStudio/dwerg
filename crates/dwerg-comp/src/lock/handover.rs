//! The displays go from the login screen to a session and back without a black moment: the curtain ([`dwerg_curtain`]) keeps
//! the last picture of who goes until who comes has one of their own.

use std::{io, path::PathBuf};

use smithay::reexports::calloop::channel::{Event, channel};

use crate::State;

/// What this compositor has to do with the one before it and the one after it.
#[derive(Default)]
pub(super) struct Handover {
    socket: Option<PathBuf>,
    /// It came while something else was seen, and the last picture of that can still be there.
    comes: bool,
    /// The last picture of this one stays.
    stays: bool,
    /// Its displays were never given to it.
    unseen: bool,
}

impl State {
    /// Whoever starts it has left the displays to the one before. Without a word of this one they stay there.
    pub(crate) fn come(&mut self, socket: Option<PathBuf>) -> io::Result<()> {
        self.lock.handover.socket = socket;
        let Some(socket) = self.lock.handover.socket.clone().filter(|_| self.backend.is_away()) else { return Ok(()) };
        self.lock.handover.comes = true;
        let (tell, told) = channel();
        let heard = |event, (): &mut (), state: &mut Self| {
            let Event::Msg(error) = event else { return };
            if state.backend.is_away() {
                tracing::error!(%error, "the displays are not given to this session");
                state.lock.handover.unseen = true;
                state.stop();
            }
        };
        self.handle.insert_source(told, heard).map_err(|error| io::Error::other(error.to_string()))?;
        let first = self.is_login_screen();
        std::thread::Builder::new().name("comes".into()).spawn(move || {
            if let Err(error) = dwerg_curtain::come(&socket, first) {
                drop(tell.send(error));
            }
        })?;
        Ok(())
    }

    /// Lets go of the picture that was there before, once each display has one of this session.
    pub(crate) fn look_for_first_picture(&mut self) {
        let is_there = |output| self.is_off(output) || !self.outputs.is_new(output);
        if !self.lock.handover.comes
            || self.backend.brings_more()
            || !self.outputs.with_coming().into_iter().all(is_there)
        {
            return;
        }
        self.lock.handover.comes = false;
        let Some(socket) = self.lock.handover.socket.clone() else { return };
        let told = std::thread::Builder::new().name("seen".into()).spawn(move || {
            if let Err(error) = dwerg_curtain::tell(&socket, &dwerg_curtain::Order::Seen) {
                tracing::info!(%error, "the picture before the first one goes later");
            }
        });
        if let Err(error) = told {
            tracing::warn!(%error, "the picture before the first one goes later");
        }
    }

    /// Leaves the last picture to whoever comes next. It has been seen, and has nothing but the wallpaper and the clock.
    pub(super) fn leave_picture(&mut self) {
        let Some(socket) = &self.lock.handover.socket else { return };
        match dwerg_curtain::hold(socket, self.backend.cards()) {
            Ok(()) => self.lock.handover.stays = true,
            // Another login screen has none.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "the last picture does not stay"),
        }
    }

    /// Whether the displays are to be left as they are at the end.
    pub(crate) fn picture_stays(&self) -> bool {
        self.lock.handover.stays
    }

    /// Whether it ends because nobody could see it.
    pub(crate) fn was_unseen(&self) -> bool {
        self.lock.handover.unseen
    }
}

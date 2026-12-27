//! The displays go from the login screen to a session and back without a black moment: the curtain ([`dwerg_curtain`]) keeps
//! the last picture of who goes until who comes has one of their own.

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use dwerg_settings::Settings;
use smithay::reexports::calloop::channel::{Event, channel};

use crate::{Error, State, TimerId};

/// How often it looks whether the cards have been asked for their displays.
const SEARCHES: Duration = Duration::from_millis(100);
/// After so many looks a card that somebody else has does not keep the session from its own look any more.
const ENOUGH: u32 = 100;

/// What this compositor has to do with the one before it and the one after it.
#[derive(Default)]
pub(super) struct Handover {
    socket: Option<PathBuf>,
    /// It came while something else was seen, and the last picture of that can still be there.
    comes: bool,
    /// Its first picture has the large clock, as the last one of the login screen had. It goes when the desktop comes.
    clock: bool,
    /// Until its first picture was seen it has the usual wallpaper, as the login screen had for a user who does not show
    /// theirs there.
    usual_paper: bool,
    /// The last picture of this one stays.
    stays: bool,
    /// Why it ends, if nobody could use it.
    failure: Option<Error>,
    /// When it looks again whether all displays have a picture.
    looks: Option<TimerId>,
    looked: u32,
}

/// What the user who logged in last has said of displays, for the login screen: the one before it had them like that, and the
/// next one most likely will.
pub(crate) fn displays_of_last(curtain: Option<&Path>) -> Settings {
    let look = |socket: &Path| {
        let last = dwerg_curtain::known(socket)?.last.and_then(|last| last.login.id);
        last.map(|user| dwerg_curtain::look(socket, user, None)).transpose()
    };
    match curtain.map(look) {
        Some(Ok(Some((look, _)))) => Settings::of_displays(&look.displays),
        Some(Err(error)) => {
            tracing::info!(%error, "the displays are as suits them");
            Settings::default()
        }
        _ => Settings::default(),
    }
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
                state.fails(Error::Unseen);
            }
        };
        self.handle.insert_source(told, heard).map_err(|error| io::Error::other(error.to_string()))?;
        let first = self.is_login_screen();
        if !first {
            self.bring_clock();
        }
        std::thread::Builder::new().name("comes".into()).spawn(move || {
            if let Err(error) = dwerg_curtain::come(&socket, first) {
                drop(tell.send(error));
            }
        })?;
        Ok(())
    }

    /// Has the lock's program draw the clock, and nothing else, on a session that is not locked.
    fn bring_clock(&mut self) {
        if !self.ready.at_login() || !self.lock.process.is_known() {
            return;
        }
        self.lock.handover.usual_paper = !self.shows_at_login();
        self.show_wallpaper();
        self.lock.handover.clock = true;
        if let Err(error) = self.spawn_lock() {
            tracing::warn!(%error, "the clock of the login screen goes at once");
            self.lock.handover.clock = false;
        }
    }

    pub(crate) fn has_usual_paper(&self) -> bool {
        self.lock.handover.usual_paper
    }

    /// Whether the clock of the login screen is still there, or on its way.
    pub(crate) fn brings_clock(&self) -> bool {
        self.lock.handover.clock
    }

    /// Nothing waits for the clock any more.
    pub(crate) fn give_up_clock(&mut self) {
        if std::mem::take(&mut self.lock.handover.clock) {
            self.end_lock_process();
            self.look_at_all_soon();
        }
    }

    /// The desktop has come, with which the clock fades.
    pub(crate) fn clock_goes(&mut self) {
        if std::mem::take(&mut self.lock.handover.clock) {
            self.finish_lock_surfaces();
            self.lock_ends();
        }
    }

    /// Lets go of the picture that was there before, once each display has one of this session.
    pub(crate) fn look_for_first_picture(&mut self) {
        let is_there = |output| self.is_off(output) || !self.outputs.is_new(output);
        if !self.lock.handover.comes || !self.outputs.with_coming().into_iter().all(is_there) {
            return;
        }
        let is_waited_for = self.lock.handover.looked < ENOUGH;
        if is_waited_for && (self.backend.is_searching() || self.backend.brings_more()) {
            // A card without a display tells nobody that it has none.
            if self.lock.handover.looks.is_none() {
                self.lock.handover.looks = Some(self.after(SEARCHES, |state| {
                    state.lock.handover.looks = None;
                    state.lock.handover.looked += 1;
                    state.look_for_first_picture();
                }));
            }
            return;
        }
        self.lock.handover.comes = false;
        if !self.is_ending() {
            self.show_own_paper();
        }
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

    /// Whether there can be somebody to leave a picture to.
    pub(super) fn has_curtain(&self) -> bool {
        self.lock.handover.socket.is_some()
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

    /// Ends it, and whoever has started it hears that it was no use.
    pub(super) fn fails(&mut self, why: Error) {
        self.lock.handover.failure = Some(why);
        self.stop();
    }

    pub(crate) fn failure(&mut self) -> Option<Error> {
        self.lock.handover.failure.take()
    }

    /// Has the last picture be one that the login screen may show too. Says whether that is another one.
    pub(super) fn hide_paper(&mut self) -> bool {
        let hides = self.has_curtain() && !self.shows_at_login();
        self.lock.handover.usual_paper = hides;
        self.show_wallpaper();
        hides
    }

    /// The session goes on.
    pub(super) fn show_own_paper(&mut self) {
        self.lock.handover.usual_paper = false;
        self.show_wallpaper();
    }
}

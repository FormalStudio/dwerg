//! At the end of a session the lock keeps the desktop out of sight while its apps finish.

use std::{collections::BTreeSet, time::Duration};

use dwerg_layout::OutputId;
use dwerg_protocol::server::dwerg_desktop_v1::End;
use dwerg_scene::Time;

use crate::{State, TimerId};

/// No display or clock process may keep the session from ending.
const LAST_FRAME: Duration = Duration::from_millis(600);
/// The same where another wallpaper has to be read and come first.
const OTHER_PAPER: Duration = Duration::from_secs(2);
/// How much longer a display may take that has not shown it when the session is over. Without its picture none can stay.
const LATE: Duration = Duration::from_secs(1);
/// Even when the manager cannot be reached.
const HOLD: Duration = Duration::from_secs(10);

type Then = Box<dyn FnOnce(&mut State)>;

pub(super) struct Ending {
    then: Option<Then>,
    timer: TimerId,
    pub(super) shown: BTreeSet<OutputId>,
    /// The displays that have shown nothing but the wallpaper since it began, with the clock or before that came.
    pub(super) bare: BTreeSet<OutputId>,
    /// Somebody comes after this who takes the displays over.
    followed: bool,
    /// It is over, and a display or the curtain is late.
    is_over: bool,
    /// A refusal must never open a session that was locked or asked to lock meanwhile.
    pub(super) locked: bool,
}

impl State {
    pub(crate) fn is_ending(&self) -> bool {
        self.lock.ending.is_some()
    }

    #[cfg(feature = "test-control")]
    pub(crate) fn holding_session(&self) -> bool {
        self.lock.ending.as_ref().is_some_and(|end| end.then.is_none())
    }

    /// Gives up input now, and acts once the last picture has reached every lit display.
    pub fn leave_session(&mut self, then: impl FnOnce(&mut Self) + 'static) {
        if self.lock.ending.is_some() {
            return;
        }
        let locked = self.is_locked();
        // Whoever stops the login screen starts nothing after it.
        let followed = !self.is_login_screen();
        let hides = followed && self.hide_paper();
        let timer = self.after(if hides { OTHER_PAPER } else { LAST_FRAME }, Self::hold_session);
        let (then, shown) = (Some(Box::new(then) as Then), BTreeSet::new());
        self.lock.ending = Some(Ending { then, timer, shown, bare: BTreeSet::new(), followed, is_over: false, locked });
        // Give the shell the whole exit animation to restore the backlight before its scope stops.
        self.boost_panel(false);
        if locked {
            self.cut_passage();
            self.lock.comes = None;
            self.finish_lock_surfaces();
        } else {
            self.begin_leaving();
        }
        self.start_lock();
        self.restart_frames();
        self.check_last_picture();
    }

    /// The login screen has let somebody in. It shows no prompt any more, and what is there now stays for the session.
    pub(super) fn open_session(&mut self) {
        if self.lock.ending.is_some() {
            return;
        }
        let timer = self.after(LAST_FRAME, Self::hold_session);
        let (then, shown) = (Some(Box::new(Self::finish_session) as Then), BTreeSet::new());
        self.lock.ending =
            Some(Ending { then, timer, shown, bare: BTreeSet::new(), followed: true, is_over: false, locked: true });
        self.restart_frames();
        self.check_last_picture();
    }

    /// Ends the session in the way the shell asked for.
    pub fn end_session(&mut self, how: End) {
        self.keep_session(true);
        self.leave_session(move |state| state.tell_bus(|bus| bus.end_session(how)));
    }

    /// SIGTERM either begins the exit or ends the hold after systemd has stopped the apps.
    pub fn terminate(&mut self) {
        if let Some(ending) = &mut self.lock.ending {
            if ending.then.is_some() {
                ending.then = Some(Box::new(Self::finish_session));
            } else {
                self.finish_session();
            }
        } else {
            self.keep_session(false);
            self.leave_session(Self::finish_session);
        }
    }

    fn finish_session(&mut self) {
        self.notice_curtain();
        if self.may_be_followed() || !self.leaves_picture() {
            return self.finish_now();
        }
        let Some(end) = self.lock.ending.as_mut().filter(|end| !end.is_over) else { return };
        end.is_over = true;
        let before = end.timer;
        let wait = LATE.max(self.withdraw_at_logout());
        let timer = self.after(wait, Self::finish_now);
        if let Some(end) = &mut self.lock.ending {
            end.timer = timer;
        }
        self.cancel(before);
    }

    /// Whether each display has shown a last picture that may stay, and none that is gone has an older one.
    fn is_bare(&self) -> bool {
        let Some(end) = &self.lock.ending else { return false };
        self.outputs.lit().iter().all(|id| self.is_off(*id) || end.bare.contains(id)) && !self.shows_elsewhere()
    }

    /// Whether whoever comes next finds nothing that they may not see.
    fn may_be_followed(&self) -> bool {
        self.is_bare() && self.is_look_private()
    }

    fn leaves_picture(&self) -> bool {
        self.lock.ending.as_ref().is_some_and(|end| end.followed) && self.has_curtain()
    }

    /// The clock may still be opening its display if the wait for it ran out.
    fn finish_now(&mut self) {
        if let Some(end) = &mut self.lock.ending {
            end.is_over = true;
            let timer = end.timer;
            self.cancel(timer);
        }
        self.end_shell();
    }

    pub(crate) fn finish_after_shell(&mut self) {
        self.end_lock_process();
        // Who kept it to themselves only after the logout began has their own wallpaper in it.
        let may_be_seen = self.is_login_screen() || self.shows_at_login() || self.has_usual_paper();
        if may_be_seen && self.is_bare() && self.leaves_picture() {
            self.leave_picture();
        }
        self.stop();
    }

    /// Whether what is drawn now can be the last picture, and if so whether the clock is in it. One queued before the exit,
    /// even one of an earlier lock, cannot count.
    pub(crate) fn last_picture(&self, output: OutputId, at: Time) -> Option<bool> {
        // One that only comes is better than black, unless it is to take the place of the user's.
        let is_hidden = !self.has_usual_paper() || self.paper_is_there(output, at);
        (self.is_ending() && !self.is_leaving() && is_hidden).then(|| self.has_lock_picture(output))
    }

    pub(crate) fn last_picture_seen(&mut self, output: OutputId, is_whole: bool) {
        if let Some(end) = &mut self.lock.ending {
            end.bare.insert(output);
            if is_whole {
                end.shown.insert(output);
            }
            self.check_last_picture();
        }
    }

    pub(crate) fn check_last_picture(&mut self) {
        if self.lock.ending.as_ref().is_some_and(|end| end.is_over) && self.may_be_followed() {
            return self.finish_now();
        }
        let Some(end) = self.lock.ending.as_ref().filter(|end| end.then.is_some()) else { return };
        let lit = self.outputs.lit();
        if lit.iter().all(|id| self.is_off(*id) || end.shown.contains(id)) {
            self.hold_session();
        }
    }

    fn hold_session(&mut self) {
        let Some(end) = &mut self.lock.ending else { return };
        let Some(then) = end.then.take() else { return };
        let timer = end.timer;
        self.cancel(timer);
        let timer = self.after(HOLD, Self::finish_session);
        if let Some(end) = &mut self.lock.ending {
            end.timer = timer;
        }
        then(self);
    }

    /// logind refused the request. The clock alone can never authorize an unlock.
    pub(crate) fn end_refused(&mut self) {
        // Once it is over nothing opens it again.
        let Some(end) = self.lock.ending.take_if(|end| end.then.is_none() && !end.is_over) else { return };
        self.cancel(end.timer);
        self.show_own_paper();
        self.start_shell_again();
        self.session_changed();
        if end.locked || self.sleep.is_some() {
            self.start_lock();
        } else {
            self.enter_session();
            self.end_lock();
            self.lock_ends();
        }
    }
}

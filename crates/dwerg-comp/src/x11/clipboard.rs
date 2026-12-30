//! The clipboard and the primary selection between the X11 apps and all others. Among themselves the X11 apps go on alone.
//!
//! X11 lets every client read what was copied at any time. What a Wayland app copied is given to the X11 apps only while one of
//! them has the keyboard, which is when a Wayland app would get it. What an X11 app copies counts whenever it does, for a tool
//! in a terminal has no window at all.

use std::os::fd::OwnedFd;

use smithay::wayland::selection::{
    SelectionTarget,
    data_device::{
        clear_data_device_selection, current_data_device_selection_userdata, request_data_device_client_selection,
        set_data_device_selection,
    },
    primary_selection::{
        clear_primary_selection, current_primary_selection_userdata, request_primary_client_selection,
        set_primary_selection,
    },
};

use super::manager::note;
use crate::{
    State, paste,
    protocols::selection::{Copied, MOST, index},
};

/// How many pastes from X11 apps can wait at once. A clipboard history asks for every type of a copy at the same time.
const PASTES: usize = 64;
const BOTH: [SelectionTarget; 2] = [SelectionTarget::Clipboard, SelectionTarget::Primary];

impl State {
    /// What the compositor has as the selection, if it is not an app's own.
    fn owned(&self, of: SelectionTarget) -> Option<Copied> {
        let seat = self.seats.seat();
        match of {
            SelectionTarget::Clipboard => current_data_device_selection_userdata(seat).map(|copied| copied.clone()),
            SelectionTarget::Primary => current_primary_selection_userdata(seat).map(|copied| copied.clone()),
        }
    }

    /// Something else was copied that is not an X11 app's, or nothing is any more.
    pub(crate) fn tell_x11_copied(&mut self, of: SelectionTarget) {
        let types = self.protocols.copied_types(of);
        let told =
            self.in_x11(|state| state.x11.manager().map_or(Ok(()), |manager| manager.wm.new_selection(of, types)));
        note(told);
    }

    /// The X11 apps have just started.
    pub(super) fn tell_x11_all_copied(&mut self) {
        BOTH.into_iter().for_each(|of| self.tell_x11_copied(of));
    }

    /// The X11 apps are gone, with what they had copied.
    pub(super) fn forget_x11_copied(&mut self) {
        BOTH.into_iter().for_each(|of| self.x11_has_copied(of, Vec::new()));
    }

    /// Another X11 app has copied something, and has not said yet what that is. Who asks for the last copy would get it.
    pub(super) fn x11_copies(&mut self, of: SelectionTarget) {
        self.x11.copied[index(of)] = None;
    }

    /// An X11 app copied something of these types, or what it had copied is gone.
    pub(super) fn x11_has_copied(&mut self, of: SelectionTarget, mut types: Vec<String>) {
        self.x11_copies(of);
        // Two names of X11 can stand for the same one.
        let mut known = std::collections::BTreeSet::new();
        types.retain(|name| known.insert(name.clone()));
        let (display, seat) = (self.display.clone(), self.seats.seat().clone());
        if types.is_empty() {
            if matches!(self.owned(of), Some(Copied::X11(_))) {
                match of {
                    SelectionTarget::Clipboard => clear_data_device_selection(&display, &seat),
                    SelectionTarget::Primary => clear_primary_selection(&display, &seat),
                }
            }
            return;
        }
        if self.note_told(None, &types).1 > MOST {
            return tracing::debug!("an X11 app copies without an end, and is not heard for a while");
        }
        self.protocols.forget_types(of);
        self.x11.copies += 1;
        self.x11.copied[index(of)] = Some(self.x11.copies);
        let copied = Copied::X11(self.x11.copies);
        match of {
            SelectionTarget::Clipboard => set_data_device_selection(&display, &seat, types, copied),
            SelectionTarget::Primary => set_primary_selection(&display, &seat, types, copied),
        }
    }

    /// Has the X11 app that copied it write it, once Xwayland is known to answer: the window manager can have to ask it for the
    /// number of the name.
    pub(crate) fn read_from_x11(&mut self, of: SelectionTarget, copy: u64, name: String, to: OwnedFd) {
        if self.x11.pastes >= PASTES {
            return tracing::debug!("too many pastes wait for Xwayland, so this one is empty");
        }
        self.x11.pastes += 1;
        self.after_x11(move |state| {
            state.x11.pastes -= 1;
            state.read_x11_copy(of, copy, name, to);
        });
    }

    fn read_x11_copy(&mut self, of: SelectionTarget, copy: u64, name: String, to: OwnedFd) {
        // Once another app has copied something, the window manager would have the compositor itself write that.
        let is_owned = matches!(self.owned(of), Some(Copied::X11(owned)) if owned == copy);
        if !is_owned || self.x11.copied[index(of)] != Some(copy) {
            return;
        }
        let told =
            self.in_x11(|state| state.x11.manager().map_or(Ok(()), |manager| manager.wm.send_selection(of, name, to)));
        note(told);
    }

    pub(super) fn may_x11_paste(&mut self) -> bool {
        !self.is_locked() && self.x11.manager().is_some_and(|manager| manager.is_focused())
    }

    /// Has the owner write what an X11 app pastes.
    pub(super) fn write_to_x11(&mut self, of: SelectionTarget, name: String, to: OwnedFd) {
        match self.owned(of) {
            Some(Copied::Text(text)) => return paste::write(&text, &to),
            Some(Copied::X11(_)) => return,
            None => {}
        }
        let seat = self.seats.seat();
        let asked = match of {
            SelectionTarget::Clipboard => {
                request_data_device_client_selection(seat, name, to).map_err(|error| error.to_string())
            }
            SelectionTarget::Primary => {
                request_primary_client_selection(seat, name, to).map_err(|error| error.to_string())
            }
        };
        if let Err(error) = asked {
            tracing::debug!(%error, "an X11 app pastes nothing");
        }
    }
}

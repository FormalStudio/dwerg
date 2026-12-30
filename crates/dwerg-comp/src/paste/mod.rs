//! Text for an app that has no text field it told of. Such an app alone is offered the text as its clipboard and is sent
//! the shortcut that pastes. What the user copied stays theirs: its owner hears nothing of this, nor does a clipboard
//! history. The app is offered it again before it hears of anything else.

use std::{io::IoSlice, os::fd::OwnedFd};

use dwerg_protocol::server::dwerg_input_method_v1::{DwergInputMethodV1, Way};
use rustix::io::{Errno, ReadWriteFlags, pwritev2};
use smithay::{
    input::keyboard::{Keysym, SerializedMods},
    reexports::wayland_server::Resource,
    utils::SERIAL_COUNTER,
    wayland::selection::{
        SelectionTarget,
        data_device::{end_data_device_paste, offer_data_device_paste, set_data_device_selection},
    },
};

use crate::{State, input::hotkeys::is_shells, protocols::selection::Copied};

/// What the text is called, by the names that Wayland and X11 apps look for.
const TYPES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];

/// In place of an offset, which a pipe has not: `-1` of `pwritev2(2)`.
const HERE: u64 = u64::MAX;

/// The bits of two modifiers, which are the same in every keymap.
const SHIFT: u32 = 1 << 0;
const CONTROL: u32 = 1 << 2;

/// `KEY_V` of `linux/input-event-codes.h`, and the last key that has a letter in any layout.
const V: u32 = 47;
const LAST_LETTER: u32 = 53;

/// The apps in which Ctrl+V is a key like any other, and Ctrl+Shift+V pastes.
const TERMINALS: [&str; 21] = [
    "alacritty",
    "app.devsuite.ptyxis",
    "com.gexperts.tilix",
    "com.mitchellh.ghostty",
    "com.raggesilver.blackbox",
    "com.system76.cosmicterm",
    "contour",
    "dev.warp.warp",
    "foot",
    "footclient",
    "gnome-terminal-server",
    "io.elementary.terminal",
    "kitty",
    "org.contourterminal.contour",
    "org.gnome.console",
    "org.gnome.ptyxis",
    "org.gnome.terminal",
    "org.kde.konsole",
    "org.wezfurlong.wezterm",
    "rio",
    "terminator",
];

fn is_terminal(app: &str) -> bool {
    let app = app.to_ascii_lowercase();
    TERMINALS.contains(&app.trim_end_matches(".desktop"))
}

/// Writes text to whoever asked for it. It is short, and one that has no room for it in its pipe goes without. No write
/// here may wait, whatever the app handed in: it shares the pipe's flags, so `O_NONBLOCK` would be its choice.
pub(crate) fn write(text: &str, to: &OwnedFd) {
    let mut left = text.as_bytes();
    while !left.is_empty() {
        match pwritev2(to, &[IoSlice::new(left)], HERE, ReadWriteFlags::NOWAIT) {
            Ok(0) => return,
            Ok(written) => left = &left[written..],
            Err(Errno::INTR) => {}
            Err(error) => return tracing::debug!(%error, "an app did not read what it pasted"),
        }
    }
}

fn types() -> Vec<String> {
    TYPES.map(str::to_owned).into()
}

impl State {
    /// Puts text into the focused app by its clipboard, or by keys where it would paste a copy of its own. None when it is on
    /// its way into an X11 app, and then the popup is told later.
    pub(crate) fn paste_text(&mut self, text: &str, popup: &DwergInputMethodV1) -> Option<Way> {
        let Some((focus, keyboard)) = self.keyboard_focus().zip(self.seats.keyboard_handle()) else {
            return Some(Way::NotDelivered);
        };
        if is_shells(&focus) {
            return Some(Way::NotDelivered);
        }
        if focus.client().is_some_and(|client| self.x11.is_server(&client.id())) {
            self.type_into_x11(focus, text, popup);
            return None;
        }
        self.reads_by_seat();
        if !offer_data_device_paste(&self.display, self.seats.seat(), types(), Copied::Text(text.into())) {
            let letters: Vec<_> = text.chars().map(Keysym::from_char).collect();
            let time = self.input_time();
            keyboard.inject_text_keysyms(self, &letters, time);
            return Some(Way::Typed);
        }
        Some(self.paste_clipboard())
    }

    /// The history has already replaced the selection, including for Xwayland.
    pub(crate) fn paste_clipboard(&mut self) -> Way {
        let Some((focus, keyboard)) = self.keyboard_focus().zip(self.seats.keyboard_handle()) else {
            return Way::NotDelivered;
        };
        if self.is_locked() || is_shells(&focus) {
            return Way::NotDelivered;
        }
        self.reads_by_seat();
        let window = self.xdg.window(&self.xdg.base(&focus));
        let shift = window.is_some_and(|window| is_terminal(&self.xdg.info(window).app_id));
        let key = (0..=LAST_LETTER).find(|key| self.letter(*key) == Some('v')).unwrap_or(V);
        let seats = keyboard.modifier_state().serialized;
        let held = SerializedMods { depressed: if shift { CONTROL | SHIFT } else { CONTROL }, latched: 0, ..seats };
        self.tell_held(&focus, held);
        for pressed in [true, false] {
            self.tell_key(&focus, key, pressed, SERIAL_COUNTER.next_serial().into());
        }
        // What the user holds is for the popup, and the app is told when that gives the keys back.
        self.tell_held(&focus, SerializedMods { depressed: 0, ..held });
        Way::Pasted
    }

    /// Puts text on the clipboard, for a user who has no app open to put it into.
    pub(crate) fn copy_text(&mut self, text: &str) -> Way {
        set_data_device_selection(&self.display, self.seats.seat(), types(), Copied::Text(text.into()));
        self.has_copied(SelectionTarget::Clipboard, Some(types()));
        Way::Copied
    }

    /// The app hears of something else next, so its clipboard is the user's again.
    pub(crate) fn end_paste(&mut self) {
        end_data_device_paste(&self.display, self.seats.seat());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::io::{Read, pipe};

    use super::*;

    #[test]
    fn a_terminal_is_known_by_its_id_however_it_writes_it() {
        assert!(["org.gnome.Ptyxis", "Alacritty", "kitty", "foot.desktop"].iter().all(|app| is_terminal(app)));
        assert!(["", "org.gnome.TextEditor", "code", "footage"].iter().all(|app| !is_terminal(app)));
    }

    #[test]
    fn a_pipe_that_nobody_empties_holds_nobody_up() {
        let (mut out, into) = pipe().unwrap();
        let more = "x".repeat(1_000_000);
        write(&more, &into.into());
        let mut read = Vec::new();
        out.read_to_end(&mut read).unwrap();
        assert!(!read.is_empty() && read.len() < more.len());
    }
}

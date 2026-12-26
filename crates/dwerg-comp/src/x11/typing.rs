//! Text for an X11 app, typed: each character is bound to a keycode that has no use, and that is pressed. The clipboard is
//! not involved. Why in this order: `docs/research/smithay.md`, "Typing into X11 apps".

use dwerg_protocol::server::dwerg_input_method_v1::Way;
use smithay::{
    input::keyboard::{Keysym, SerializedMods},
    reexports::{
        wayland_server::protocol::wl_surface::WlSurface,
        x11rb::{connection::Connection as _, errors::ReplyError, protocol::xproto::ConnectionExt as _},
    },
    utils::SERIAL_COUNTER,
};

use super::manager::Manager;
use crate::State;

/// How much a keycode in X11 is more than the one of the kernel.
const OFFSET: u32 = 8;

/// The keycodes that characters were bound to, the one that was typed last at the end.
#[derive(Default)]
pub(super) struct Bound(Vec<Binding>);

/// A keycode and the keysym that it was given.
type Binding = (u8, u32);

impl Bound {
    /// The keycode for each character, and which of them are still to be bound. None when there are too few without a use.
    /// `means` has what each keycode from the first on means now.
    fn assign(&mut self, letters: &[u32], first: u8, means: &[Vec<u32>]) -> Option<(Vec<u8>, Vec<Binding>)> {
        let now = |code: u8| means.get(usize::from(code.checked_sub(first)?));
        let is_free = |code: u8| now(code).is_some_and(|means| means.iter().all(|sym| *sym == 0));
        let is_ours = |(code, sym): Binding| now(code).is_some_and(|means| means.contains(&sym));
        // A new keymap may have a use for one, or has taken what it was bound to.
        self.0.retain(|bound| is_ours(*bound));
        let bound = |code: u8| self.0.iter().any(|(of, _)| *of == code);
        let spare = (0..means.len()).filter_map(|at| u8::try_from(usize::from(first) + at).ok());
        let spare: Vec<_> = spare.filter(|code| is_free(*code) && !bound(*code)).collect();
        // An app that is slow to ask finds what was typed last for as long as there are others.
        let old = self.0.iter().filter(|(_, sym)| !letters.contains(sym)).map(|(code, _)| *code);
        let mut others = spare.into_iter().chain(old).collect::<Vec<_>>().into_iter();
        let (mut codes, mut new, mut used) = (Vec::new(), Vec::new(), Vec::<Binding>::new());
        for letter in letters {
            let known = used.iter().chain(&self.0).find(|(_, sym)| sym == letter).copied();
            let bound = match known {
                Some(bound) => bound,
                None => {
                    let bound = (others.next()?, *letter);
                    new.push(bound);
                    bound
                }
            };
            if !used.contains(&bound) {
                used.push(bound);
            }
            codes.push(bound.0);
        }
        self.0.retain(|(code, _)| used.iter().all(|(of, _)| of != code));
        self.0.extend(used);
        Some((codes, new))
    }
}

impl Manager {
    /// Binds each character to a keycode, and returns those. It holds for every key that Xwayland hears of from now on.
    fn bind(&mut self, letters: &[u32]) -> Result<Option<Vec<u8>>, ReplyError> {
        let connection = self.wm.connection();
        // Xwayland reads the Wayland socket before it answers the request after this one, and a keymap that waits there
        // would take the bindings away.
        connection.get_input_focus()?.reply()?;
        let (first, last) = (connection.setup().min_keycode, connection.setup().max_keycode);
        let map = connection.get_keyboard_mapping(first, last.saturating_sub(first).saturating_add(1))?.reply()?;
        let means: Vec<_> = map.keysyms.chunks(map.keysyms_per_keycode.max(1).into()).map(<[u32]>::to_vec).collect();
        let Some((codes, new)) = self.bound.assign(letters, first, &means) else { return Ok(None) };
        for (code, sym) in new {
            // One alone is taken for a small letter that has a capital.
            connection.change_keyboard_mapping(1, code, 2, &[sym, sym])?.check()?;
        }
        Ok(Some(codes))
    }
}

/// What a key means that types a character. Some have a name from before Unicode too, but xterm reads those of U+27E8 and
/// U+27E9 as other brackets.
fn keysym(letter: char) -> u32 {
    let point = u32::from(letter);
    if point < 0x100 { Keysym::from_char(letter).raw() } else { 0x100_0000 | point }
}

impl State {
    /// Types text into an X11 app that has the keyboard.
    pub(crate) fn type_into_x11(&mut self, focus: &WlSurface, text: &str) -> Way {
        let letters: Vec<_> = text.chars().map(keysym).collect();
        self.reads_by_seat();
        if let Err(error) = self.display.flush_clients() {
            tracing::debug!(%error, "Xwayland may not know the keymap yet");
        }
        let bound = self.in_x11(|state| state.x11.manager().map(|manager| manager.bind(&letters)));
        let codes = match bound.flatten() {
            Some(Ok(Some(codes))) => codes,
            Some(Ok(None)) => {
                tracing::warn!("X11 has too few keys without a use for this text");
                return Way::NotDelivered;
            }
            Some(Err(error)) => {
                tracing::warn!(%error, "X11 has no key for this text");
                return Way::NotDelivered;
            }
            None => return Way::NotDelivered,
        };
        let Some(keyboard) = self.seats.keyboard_handle() else { return Way::NotDelivered };
        let seats = keyboard.modifier_state().serialized;
        // Caps Lock would make capitals of the letters.
        self.tell_held(focus, SerializedMods { depressed: 0, latched: 0, locked: 0, ..seats });
        for code in codes {
            for pressed in [true, false] {
                let key = u32::from(code).saturating_sub(OFFSET);
                self.tell_key(focus, key, pressed, SERIAL_COUNTER.next_serial().into());
            }
        }
        // What the user holds is for the popup, and the app is told when that gives the keys back.
        self.tell_held(focus, SerializedMods { depressed: 0, ..seats });
        Way::Typed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    /// The keycodes from 8 on: one of a layout, and four without a use.
    fn means() -> Vec<Vec<u32>> {
        [97, 0, 0, 0, 0].map(|sym| vec![sym, 0]).into()
    }

    #[test]
    fn a_text_takes_keys_without_a_use_and_one_for_the_same_character() {
        let (codes, new) = Bound::default().assign(&[1, 2, 1], 8, &means()).unwrap();
        assert_eq!((codes, new), (vec![9, 10, 9], vec![(9, 1), (10, 2)]));
        assert_eq!(Bound::default().assign(&[1, 2, 3, 4, 5], 8, &means()), None);
    }

    #[test]
    fn the_next_text_takes_others_and_then_the_oldest() {
        let (mut bound, mut means) = (Bound::default(), means());
        let mut assign = |letters: &[u32]| {
            let (codes, new) = bound.assign(letters, 8, &means).unwrap();
            new.iter().for_each(|(code, sym)| means[usize::from(code - 8)] = vec![*sym; 2]);
            (codes, new.len())
        };
        assert_eq!(assign(&[1, 2]), (vec![9, 10], 2));
        assert_eq!(assign(&[1, 3]), (vec![9, 11], 1), "it is bound already");
        assert_eq!(assign(&[4]), (vec![12], 1));
        assert_eq!(assign(&[5]), (vec![10], 1));
    }

    #[test]
    fn a_new_layout_takes_the_bindings_away() {
        let mut bound = Bound::default();
        bound.assign(&[1, 2], 8, &means()).unwrap();
        let mut means = means();
        means[1] = vec![98, 66];
        assert_eq!(bound.assign(&[1, 2], 8, &means).unwrap().0, [10, 11]);
    }
}

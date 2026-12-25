//! An input method that does not answer. It has the user's keys before the app does, so one that hangs would swallow all
//! typing. What it was given is kept until it says something, and when it is silent for too long the app gets that and all
//! that comes after. Using a key without a word is no hang: an arrow in its list of candidates, or Shift.
//!
//! What is kept is what the user types. It is in no log and no error, and is gone when it has been given on or the
//! keyboard is somebody else's.

use std::{
    collections::{BTreeSet, VecDeque},
    io,
    os::fd::AsRawFd,
    time::Duration,
};

use dwerg_anim::Time;
use smithay::{
    input::keyboard::{Keysym, ModifiersState, SerializedMods},
    reexports::wayland_server::{Client, backend::ClientId},
    utils::SERIAL_COUNTER,
    wayland::input_method::InputMethodSeat as _,
};

use crate::{State, state::ClientState};

/// How long it can leave a key unread.
const READS: Duration = Duration::from_secs(1);
/// How many letters it can say nothing to, once the first is this old.
const LETTERS: usize = 5;
const SAYS: Duration = Duration::from_secs(3);
/// How long it has to be quiet after it has begun to answer again. All that it had not read comes first, and the app has
/// that already.
const QUIET: Duration = Duration::from_millis(500);
/// How many keys are kept.
const KEPT: usize = 64;

struct Kept {
    key: u32,
    pressed: bool,
    /// What was held with it.
    held: SerializedMods,
    /// When it was pressed, if it writes a letter.
    letter: Option<Time>,
    /// The input method has read it.
    read: bool,
}

#[derive(Default)]
pub(super) struct Silence {
    /// Whose words are listened for.
    of: Option<ClientId>,
    /// What it was given for the surface that has the keyboard, and has not answered.
    kept: VecDeque<Kept>,
    /// Since when something for it lies unread.
    unread: Option<Time>,
    /// When it said something last.
    said: Option<Time>,
    /// A timer is set.
    watched: bool,
    /// It does not answer, and does without the keyboard.
    hangs: bool,
    /// The user knows.
    told: bool,
    /// Until when keys can come back that were given for the surface before.
    late: Option<Time>,
}

impl Silence {
    fn is_read(&mut self) {
        self.unread = None;
        self.kept.iter_mut().for_each(|kept| kept.read = true);
    }
}

/// Whether something for a client lies in its socket that it has not read. The kernel counts its own memory and not the
/// bytes, and that is 0 exactly when the other end has taken everything.
fn has_unread(client: &Client) -> bool {
    let kept = client.get_data::<ClientState>().and_then(|client| client.socket.lock().ok());
    let Some(socket) = kept.as_ref().and_then(|socket| socket.as_ref()) else { return false };
    let mut size: libc::c_int = 0;
    // SAFETY: the socket is open, and SIOCOUTQ, which has the number of TIOCOUTQ, writes one int.
    let done = unsafe { libc::ioctl(socket.as_raw_fd(), libc::TIOCOUTQ, &raw mut size) };
    if done < 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "what a client has not read is not known");
    }
    done == 0 && size > 0
}

impl State {
    fn method_client(&self) -> Option<Client> {
        self.seats.seat().input_method().client()
    }

    /// Whether the input method does without the keyboard, since it does not answer.
    pub(super) fn method_hangs(&self) -> bool {
        self.seats.typed.silence.hangs
    }

    /// Before a key is pressed: whether letters enough went to the input method, for long enough, without a word from it.
    pub(super) fn look_at_letters(&mut self) {
        let silence = &self.seats.typed.silence;
        let mut letters = silence.kept.iter().filter_map(|kept| kept.letter);
        let first = letters.next();
        if first.is_some_and(|first| letters.count() + 1 >= LETTERS && self.now() >= first + SAYS) {
            self.give_up_method();
        }
    }

    /// A key is about to go to the input method.
    pub(super) fn keep_key(&mut self, key: u32, pressed: bool, (sym, held): (Keysym, ModifiersState)) {
        let Some(client) = self.method_client() else { return };
        let (now, reads) = (self.now(), !has_unread(&client));
        let silence = &mut self.seats.typed.silence;
        if reads {
            silence.is_read();
        }
        silence.unread.get_or_insert(now);
        silence.of = Some(client.id());
        let writes =
            pressed && !(held.ctrl || held.alt || held.logo) && sym.key_char().is_some_and(char::is_alphabetic);
        silence.kept.push_back(Kept {
            key,
            pressed,
            held: held.serialized,
            letter: writes.then_some(now),
            read: false,
        });
        if silence.kept.len() > KEPT {
            silence.kept.pop_front();
        }
        self.watch_method(READS);
    }

    fn watch_method(&mut self, wait: Duration) {
        if !std::mem::replace(&mut self.seats.typed.silence.watched, true) {
            self.after(wait, Self::look_at_silence);
        }
    }

    fn look_at_silence(&mut self) {
        self.seats.typed.silence.watched = false;
        let Some(client) = self.method_client() else { return };
        let (now, unread) = (self.now(), has_unread(&client));
        let silence = &mut self.seats.typed.silence;
        if silence.hangs {
            let Some(said) = silence.said else { return };
            if now < said + QUIET {
                self.watch_method(said + QUIET - now);
            } else if unread {
                silence.said = None;
            } else {
                self.take_method_back();
            }
        } else if !unread {
            silence.is_read();
        } else if let Some(since) = silence.unread {
            if now < since + READS {
                self.watch_method(since + READS - now);
            } else {
                self.give_up_method();
            }
        }
    }

    /// A client asked for something, whatever it is.
    pub(crate) fn client_said(&mut self, client: &Client) {
        if self.seats.typed.silence.of.as_ref().is_none_or(|of| *of != client.id()) {
            return;
        }
        let (now, unread) = (self.now(), has_unread(client));
        let silence = &mut self.seats.typed.silence;
        silence.said = Some(now);
        if silence.hangs {
            return self.watch_method(QUIET);
        }
        if !unread {
            silence.is_read();
        }
        silence.unread = unread.then_some(now);
        if silence.late.is_none_or(|until| now >= until) {
            silence.kept.retain(|kept| !kept.read);
            if silence.kept.is_empty() {
                silence.of = None;
            }
        }
    }

    /// The app gets what the input method was given and has not answered, and every key from now on.
    fn give_up_method(&mut self) {
        let silence = &mut self.seats.typed.silence;
        let kept = std::mem::take(&mut silence.kept);
        (silence.hangs, silence.unread, silence.said) = (true, None, None);
        let first = !std::mem::replace(&mut silence.told, true);
        self.reads_by_seat();
        if let Some(surface) = self.keyboard_focus() {
            let mut down = BTreeSet::new();
            let mut told = None;
            for Kept { key, pressed, held, .. } in kept {
                // It has answered the press of a key that only comes up here.
                if !(if pressed { down.insert(key) } else { down.remove(&key) }) {
                    continue;
                }
                if told.replace(held) != Some(held) {
                    self.tell_held(&surface, held);
                }
                self.tell_key(&surface, key, pressed, SERIAL_COUNTER.next_serial().into());
            }
            self.seats.typed.to_app.append(&mut down);
            self.tell_seats_held();
        }
        self.ask_for_field();
        if first {
            tracing::warn!("the input method does not answer, and typing goes on without it");
            self.tell_bus(|bus| bus.input_method_hangs());
        }
    }

    fn take_method_back(&mut self) {
        tracing::info!("the input method answers and has the keyboard again");
        self.seats.typed.silence.hangs = false;
        self.ask_for_field();
    }

    /// The keyboard goes to another surface.
    pub(super) fn forget_kept(&mut self) {
        let late = self.now() + READS;
        let silence = &mut self.seats.typed.silence;
        if silence.kept.iter().any(|kept| kept.pressed) {
            silence.late = Some(late);
        }
        silence.kept.clear();
    }

    /// The input method is gone or another one, or has given the keyboard back.
    pub(super) fn forget_silence(&mut self, same: bool) {
        let silence = &mut self.seats.typed.silence;
        let (watched, hangs, told) = (silence.watched, silence.hangs && same, silence.told && same);
        let (of, said) = (silence.of.take().filter(|_| hangs), silence.said.filter(|_| hangs));
        *silence = Silence { watched, hangs, told, of, said, ..Silence::default() };
    }

    /// Whether a key that a program types is one that the input method was given for another surface than the one it would
    /// go to now, or that the app has already.
    pub(super) fn comes_too_late(&mut self, client: Option<&Client>, key: Option<u32>) -> bool {
        if client.is_none() || client != self.method_client().as_ref() {
            return false;
        }
        let now = self.now();
        let silence = &mut self.seats.typed.silence;
        if silence.late.is_some_and(|until| now >= until)
            || key.is_some_and(|key| silence.kept.iter().any(|kept| kept.pressed && kept.key == key))
        {
            silence.late = None;
        }
        silence.hangs || silence.late.is_some()
    }
}

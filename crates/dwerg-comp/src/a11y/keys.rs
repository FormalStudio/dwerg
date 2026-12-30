//! What a screen reader hears of the keys, and which of them are its own. It asks over the user's bus, and who may is that
//! side's to say. While the session is locked or the desktop asks for a password it gets its own commands and nothing that
//! is typed.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;

use crate::{State, seat::XKB_KEYS};

/// What a program on the bus wants of the keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wants {
    /// To hear of each of them, or no longer.
    All(bool),
    /// To have each of them for itself, or no longer.
    Grab(bool),
    /// To have some of them for itself, in place of those before.
    Some {
        /// The keysyms of keys that are its own, and so is what is pressed while one of them is down.
        modifiers: Vec<u32>,
        /// A keysym each, and the modifiers of XKB that are held with it.
        strokes: Vec<(u32, u32)>,
    },
    /// Nothing: it has gone.
    Nothing,
}

/// A key that went down or up, for a program on the bus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The names on the bus of those that hear of it.
    pub to: Vec<String>,
    /// Whether it went up.
    pub released: bool,
    /// The modifiers of XKB that were in effect before it.
    pub state: u32,
    /// What it is with those.
    pub keysym: u32,
    /// The character it types, or 0.
    pub character: u32,
    /// Its number as XKB counts.
    pub code: u16,
}

/// Insert, that of the keypad, and Caps Lock: the keys that Orca can have for its commands, none of which types anything.
const READERS: [u32; 3] = [0xff63, 0xff9e, 0xffe5];

/// Ctrl, Alt and Super, as XKB has them. A key with one of them is a command.
const COMMANDS: u32 = 1 << 2 | 1 << 3 | 1 << 6;

/// Whether a key can be part of what somebody types. That is so for Shift, a dead key and what composes as well, though
/// none of them has a character.
fn types(keysym: u32, character: u32, state: u32) -> bool {
    let composes = matches!(keysym, 0xfe00..=0xfeff | 0xff20..=0xff3f | 0xffe1..=0xffee);
    state & COMMANDS == 0 && (character != 0 || composes)
}

#[derive(Default)]
struct Watcher {
    all: bool,
    grabs: bool,
    modifiers: BTreeSet<u32>,
    strokes: BTreeSet<(u32, u32)>,
}

impl Watcher {
    /// Whether a key is one that it has for its commands. Whoever is on the bus can name Shift or a letter, which nobody may
    /// have where a password is typed.
    fn has_modifier(&self, keysym: u32, private: bool) -> bool {
        self.modifiers.contains(&keysym) && (!private || READERS.contains(&keysym))
    }
}

/// A key that is down.
struct Down {
    /// Who heard of it.
    to: Vec<String>,
    /// Nobody else did.
    grabbed: bool,
    keysym: u32,
}

#[derive(Default)]
pub(super) struct Watchers {
    by: BTreeMap<String, Watcher>,
    down: BTreeMap<u32, Down>,
    /// The key of a watcher's own that was pressed last with nothing after it, and when.
    tapped: Option<(u32, Time)>,
}

impl Watchers {
    /// Who has a key for itself.
    fn owners(&self, (keysym, character, state): (u32, u32, u32), private: bool) -> Vec<String> {
        let has = |watcher: &Watcher| {
            let mut down = self.down.values().filter(|down| down.grabbed);
            watcher.grabs && !private
                || watcher.has_modifier(keysym, private)
                || down.any(|down| watcher.has_modifier(down.keysym, private))
                || watcher.strokes.contains(&(keysym, state)) && !(private && types(keysym, character, state))
        };
        self.by.iter().filter(|(_, watcher)| has(watcher)).map(|(name, _)| name.clone()).collect()
    }
}

impl State {
    /// A program on the bus wants something else of the keys.
    pub(crate) fn wants_keys(&mut self, who: String, wants: Wants) {
        if wants == Wants::Nothing {
            self.a11y.keys.by.remove(&who);
            return;
        }
        let watcher = self.a11y.keys.by.entry(who.clone()).or_default();
        match wants {
            Wants::All(all) => watcher.all = all,
            Wants::Grab(grabs) => watcher.grabs = grabs,
            Wants::Some { modifiers, strokes } => {
                watcher.modifiers = modifiers.into_iter().collect();
                watcher.strokes = strokes.into_iter().collect();
            }
            Wants::Nothing => {}
        }
        if !watcher.all && !watcher.grabs && watcher.modifiers.is_empty() && watcher.strokes.is_empty() {
            self.a11y.keys.by.remove(&who);
        }
    }

    /// Tells those that want to hear of a key, and says whether it is one of theirs and nobody else's.
    pub(crate) fn key_is_watched(&mut self, key: u32, pressed: bool) -> bool {
        if self.a11y.keys.by.is_empty() && self.a11y.keys.down.is_empty() {
            return false;
        }
        let Some((keysym, character, state)) = self.meaning_of(key) else { return false };
        let code = u16::try_from(key + XKB_KEYS).unwrap_or(0);
        let event = |to| KeyEvent { to, released: !pressed, state, keysym, character, code };
        if !pressed {
            let Some(down) = self.a11y.keys.down.remove(&key) else { return false };
            // A key can be another one by the time it goes up, when a modifier went up before it.
            let event = KeyEvent { keysym: down.keysym, ..event(down.to) };
            self.tell_readers(event);
            return down.grabbed;
        }
        let private = self.is_locked() || self.is_private();
        let now = self.hand_time();
        let delay = self.seats.keyboard_handle().map_or(0, |keyboard| keyboard.repeat_info().1);
        let within = Duration::from_millis(delay.max(0) as u64);
        let keys = &mut self.a11y.keys;
        let is_own = keys.by.values().any(|watcher| watcher.has_modifier(keysym, private));
        let before = keys.tapped.take();
        // Tapped twice it does what it does without a screen reader, or there would be no Caps Lock any more.
        let twice = is_own && before.is_some_and(|(tapped, at)| tapped == key && now - at <= within);
        if is_own && !twice {
            keys.tapped = Some((key, now));
        }
        let mut to = if twice { Vec::new() } else { keys.owners((keysym, character, state), private) };
        let grabbed = !to.is_empty();
        if !private {
            let hears =
                |(name, watcher): (&String, &Watcher)| (watcher.all && !to.contains(name)).then(|| name.clone());
            let others: Vec<_> = keys.by.iter().filter_map(hears).collect();
            to.extend(others);
        }
        if to.is_empty() {
            return false;
        }
        keys.down.insert(key, Down { to: to.clone(), grabbed, keysym });
        let event = event(to);
        self.tell_readers(event);
        grabbed
    }

    fn tell_readers(&mut self, event: KeyEvent) {
        #[cfg(feature = "test-control")]
        if let Some(log) = &mut self.frames.log {
            log.heard_keys.push((event.keysym, event.released));
        }
        self.tell_bus(|bus| bus.key(event));
    }

    /// The keysym of a key and its character with what is held, and that.
    fn meaning_of(&mut self, key: u32) -> Option<(u32, u32, u32)> {
        let keyboard = self.seats.keyboard_handle()?;
        let held = keyboard.modifier_state().serialized;
        let (keysym, character) = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().ok()?;
            // SAFETY: nothing of the state is kept.
            let keysym = unsafe { xkb.state() }.key_get_one_sym((key + XKB_KEYS).into());
            Some((keysym.raw(), keysym.key_char().map_or(0, u32::from)))
        })?;
        Some((keysym, character, held.depressed | held.latched | held.locked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: u32 = 0xffe1;
    const A: (u32, u32, u32) = (0x61, 0x61, 0);

    fn watchers(modifiers: &[u32], strokes: &[(u32, u32)], down: Option<u32>) -> Watchers {
        let watcher = Watcher {
            all: true,
            grabs: false,
            modifiers: modifiers.iter().copied().collect(),
            strokes: strokes.iter().copied().collect(),
        };
        let down = down.map(|keysym| (1, Down { to: vec!["it".into()], grabbed: true, keysym }));
        Watchers { by: [("it".into(), watcher)].into(), down: down.into_iter().collect(), tapped: None }
    }

    #[test]
    fn nobody_has_what_is_typed_in_private() {
        let has = |watchers: &Watchers, key, private| !watchers.owners(key, private).is_empty();
        let dead = (0xfe51, 0, 0);
        let strokes = [(0x61, 0), (0x41, 1), (SHIFT, 0), (0xfe51, 0), (0xff0d, 0), (0x61, 1 << 7)];
        let keys = [A, (0x41, 0x41, 1), (SHIFT, 0, 0), dead, (0xff0d, 0xd, 0), (0x61, 0x61, 1 << 7)];
        for key in keys {
            assert!(has(&watchers(&[], &strokes, None), key, false));
            assert!(!has(&watchers(&[], &strokes, None), key, true), "{key:x?}");
        }
        // Shift was down before it became private.
        assert!(has(&watchers(&[SHIFT], &[], Some(SHIFT)), A, false));
        assert!(!has(&watchers(&[SHIFT], &[], Some(SHIFT)), A, true));
        assert!(!has(&watchers(&[SHIFT, 0x61], &[], None), (SHIFT, 0, 0), true));
        assert!(!has(&watchers(&[SHIFT, 0x61], &[], None), A, true));
    }

    #[test]
    fn a_screen_reader_keeps_its_commands_in_private() {
        for reader in READERS {
            assert_eq!(watchers(&[reader], &[], None).owners((reader, 0, 0), true), ["it"]);
            assert_eq!(watchers(&[reader], &[], Some(reader)).owners(A, true), ["it"]);
        }
        let strokes = [(0x61, 1 << 2), (0xff9c, 0)];
        assert_eq!(watchers(&[], &strokes, None).owners((0x61, 0x61, 1 << 2), true), ["it"]);
        assert_eq!(watchers(&[], &strokes, None).owners((0xff9c, 0, 0), true), ["it"]);
    }
}

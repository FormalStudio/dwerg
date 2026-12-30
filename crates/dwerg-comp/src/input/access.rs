//! Sticky, slow and bounce keys, between the keyboard and everything that hears of its keys: the bindings, the shell and
//! apps alike. In that order a key first has to be no bounce of the last one, then to be held for long enough, and then it
//! sticks. What an app types has nothing to do with it.
//!
//! A modifier that sticks is one that has not been let go of as far as anybody hears.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_protocol::server::{
    dwerg_desktop_v1::{DwergDesktopV1, KeyFeedback},
    dwerg_input_method_v1::Modifiers,
};
use dwerg_settings::Settings;
use smithay::{input::keyboard::Keysym, reexports::wayland_server::Resource as _};

use super::HandEvent;
use crate::{State, TimerId, seat::XKB_KEYS};

/// How long a modifier sticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sticks {
    /// For the next key.
    Once,
    /// Until it is pressed again.
    Locked,
}

#[derive(Default)]
pub(super) struct Assist {
    /// Keys that are down and do not count yet.
    waits: BTreeMap<u32, TimerId>,
    /// Keys that came down again too soon.
    bounced: BTreeSet<u32>,
    /// When each key went up last.
    lifted: BTreeMap<u32, Time>,
    /// The modifiers that a finger is on, and whether another key was pressed meanwhile.
    held: BTreeMap<u32, bool>,
    /// The ones that stick, and what each of them is.
    sticks: BTreeMap<u32, (Modifiers, Sticks)>,
    /// The key that those which stick once are for.
    user: Option<u32>,
    /// Two keys at once have turned it off, until the setting is turned off and on again.
    off: bool,
}

/// What a key is to sticky keys: a modifier and the bit of it in the protocol. AltGr has none there.
fn modifier(sym: Keysym) -> Option<Modifiers> {
    Some(match sym {
        Keysym::Shift_L | Keysym::Shift_R => Modifiers::Shift,
        Keysym::Control_L | Keysym::Control_R => Modifiers::Ctrl,
        Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => Modifiers::Alt,
        Keysym::Super_L | Keysym::Super_R => Modifiers::Super,
        Keysym::ISO_Level3_Shift | Keysym::ISO_Level5_Shift => Modifiers::empty(),
        _ => return None,
    })
}

impl State {
    /// The settings are others.
    pub(super) fn assist_changed(&mut self, before: &Settings) {
        if before.accessibility.sticky_keys != self.settings.accessibility.sticky_keys {
            self.let_go_of_stuck();
            self.input.assist.off = false;
            self.tell_sticky_keys();
        }
    }

    /// The hands did something to a key.
    pub(super) fn key_by_hand(&mut self, key: u32, pressed: bool) {
        let settings = self.settings.accessibility.clone();
        let now = self.hand_time();
        let assist = &mut self.input.assist;
        if pressed {
            let lifted = assist.lifted.remove(&key).filter(|_| settings.bounce_keys);
            let soon = Duration::from_millis(settings.bounce_keys_delay.into());
            if let Some(lifted) = lifted.filter(|lifted| now - *lifted < soon) {
                assist.lifted.insert(key, lifted);
                assist.bounced.insert(key);
                self.touched();
                return self.key_feedback(KeyFeedback::Rejected);
            }
        } else if assist.bounced.remove(&key) {
            return;
        } else if settings.bounce_keys {
            assist.lifted.insert(key, now);
        }
        if pressed && settings.slow_keys && settings.slow_keys_delay > 0 {
            self.touched();
            let timer = self.after(Duration::from_millis(settings.slow_keys_delay.into()), move |state| {
                state.input.assist.waits.remove(&key);
                state.key_feedback(KeyFeedback::Accepted);
                state.key_counts(key, true);
            });
            self.input.assist.waits.insert(key, timer);
        } else if !pressed && let Some(timer) = self.input.assist.waits.remove(&key) {
            self.cancel(timer);
            self.key_feedback(KeyFeedback::Rejected);
        } else {
            self.key_counts(key, pressed);
        }
    }

    /// A key that was down is not any more, without a hand. True when nobody has heard of it.
    pub(super) fn assisted_key_lost(&mut self, key: u32) -> bool {
        let assist = &mut self.input.assist;
        assist.held.remove(&key);
        assist.lifted.remove(&key);
        let known = assist.sticks.remove(&key).is_some();
        let bounced = assist.bounced.remove(&key);
        if known {
            self.tell_sticky_keys();
        }
        let waited = self.input.assist.waits.remove(&key).map(|timer| self.cancel(timer)).is_some();
        bounced || waited
    }

    fn key_counts(&mut self, key: u32, pressed: bool) {
        if !self.settings.accessibility.sticky_keys || self.input.assist.off {
            return self.hands_do(HandEvent::Key { key, pressed });
        }
        match (self.modifier_on(key), pressed) {
            (Some(_), true) => {
                self.input.assist.held.insert(key, false);
                if !self.input.assist.sticks.contains_key(&key) {
                    self.hands_do(HandEvent::Key { key, pressed });
                }
            }
            (Some(modifier), false) => self.modifier_lifted(key, modifier),
            (None, true) => {
                if !self.input.assist.held.is_empty() {
                    if self.settings.accessibility.sticky_keys_two_keys_off {
                        self.let_go_of_stuck();
                        self.input.assist.off = true;
                        self.tell_sticky_keys();
                        self.key_feedback(KeyFeedback::StickyOff);
                    } else {
                        self.input.assist.held.values_mut().for_each(|used| *used = true);
                    }
                }
                if self.input.assist.user.take().is_some() {
                    self.used_stuck();
                }
                self.hands_do(HandEvent::Key { key, pressed });
                let assist = &mut self.input.assist;
                assist.user = assist.sticks.values().any(|(_, sticks)| *sticks == Sticks::Once).then_some(key);
            }
            (None, false) => {
                self.hands_do(HandEvent::Key { key, pressed });
                if self.input.assist.user.take_if(|user| *user == key).is_some() {
                    self.used_stuck();
                }
            }
        }
    }

    /// A finger leaves a modifier, which sticks from now on, sticks for longer or is let go of.
    fn modifier_lifted(&mut self, key: u32, modifier: Modifiers) {
        let assist = &mut self.input.assist;
        let used = assist.held.remove(&key).unwrap_or(true);
        let before = assist.sticks.get(&key).map(|(_, sticks)| *sticks);
        let (now, kind) = match before {
            _ if used => (None, None),
            None => (Some(Sticks::Once), Some(KeyFeedback::Latched)),
            Some(Sticks::Once) => (Some(Sticks::Locked), Some(KeyFeedback::Locked)),
            Some(Sticks::Locked) => (None, Some(KeyFeedback::Unlocked)),
        };
        match now {
            Some(sticks) => _ = assist.sticks.insert(key, (modifier, sticks)),
            None => {
                assist.sticks.remove(&key);
                self.hands_do(HandEvent::Key { key, pressed: false });
            }
        }
        if before != now {
            self.tell_sticky_keys();
        }
        if let Some(kind) = kind {
            self.key_feedback(kind);
        }
    }

    /// What the modifiers that stick once were for is done: a key or a click.
    pub(super) fn used_stuck(&mut self) {
        self.let_go_of_those(|sticks| sticks == Sticks::Once);
    }

    /// No modifier sticks any more. None of them was pressed for itself.
    pub(crate) fn let_go_of_stuck(&mut self) {
        self.input.assist.user = None;
        if !self.input.assist.sticks.is_empty() {
            self.super_used();
            self.let_go_of_those(|_| true);
        }
    }

    fn let_go_of_those(&mut self, which: impl Fn(Sticks) -> bool) {
        let gone: Vec<_> = self.input.assist.sticks.extract_if(.., |_, (_, sticks)| which(*sticks)).collect();
        for (key, _) in &gone {
            // The finger that is on it lets go of it.
            match self.input.assist.held.get_mut(key) {
                Some(used) => *used = true,
                None => self.hands_do(HandEvent::Key { key: *key, pressed: false }),
            }
        }
        if !gone.is_empty() {
            self.tell_sticky_keys();
        }
    }

    fn modifier_on(&mut self, key: u32) -> Option<Modifiers> {
        let layout = self.input.layout;
        let keyboard = self.seats.keyboard_handle()?;
        keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().ok()?;
            // SAFETY: nothing of the keymap is kept.
            let keymap = unsafe { xkb.keymap() };
            modifier(*keymap.key_get_syms_by_level((key + XKB_KEYS).into(), layout, 0).first()?)
        })
    }

    /// The modifiers that stick for the next key, and those that are locked.
    pub(crate) fn stuck(&self) -> [Modifiers; 2] {
        let all = self.input.assist.sticks.values();
        let those = |which: Sticks| all.clone().filter(move |(_, sticks)| *sticks == which);
        [Sticks::Once, Sticks::Locked].map(|which| those(which).fold(Modifiers::empty(), |all, (one, _)| all | *one))
    }

    fn tell_sticky_keys(&self) {
        self.shell_desktops().for_each(|to| self.send_sticky_keys(to));
    }

    pub(crate) fn send_sticky_keys(&self, to: &DwergDesktopV1) {
        if to.version() >= 11 {
            let on = self.settings.accessibility.sticky_keys && !self.input.assist.off;
            let [latched, locked] = self.stuck();
            to.sticky_keys(on.into(), latched, locked);
        }
    }
}

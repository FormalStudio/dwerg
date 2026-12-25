//! What the user's hands mean to the desktop: key bindings, Super alone, gestures, the corner, and the layouts of the
//! keyboard. What is not for the desktop goes on to [`crate::seat`].

mod act;
mod bindings;
mod command;
mod corner;
pub mod devices;
mod gestures;
mod hold;
mod layouts;
mod num_lock;
pub(crate) mod scroll;

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{View, WindowId};
use dwerg_settings::{
    Action, Settings,
    keys::{Modifiers, Works},
};
use smithay::reexports::wayland_server::DisplayHandle;

use crate::{State, TimerId};
use bindings::{Bindings, Does, Super};

/// What the desktop knows of the hands on keyboard and mouse.
pub struct Input {
    bindings: Bindings,
    /// The Super key that is down, and whether nothing else was pressed since.
    held: Option<(u32, Super, bool)>,
    /// The key whose action is done again and again.
    repeats: Option<(u32, TimerId)>,
    corner: corner::Pushed,
    hold: Option<hold::Held>,
    _globals: hold::Globals,
    pinch: Option<gestures::Pinch>,
    /// A short and a long name for each layout there is.
    layouts: Vec<(String, String)>,
    /// The layout in use, by its place in the list.
    layout: u32,
    /// That of each window that was in use, when each has its own.
    of_windows: BTreeMap<WindowId, u32>,
    /// The window in use last.
    window: Option<WindowId>,
    /// What the keymap was made from.
    names: Option<layouts::Names>,
    devices: Option<devices::Devices>,
    /// When what is being told of happened, by the clock of the devices.
    at: Option<Time>,
    wheel: scroll::Wheel,
    /// Num Lock as it was last, once there are devices.
    num_lock: Option<bool>,
    /// The names of the actions so far.
    #[cfg(feature = "test-control")]
    pub(crate) done: Vec<String>,
}

impl Input {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            _globals: hold::Globals::new(display),
            bindings: Bindings::default(),
            held: None,
            repeats: None,
            corner: corner::Pushed::default(),
            hold: None,
            pinch: None,
            layouts: Vec::new(),
            layout: 0,
            of_windows: BTreeMap::new(),
            window: None,
            names: None,
            devices: None,
            at: None,
            wheel: scroll::Wheel::default(),
            num_lock: None,
            #[cfg(feature = "test-control")]
            done: Vec::new(),
        }
    }
}

impl State {
    /// Takes over the settings of keyboards and keys.
    pub(crate) fn input_changed(&mut self, before: Option<&Settings>) {
        let keyboard = before.is_none_or(|before| before.keyboard != self.settings.keyboard);
        if keyboard {
            self.set_keymap();
        }
        if keyboard || before.is_none_or(|before| before.keys != self.settings.keys) {
            self.bind_keys();
        }
        let of = |settings: &Settings| (settings.touchpad, settings.mouse, settings.pointing_stick);
        if before.is_some_and(|before| of(before) != of(&self.settings) || before.input != self.settings.input) {
            self.set_up_devices();
        }
    }

    /// When the hands did what is being told of now.
    pub(crate) fn hand_time(&self) -> Time {
        self.input.at.unwrap_or_else(|| self.now())
    }

    fn bind_keys(&mut self) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let settings = self.settings.clone();
        self.input.bindings = keyboard.with_xkb_state(self, |context| {
            let Ok(xkb) = context.xkb().lock() else { return Bindings::default() };
            // SAFETY: nothing of the keymap is kept.
            Bindings::new(unsafe { xkb.keymap() }, &settings.keys)
        });
    }

    /// Super is held for something else than for itself.
    pub(crate) fn super_used(&mut self) {
        if let Some((.., alone)) = &mut self.input.held {
            *alone = false;
        }
    }

    /// Over what a key would have to work now.
    fn key_works_over(&self) -> Works {
        if self.shell_modal().is_some() {
            Works::Always
        } else if self.shell_popup().is_some() {
            Works::OverPopups
        } else if self.desktop.view() != View::Desktop {
            Works::InOverview
        } else {
            Works::OnWindows
        }
    }

    /// A key went down. True when it is the desktop's, and nobody else hears of it.
    pub(crate) fn key_is_bound(&mut self, key: u32) -> bool {
        self.stop_key();
        let over = self.key_works_over();
        if let Some(side) = self.input.bindings.is_super(self.input.layout, key) {
            // The end of the last press may never have come, when a keyboard was taken away.
            let alone = self.input.held.is_none_or(|(other, ..)| other == key);
            self.input.held = Some((key, side, alone));
            return over != Works::Always;
        }
        self.super_used();
        let Some(keyboard) = self.seats.keyboard_handle() else { return false };
        let held = keyboard.modifier_state();
        if let Some(terminal) = terminal(key).filter(|_| held.ctrl && held.alt && self.input.devices.is_some()) {
            self.switch_terminal(terminal);
            return true;
        }
        let held = Modifiers { super_: held.logo, ctrl: held.ctrl, alt: held.alt, shift: held.shift };
        match self.input.bindings.find(self.input.layout, key, held, self.key_scope()).cloned() {
            Some(Does::Action(action)) if action.works() >= over => {
                self.act(action);
                let (rate, delay) = keyboard.repeat_info();
                if action.repeats() && rate > 0 {
                    self.act_again(action, key, Duration::from_millis(delay.max(0) as u64), rate as u32);
                }
                true
            }
            Some(Does::Command(command)) if over <= Works::InOverview => {
                self.run_command(&command);
                true
            }
            _ => false,
        }
    }

    fn act_again(&mut self, action: Action, key: u32, wait: Duration, rate: u32) {
        let timer = self.after(wait, move |state| {
            state.act(action);
            state.act_again(action, key, Duration::from_secs(1) / rate, rate);
        });
        self.input.repeats = Some((key, timer));
    }

    fn stop_key(&mut self) {
        if let Some((_, timer)) = self.input.repeats.take() {
            self.cancel(timer);
        }
    }

    /// A key was let go. Super alone has an action of its own.
    pub(crate) fn key_was_let_go(&mut self, key: u32) {
        if self.input.repeats.is_some_and(|(repeats, _)| repeats == key) {
            self.stop_key();
        }
        let Some((_, side, alone)) = self.input.held.take_if(|(held, ..)| *held == key) else { return };
        let tap = self.settings.keys.super_tap;
        let action = if side == Super::Left { tap.left } else { tap.right };
        if let Some(action) = action.filter(|action| alone && action.works() >= self.key_works_over()) {
            self.act(action);
        }
    }
}

/// The virtual terminal of a function key.
fn terminal(key: u32) -> Option<i32> {
    match key {
        59..=68 => Some(key as i32 - 58),
        87 | 88 => Some(key as i32 - 76),
        _ => None,
    }
}

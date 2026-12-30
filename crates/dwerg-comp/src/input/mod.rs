//! What the user's hands mean to the desktop: key bindings, Super alone, gestures, the corner, and the layouts of the
//! keyboard. What is not for the desktop goes on to [`crate::seat`].

mod access;
mod act;
mod bindings;
mod command;
pub(crate) mod corner;
mod crossing;
pub mod devices;
mod event;
mod gestures;
mod hold;
pub(crate) mod hotkeys;
mod inhibit;
mod layouts;
mod num_lock;
mod scroll;
mod waiting;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{View, WindowId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_settings::{
    Action, Mouse, PointingStick, Settings, Touchpad,
    keys::{Modifiers, Works},
};
use smithay::reexports::wayland_server::DisplayHandle;

use crate::{
    State, TimerId,
    access::Access,
    seat::{Holder, XKB_KEYS},
};
use bindings::{Bindings, Does, Super};
pub use event::{HandEvent, ToolDid, ToolEvent};
pub(crate) use hold::kept_in;
pub(crate) use scroll::CLICK;
pub use scroll::Scroll;

/// `KEY_POWER` of `linux/input-event-codes.h`.
const POWER: u32 = 116;

/// What the desktop knows of the hands on keyboard and mouse.
pub struct Input {
    bindings: Bindings,
    /// The Super key that is down, and whether nothing else was pressed since.
    held: Option<(u32, Super, bool)>,
    /// Release of the Super tap that opened Windows, independent of animation progress.
    overview_tap: Option<Time>,
    pub(crate) waiting: waiting::Waiting,
    /// The key whose action is done again and again.
    repeats: Option<(u32, TimerId)>,
    corner: corner::Pushed,
    glide: Option<TimerId>,
    hold: Option<hold::Held>,
    inhibit: inhibit::Inhibit,
    hotkeys: hotkeys::Hotkeys,
    _globals: hold::Globals,
    pinch: Option<gestures::Pinch>,
    /// A short and a long name for each layout there is.
    layouts: Vec<(String, String)>,
    /// The layout in use, by its place in the list.
    layout: u32,
    /// The one that was in use when the session was locked.
    before_lock: Option<u32>,
    /// That of each window that was in use, when each has its own.
    of_windows: BTreeMap<WindowId, u32>,
    /// The window in use last.
    window: Option<WindowId>,
    /// What the keymap was asked to be, and what it was made from.
    names: Option<layouts::Names>,
    used: layouts::Names,
    /// The programs of keys that are not there, as far as that was said.
    missing: BTreeSet<String>,
    devices: Option<devices::Devices>,
    /// When what is being told of happened, by the clock of the devices.
    at: Option<Time>,
    wheel: scroll::Wheel,
    /// Num Lock as it was last, once there are devices.
    num_lock: Option<bool>,
    assist: access::Assist,
    /// The names of the actions so far.
    #[cfg(feature = "test-control")]
    pub(crate) done: Vec<String>,
}

impl Input {
    pub(crate) fn new(display: &DisplayHandle, access: &Access) -> Self {
        Self {
            _globals: hold::Globals::new(display),
            bindings: Bindings::default(),
            held: None,
            overview_tap: None,
            waiting: waiting::Waiting::default(),
            repeats: None,
            corner: corner::Pushed::default(),
            glide: None,
            hold: None,
            inhibit: inhibit::Inhibit::new(display),
            hotkeys: hotkeys::Hotkeys::new(display, access),
            pinch: None,
            layouts: Vec::new(),
            layout: 0,
            before_lock: None,
            of_windows: BTreeMap::new(),
            window: None,
            names: None,
            used: layouts::Names::default(),
            missing: BTreeSet::new(),
            devices: None,
            at: None,
            wheel: scroll::Wheel::default(),
            num_lock: None,
            assist: access::Assist::default(),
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
        if before.is_some_and(|before| of_devices(before) != of_devices(&self.settings)) {
            self.set_up_devices();
        }
        if let Some(before) = before {
            self.assist_changed(before);
        }
    }

    /// When the hands did what is being told of now.
    pub(crate) fn hand_time(&self) -> Time {
        self.input.at.unwrap_or_else(|| self.now())
    }

    fn bind_keys(&mut self) {
        // The key may mean something else now.
        self.stop_key();
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let settings = self.settings.clone();
        self.input.bindings = keyboard.with_xkb_state(self, |context| {
            let Ok(xkb) = context.xkb().lock() else { return Bindings::default() };
            // SAFETY: nothing of the keymap is kept.
            Bindings::new(unsafe { xkb.keymap() }, &settings.keys)
        });
        self.revoke_hotkeys();
    }

    /// Super is held for something else than for itself.
    pub(crate) fn super_used(&mut self) {
        self.input.overview_tap = None;
        if let Some((.., alone)) = &mut self.input.held {
            *alone = false;
        }
    }

    /// Over what an action would have to work now.
    fn works_over(&self) -> Works {
        if self.is_modal() || self.holds_window(Holder::Keys) || self.is_switching() {
            Works::Always
        } else if self.shell_popup().is_some() {
            Works::OverPopups
        } else if self.desktop.view() != View::Desktop {
            Works::InOverview
        } else {
            Works::OnWindows
        }
    }

    /// Whether an action can be done over what is open now, for keys, gestures and the corner alike.
    pub(crate) fn may_act(&self, action: Action) -> bool {
        action.works() >= self.works_over()
    }

    /// Does what the hands ask for at this moment. False when it does not work over what is open.
    pub(crate) fn act_for_hands(&mut self, action: Action) -> bool {
        let may = self.may_act(action);
        if may && !self.is_blind(action) {
            self.act(action);
        }
        may
    }

    /// Any key goes down, whoever it is for. What another one repeats is over, and Super was pressed for this one.
    fn key_goes_down(&mut self, key: u32) {
        self.stop_key();
        if let Some(side) = self.input.bindings.is_super(self.input.layout, key) {
            let alone = !self.holds_beside(key) && !self.app_has_all_keys();
            self.input.held = Some((key, side, alone));
        } else {
            self.super_used();
        }
    }

    pub(crate) fn held_modifiers(&self) -> Modifiers {
        hotkeys::held(&self.seats.keyboard_handle().map(|keyboard| keyboard.modifier_state()).unwrap_or_default())
    }

    /// The action that a key is bound to with what is held now.
    pub(crate) fn bound_action(&self, key: u32) -> Option<Action> {
        match self.input.bindings.find(self.input.layout, key, self.held_modifiers(), self.key_scope())? {
            Does::Action(action) => Some(*action),
            _ => None,
        }
    }

    /// The letter on a key, or the one it has on an American keyboard where that is none of these.
    pub(crate) fn letter(&mut self, key: u32) -> Option<char> {
        let layout = self.input.layout;
        let keyboard = self.seats.keyboard_handle()?;
        let own = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().ok()?;
            // SAFETY: nothing of the keymap is kept.
            let keymap = unsafe { xkb.keymap() };
            keymap.key_get_syms_by_level((key + XKB_KEYS).into(), layout, 0).first()?.key_char()
        });
        own.filter(char::is_ascii_alphabetic).or(match key {
            16 => Some('q'),
            17 => Some('w'),
            _ => None,
        })
    }

    /// The terminal that a key leads to with what is held now, whatever is open.
    pub(crate) fn terminal_of(&self, key: u32) -> Option<i32> {
        let held = self.held_modifiers();
        terminal(key).filter(|_| held.ctrl && held.alt && self.input.devices.is_some())
    }

    /// Whether a key that went down is the desktop's, and nobody else hears of it. Does what it is bound to.
    pub(crate) fn key_is_bound(&mut self, key: u32) -> bool {
        if self.input.bindings.is_super(self.input.layout, key).is_some() {
            let reserved = self.app_has_all_keys()
                && self.game_in_front().is_some()
                && self.settings.keys.shortcuts(Action::Surface("game")).iter().any(|key| key.modifiers.super_);
            if reserved {
                self.defer_game_super(key);
                return true;
            }
            return self.works_over() != Works::Always && !self.app_has_all_keys();
        }
        if key == POWER {
            self.power_button();
            return true;
        }
        if let Some(terminal) = self.terminal_of(key) {
            self.switch_terminal(terminal);
            return true;
        }
        self.key_is_bound_with(key, self.held_modifiers())
    }

    /// The same as if these were held.
    pub(crate) fn key_is_bound_with(&mut self, key: u32, held: Modifiers) -> bool {
        let (over, is_apps) = (self.works_over(), self.app_has_all_keys());
        let does = self.input.bindings.find(self.input.layout, key, held, self.key_scope()).cloned();
        let panel = matches!(does, Some(Does::Action(Action::Surface("game")))) && self.game_in_front().is_some();
        match does.filter(|does| {
            panel || !is_apps || matches!(does, Does::Action(action) if inhibit::is_never_an_apps(*action))
        }) {
            Some(Does::Action(action)) if self.act_for_hands(action) => {
                // A switch that did not begin has nothing to go on with.
                if action.repeats() && (self.is_switching() || !matches!(action, Action::Switch { .. })) {
                    self.repeat_key(key, move |state| match action {
                        // This ends with the switch, during which the action itself would not work.
                        Action::Switch { which, back } => state.switch(which, back),
                        _ => _ = state.act_for_hands(action),
                    });
                }
                true
            }
            Some(Does::Command(command)) if over <= Works::InOverview => {
                self.end_held(Reason::Key);
                self.run_command(&command);
                true
            }
            _ => false,
        }
    }

    /// Does something again and again for as long as a key is down.
    pub(crate) fn repeat_key(&mut self, key: u32, does: impl Fn(&mut Self) + 'static) {
        let Some((rate, delay)) = self.seats.keyboard_handle().map(|keyboard| keyboard.repeat_info()) else { return };
        if rate > 0 {
            self.do_again(key, Duration::from_millis(delay.max(0) as u64), rate as u32, does);
        }
    }

    fn do_again(&mut self, key: u32, wait: Duration, rate: u32, does: impl Fn(&mut Self) + 'static) {
        let timer = self.after(wait, move |state| {
            does(state);
            state.do_again(key, Duration::from_secs(1) / rate, rate, does);
        });
        self.input.repeats = Some((key, timer));
    }

    /// What a key that is down repeats is over.
    pub(crate) fn stop_key(&mut self) {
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
        let action = self.settings.keys.super_tap(side == Super::Right);
        let previous = self.input.overview_tap.take();
        if let Some(action) = action.filter(|_| alone) {
            let when = self.hand_time();
            let overview = matches!(action, Action::Overview);
            let before = self.desktop.view();
            let within = Duration::from_millis(self.settings.mouse.double_click.into());
            if overview && before == View::Windows && previous.is_some_and(|tap| when - tap <= within) {
                self.act_for_hands(Action::Apps);
            } else {
                self.act_for_hands(action);
                if overview && before == View::Desktop && self.desktop.view() == View::Windows {
                    self.input.overview_tap = Some(when);
                }
            }
        }
    }
}

fn of_devices(settings: &Settings) -> (&Touchpad, &Mouse, &PointingStick, &dwerg_settings::Input) {
    (&settings.touchpad, &settings.mouse, &settings.pointing_stick, &settings.input)
}

/// The virtual terminal of a function key.
fn terminal(key: u32) -> Option<i32> {
    match key {
        59..=68 => Some(key as i32 - 58),
        87 | 88 => Some(key as i32 - 76),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_function_key_has_its_terminal() {
        assert!((59..=68).chain([87, 88]).filter_map(super::terminal).eq(1..=12));
        assert_eq!([58, 69, 86, 89].map(super::terminal), [None; 4]);
    }
}

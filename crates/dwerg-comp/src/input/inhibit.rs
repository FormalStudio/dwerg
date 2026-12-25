//! Apps that want every key for themselves, as a virtual machine and a remote desktop do (`keyboard-shortcuts-inhibit`).
//! The user is asked once for each app, and can take the keys back at any time.

use dwerg_settings::{Action, keys::Works};
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    wayland::keyboard_shortcuts_inhibit::{
        KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
        KeyboardShortcutsInhibitorSeat,
    },
};

use crate::{
    State,
    access::{About, Who},
};

pub(super) struct Inhibit {
    state: KeyboardShortcutsInhibitState,
    /// That of the surface which has all keys now.
    active: Option<KeyboardShortcutsInhibitor>,
    /// The app that the user took them back from. It has them again when the user comes back from another app, and not when
    /// it gives the keyboard to another surface of its own, whichever of its connections has that, nor when
    /// it calls itself something else.
    taken_back: Option<(ClientId, Who)>,
}

impl Inhibit {
    pub(super) fn new(display: &DisplayHandle) -> Self {
        Self { state: KeyboardShortcutsInhibitState::new::<State>(display), active: None, taken_back: None }
    }
}

/// What the user gets out of such an app with.
pub(super) fn is_never_an_apps(action: Action) -> bool {
    matches!(action, Action::RestoreShortcuts | Action::StopInputCapture)
}

impl State {
    /// Gives all keys to the app that has the keyboard, if it wants them and the user allows it. Once for each turn of the
    /// event loop.
    pub(crate) fn look_at_inhibitors(&mut self) {
        self.withdraw_for_the_dead();
        let focus = self.keyboard_focus();
        if self.input.inhibit.taken_back.is_some() {
            let used = focus.as_ref().and_then(|surface| self.who_has(surface));
            let back = &mut self.input.inhibit.taken_back;
            back.take_if(|(from, app)| used.is_some_and(|(client, who)| client != *from && who != *app));
        }
        let wants = focus.filter(|_| self.input.inhibit.taken_back.is_none());
        let wants = wants.and_then(|surface| self.seats.seat().keyboard_shortcuts_inhibitor_for_surface(&surface));
        let gets = wants.filter(|one| self.is_allowed(About::Shortcuts, one.wl_surface()));
        if self.input.inhibit.active == gets {
            return;
        }
        let before = std::mem::replace(&mut self.input.inhibit.active, gets);
        before.iter().for_each(KeyboardShortcutsInhibitor::inactivate);
        self.input.inhibit.active.iter().for_each(KeyboardShortcutsInhibitor::activate);
    }

    fn who_has(&self, surface: &WlSurface) -> Option<(ClientId, Who)> {
        Some((surface.client()?.id(), self.who(surface)?))
    }

    /// Whether an app has the keys of the desktop.
    pub(super) fn app_has_all_keys(&self) -> bool {
        let active = self.input.inhibit.active.as_ref();
        self.works_over() == Works::OnWindows
            && active.is_some_and(|one| self.keyboard_focus().as_ref() == Some(one.wl_surface()))
    }

    /// The user wants the keys of the desktop back.
    pub(super) fn restore_shortcuts(&mut self) {
        if let Some(from) = self.input.inhibit.active.as_ref().and_then(|one| self.who_has(one.wl_surface())) {
            self.input.inhibit.taken_back = Some(from);
            self.look_at_inhibitors();
        }
    }
}

impl KeyboardShortcutsInhibitHandler for State {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.input.inhibit.state
    }

    fn inhibitor_destroyed(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        self.input.inhibit.active.take_if(|active| *active == inhibitor);
        self.withdraw(About::Shortcuts, inhibitor.wl_surface());
    }
}

//! Apps that want every key for themselves, as a virtual machine and a remote desktop do (`keyboard-shortcuts-inhibit`).
//! The user is asked once for each app, and can take the keys back at any time.

use dwerg_layout::WindowId;
use dwerg_settings::{Action, keys::Works};
use smithay::{
    input::keyboard::ModifiersState,
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    wayland::keyboard_shortcuts_inhibit::{
        KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
        KeyboardShortcutsInhibitorSeat,
    },
};

use super::{bindings::Does, hotkeys};
use crate::{
    State,
    access::{About, Who},
};

pub(super) struct Inhibit {
    state: KeyboardShortcutsInhibitState,
    /// That of the surface which has all keys now.
    active: Option<KeyboardShortcutsInhibitor>,
    /// The app that the user took them back from. It has them again when the user goes to another app or comes back from
    /// one, and not when a window that opens takes the keyboard for a moment, nor when the app gives it to another surface
    /// of its own, whichever of its connections has that, nor when it calls itself something else.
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
        let focus = self.keyboard_focus();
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

    /// The user went from one window to another, or from or to a workspace without one.
    pub(crate) fn user_went(&mut self, from: Option<WindowId>, to: Option<WindowId>) {
        let Some((client, app)) = &self.input.inhibit.taken_back else { return };
        let is_other = |window: Option<WindowId>| {
            let has = window.and_then(|id| self.who_has(self.xdg.surface(id)?));
            has.is_none_or(|(of, who)| of != *client && who != *app)
        };
        if from != to && (is_other(from) || is_other(to)) {
            self.input.inhibit.taken_back = None;
        }
    }

    fn who_has(&self, surface: &WlSurface) -> Option<(ClientId, Who)> {
        Some((surface.client()?.id(), self.who(surface)?))
    }

    /// Whether a key gets the user out of an app that has everything, with this held.
    pub(crate) fn is_way_back(&self, key: u32, held: &ModifiersState) -> bool {
        let does = self.input.bindings.find(self.input.layout, key, hotkeys::held(held), self.key_scope());
        matches!(does, Some(Does::Action(action)) if is_never_an_apps(*action))
    }

    /// Whether an app has the keys of the desktop.
    pub(super) fn app_has_all_keys(&self) -> bool {
        let active = self.input.inhibit.active.as_ref();
        self.works_over() == Works::OnWindows
            && active.is_some_and(|one| self.keyboard_focus().as_ref() == Some(one.wl_surface()))
    }

    /// The user wants the keys of the desktop back. An app that may have them can be without an inhibitor just now, and make
    /// one again right after.
    pub(super) fn restore_shortcuts(&mut self) {
        let active = self.input.inhibit.active.as_ref().map(|one| one.wl_surface().clone());
        let from = active.or_else(|| self.keyboard_focus().filter(|on| self.has_yes(About::Shortcuts, on)));
        if let Some(from) = from.and_then(|surface| self.who_has(&surface)) {
            self.input.inhibit.taken_back = Some(from);
            self.look_at_inhibitors();
        }
    }
}

impl KeyboardShortcutsInhibitHandler for State {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.input.inhibit.state
    }

    // The question stays. Some apps, all of SDL among them, want the keys only while they have the keyboard, which the
    // dialog takes from them.
    fn inhibitor_destroyed(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        self.input.inhibit.active.take_if(|active| *active == inhibitor);
    }
}

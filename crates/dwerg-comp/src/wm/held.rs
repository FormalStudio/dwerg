//! What keys go through while others are held: the windows of a switch, the layouts of a workspace, or the ways to
//! use the displays. There is one of them at a time, and all end in the same ways.

use dwerg_layout::{OutputId, WorkspaceId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_settings::{Action, keys::Modifiers};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::{displays, switch};
use crate::{State, strip::choice};

/// Code of `linux/input-event-codes.h`.
const ESCAPE: u32 = 1;

/// Where the user goes through something, and what is held for it.
#[derive(Debug)]
pub(crate) struct Held {
    pub output: OutputId,
    /// The one that the output had in front.
    pub workspace: WorkspaceId,
    modifiers: Modifiers,
    click: Click,
}

/// What a press on the surface that shows it has to do with its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    None,
    /// The keys are up and the button is not. What it is let go over counts.
    Down,
    /// That is up as well, and the shell was asked for a picture. It tells of a click before it has that.
    Up,
}

impl Held {
    /// For what stays open until something is chosen or the user does something else.
    pub fn by_nothing(output: OutputId, workspace: WorkspaceId) -> Self {
        Self { output, workspace, modifiers: Modifiers::default(), click: Click::None }
    }

    /// Whether anything is held. Without that there is no key that ends it when it is let go.
    pub fn is_by_keys(&self) -> bool {
        self.modifiers != Modifiers::default()
    }
}

impl State {
    /// Begins to go through something with the keys that are down. What was gone through before ends without a choice.
    pub(crate) fn begin_held(&mut self) -> Option<Held> {
        if self.has_window() || self.drags() {
            return None;
        }
        self.end_held(Reason::Replaced);
        let output = self.output_with_keys()?;
        let workspace = self.desktop.layout().active_workspace(output)?;
        let all = self.held_modifiers();
        // Beside another one Shift only turns the way round.
        let main = Modifiers { shift: false, ..all };
        let modifiers = if main == Modifiers::default() { all } else { main };
        Some(Held { output, workspace, modifiers, click: Click::None })
    }

    fn held(&self) -> Option<&Held> {
        let layouts = self.strips.choice.as_ref().map(|choice| &choice.held);
        let displays = self.wm.displays.as_ref().map(|choice| &choice.held);
        self.wm.switch.as_ref().map(|switch| &switch.held).or(layouts).or(displays)
    }

    fn click(&self) -> Option<Click> {
        self.held().map(|held| held.click)
    }

    fn set_click(&mut self, click: Click) {
        let layouts = self.strips.choice.as_mut().map(|choice| &mut choice.held);
        let displays = self.wm.displays.as_mut().map(|choice| &mut choice.held);
        let held = self.wm.switch.as_mut().map(|switch| &mut switch.held).or(layouts).or(displays);
        held.into_iter().for_each(|held| held.click = click);
    }

    /// The name of the surface that shows what is gone through.
    pub(crate) fn held_open(&self) -> Option<&'static str> {
        let layouts = self.strips.choice.as_ref().map(|_| choice::NAME);
        let displays = self.wm.displays.as_ref().map(|_| displays::NAME);
        self.wm.switch.as_ref().map(|_| switch::NAME).or(layouts).or(displays)
    }

    fn held_surface(&self) -> Option<&WlSurface> {
        self.switcher_surface(self.held_open()?)
    }

    /// Whether a key that goes down is for what is gone through.
    pub(crate) fn key_goes_through(&mut self, key: u32) -> bool {
        let Some(click) = self.click() else { return false };
        let other = self.is_switching() && self.bound_action(key) == Some(Action::ChooseLayout);
        if other || self.terminal_of(key).is_some() || click != Click::None && key != ESCAPE {
            self.end_held(Reason::Key);
            return false;
        }
        self.key_switches(key) || self.key_chooses(key) || self.key_arranges(key)
    }

    /// A key came up. With one of those that are held it is over.
    pub(crate) fn look_at_held(&mut self) {
        let Some(was) = self.held().map(|held| held.modifiers) else { return };
        let is = self.held_modifiers();
        if was.super_ && !is.super_ || was.ctrl && !is.ctrl || was.alt && !is.alt || was.shift && !is.shift {
            self.let_go_of_held();
        }
    }

    /// What is selected is chosen, unless a click is about to do that.
    pub(super) fn let_go_of_held(&mut self) {
        if self.click() != Some(Click::None) {
            return;
        }
        if self.held_surface().is_some_and(|root| self.is_pressed_on(root)) {
            self.set_click(Click::Down);
        } else {
            self.finish_switch();
            self.finish_choice();
            self.finish_displays();
        }
    }

    /// A button or a finger may be up that was on the surface.
    pub(crate) fn look_at_click(&mut self) {
        if self.click() != Some(Click::Down) || self.has_hand_down() {
            return;
        }
        self.set_click(Click::Up);
        self.held_open().into_iter().for_each(|name| self.ask_switcher(name));
    }

    /// The shell has answered with a picture, so it has told of a click before if there was one.
    pub(crate) fn click_was_heard(&mut self, root: &WlSurface) {
        if self.click() == Some(Click::Up) && self.held_surface() == Some(root) {
            self.end_held(Reason::Key);
        }
    }

    /// It is for the workspace that was seen when it began.
    pub(crate) fn look_at_place_of_held(&mut self) {
        let Some(held) = self.held() else { return };
        let is_seen = self.desktop.layout().active_workspace(held.output) == Some(held.workspace);
        let is_shown = held.click == Click::None || self.held_surface().is_some();
        if !is_seen || !is_shown {
            self.end_held(Reason::Desktop);
        }
    }

    /// Ends what is gone through where it began, with nothing chosen. False when there is nothing.
    pub(crate) fn end_held(&mut self, reason: Reason) -> bool {
        self.cancel_switch(reason) | self.cancel_choice(reason) | self.cancel_displays(reason)
    }
}

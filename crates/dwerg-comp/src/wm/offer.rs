//! The room beside a window that was tiled: the switcher stays open in it with the other windows, and the one that is chosen
//! goes there.

use dwerg_layout::{OutputId, Rect, Tile, View, WindowId, WorkspaceId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_settings::Through;

use super::switch::{Choice, ENTER, ESCAPE, KEYPAD_ENTER, LEFT, NAME, RIGHT, SPACE, Step, Switch, TAB};
use crate::State;

/// `KEY_LEFTSHIFT` and `KEY_RIGHTSHIFT`, which turn Tab round.
const SHIFT: [u32; 2] = [42, 54];

/// Room that windows are offered for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Room {
    /// The window that is there.
    beside: WindowId,
    pub output: OutputId,
    pub on: WorkspaceId,
    pub tile: Tile,
    pub rect: Rect,
}

impl State {
    fn room_beside(&self, beside: WindowId) -> Option<Room> {
        let layout = self.desktop.layout();
        let on = layout.window(beside)?.workspace;
        let (tile, rect) = layout.room_beside(beside)?;
        Some(Room { beside, output: self.output_with(on)?, on, tile, rect })
    }

    /// The user has tiled a window. Offers the others for the room that is left, if there is any and one that fits.
    pub(crate) fn offer_room(&mut self, beside: WindowId) {
        if !self.settings.tiling.offer
            || !self.has_switcher(NAME)
            || self.held_open().is_some()
            || !self.is_at_windows()
        {
            return;
        }
        let Some(room) = self.room_beside(beside).filter(|_| self.desktop.layout().focus() == Some(beside)) else {
            return;
        };
        let layout = self.desktop.layout();
        let group = layout.group(beside);
        let fits = |id: WindowId| {
            let Some(window) = layout.window(id).filter(|window| window.workspace == room.on) else { return false };
            let (least, most) = (window.min_size, window.max_size);
            let is_fixed = window.state.fullscreen || window.state.sticky || most == Some(least);
            !is_fixed && !group.contains(&id) && least.width <= room.rect.width && least.height <= room.rect.height
        };
        if let Some(choice) = Choice::new(Through::Windows, self.groups(Through::Windows, fits)) {
            self.wm.switch = Some(Switch::for_room(choice, room));
            self.refresh_focus();
            self.show_switch();
        }
    }

    fn is_at_windows(&self) -> bool {
        self.desktop.view() == View::Desktop && !self.is_modal()
    }

    /// The room that the switcher is open for.
    pub(crate) fn offered_room(&self) -> Option<Rect> {
        self.wm.switch.as_ref()?.room.map(|room| room.rect)
    }

    /// Something has changed. What is offered is for the room as it was.
    pub(super) fn follow_offer(&mut self) {
        let Some(room) = self.wm.switch.as_ref().and_then(|switch| switch.room) else { return };
        let layout = self.desktop.layout();
        let stays = layout.focus() == Some(room.beside) && self.is_at_windows();
        if !stays || self.room_beside(room.beside) != Some(room) {
            self.cancel_switch(Reason::Desktop);
        }
    }

    /// A key goes down while windows are offered. Every one that is not for that ends it, and is for whoever has it else.
    pub(super) fn key_offers(&mut self, key: u32) -> bool {
        let held = self.held_modifiers();
        let step = match key {
            _ if held.super_ || held.ctrl || held.alt => None,
            ESCAPE => Some(Step::Cancel),
            TAB => Some(Step::Next { back: held.shift }),
            LEFT | RIGHT => Some(Step::Beside { back: key == LEFT }),
            SPACE | ENTER | KEYPAD_ENTER => Some(Step::Go),
            _ => None,
        };
        match step {
            Some(step) => self.do_step(key, step),
            None if SHIFT.contains(&key) => {}
            None => drop(self.cancel_switch(Reason::Key)),
        }
        step.is_some()
    }
}

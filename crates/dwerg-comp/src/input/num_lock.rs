//! Num Lock when the session starts: as the settings say, or as it was when the last one ended.

use std::path::PathBuf;

use dwerg_settings::keys::NumLock;

use crate::State;

/// Where it is written down.
fn file() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = set("XDG_STATE_HOME").or_else(|| Some(set("HOME")?.join(".local/state")))?;
    Some(folder.join("dwerg/num-lock"))
}

impl State {
    pub(super) fn num_lock_at_start(&mut self) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let on = match self.settings.keyboard.num_lock {
            NumLock::On => true,
            NumLock::Off => false,
            NumLock::Remember => file().and_then(|file| std::fs::read(file).ok()).is_some_and(|was| was == b"on"),
        };
        let mut held = keyboard.modifier_state();
        held.num_lock = on;
        keyboard.set_modifier_state(held);
        keyboard.advertise_modifier_state(self);
        self.input.num_lock = Some(on);
        self.show_leds(keyboard.led_state());
    }

    /// Writes down that it changed. Only of a session with keyboards of its own.
    pub(crate) fn look_at_num_lock(&mut self) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let on = keyboard.modifier_state().num_lock;
        if self.input.num_lock.is_none_or(|before| before == on) {
            return;
        }
        self.input.num_lock = Some(on);
        if self.settings.keyboard.num_lock != NumLock::Remember {
            return;
        }
        let written = file().map(|file| {
            file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            std::fs::write(file, if on { "on" } else { "off" })
        });
        if let Some(Err(error)) = written {
            tracing::warn!(%error, "Num Lock can not be remembered");
        }
    }
}

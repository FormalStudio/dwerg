//! The layouts of the keyboard: which there are, which one is in use, and that of each window.

use dwerg_protocol::server::dwerg_desktop_v1::DwergDesktopV1;
use smithay::input::keyboard::{Layout, XkbConfig};

use crate::State;

/// Where `localectl` writes the layout of the whole system.
const SYSTEM: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";
/// The bar has room for so many letters.
const SHORT: usize = 3;

/// A keymap in XKB's words, each a list with commas. Nothing in it is XKB's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Names {
    layouts: String,
    variants: String,
    options: Option<String>,
}

impl Names {
    /// Of the system's file for X11, `Option "XkbLayout" "es,us"`.
    fn of_system(file: &str) -> Self {
        let mut names = Self::default();
        for line in file.lines() {
            let mut words = line.split('"');
            let is_option = words.next().is_some_and(|word| word.trim() == "Option");
            let (Some(key), Some(value), true) = (words.next(), words.nth(1), is_option) else { continue };
            match key {
                "XkbLayout" => names.layouts = value.into(),
                "XkbVariant" => names.variants = value.into(),
                "XkbOptions" => names.options = Some(value.into()),
                _ => {}
            }
        }
        names
    }
}

impl State {
    /// Takes over layouts, options and the repeating of keys. A keymap that does not compile leaves the one before.
    pub(super) fn set_keymap(&mut self) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let settings = &self.settings.keyboard;
        let rate = if settings.repeat { settings.repeat_rate as i32 } else { 0 };
        let repeats = (rate, settings.repeat_delay as i32);
        if keyboard.repeat_info() != repeats {
            keyboard.change_repeat_info(repeats.0, repeats.1);
        }
        let mut names = Names::default();
        if settings.layouts.is_empty() {
            names = std::fs::read_to_string(SYSTEM).map(|file| Names::of_system(&file)).unwrap_or_default();
        } else {
            let list = |part: fn(&dwerg_settings::keys::KeyboardLayout) -> &str| {
                settings.layouts.iter().map(part).collect::<Vec<_>>().join(",")
            };
            (names.layouts, names.variants) = (list(|of| &of.layout), list(|of| &of.variant));
        }
        if !settings.options.is_empty() {
            names.options = Some(settings.options.join(","));
        }
        if self.input.names.as_ref() == Some(&names) {
            return;
        }
        let config = XkbConfig {
            layout: &names.layouts,
            variant: &names.variants,
            options: names.options.clone(),
            ..XkbConfig::default()
        };
        if let Err(error) = keyboard.set_xkb_config(self, config) {
            tracing::error!(%error, ?names, "there is no such keyboard layout, so the one before stays");
            return;
        }
        self.input.layouts = self.name_layouts(&names);
        self.input.names = Some(names);
        self.input.of_windows.clear();
        self.input.layout = 0;
        self.tell_layouts(true);
    }

    /// The list, and which one is in use.
    pub(crate) fn send_layouts(&self, to: &DwergDesktopV1) {
        for (i, (short, name)) in self.input.layouts.iter().enumerate() {
            to.layout(i as u32, short.clone(), name.clone());
        }
        to.active_layout(self.input.layout);
    }

    /// A short and a long name for each layout of the keymap.
    fn name_layouts(&mut self, names: &Names) -> Vec<(String, String)> {
        let Some(keyboard) = self.seats.keyboard_handle() else { return Vec::new() };
        keyboard.with_xkb_state(self, |context| {
            let Ok(xkb) = context.xkb().lock() else { return Vec::new() };
            let mut short = names.layouts.split(',').filter(|name| !name.is_empty());
            let name = |layout| {
                let name = xkb.layout_name(layout);
                (short.next().unwrap_or(name).chars().take(SHORT).collect(), name.to_owned())
            };
            xkb.layouts().map(name).collect()
        })
    }

    pub(crate) fn layout_in_use(&self) -> u32 {
        self.input.layout
    }

    /// The one so many further in the list, around its end.
    pub(super) fn next_layout(&mut self, by: i64) {
        let count = self.input.layouts.len() as i64;
        if count > 1 {
            self.set_layout((i64::from(self.input.layout) + by).rem_euclid(count) as u32);
        }
    }

    /// Types with this one from now on, unless there is none of that number.
    pub(crate) fn set_layout(&mut self, layout: u32) {
        if layout as usize >= self.input.layouts.len() {
            return;
        }
        if let Some(keyboard) = self.seats.keyboard_handle() {
            keyboard.with_xkb_state(self, |mut context| context.set_layout(Layout(layout)));
        }
        self.look_at_layout();
    }

    /// The keymap has keys of its own that change the layout, with an option such as `grp:alt_shift_toggle`.
    pub(crate) fn look_at_layout(&mut self) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let layout = keyboard.modifier_state().serialized.layout_effective;
        if std::mem::replace(&mut self.input.layout, layout) != layout {
            self.tell_layouts(false);
        }
    }

    /// Another window may be in use, which has its own layout when the settings say so.
    pub(crate) fn layout_follows_window(&mut self) {
        let window = self.desktop.layout().focus();
        let Some(window) = window.filter(|window| self.input.window != Some(*window)) else { return };
        let before = self.input.window.replace(window);
        if !self.settings.keyboard.layout_per_window {
            return self.input.of_windows.clear();
        }
        self.input.of_windows.extend(before.map(|before| (before, self.input.layout)));
        let layout = self.desktop.layout();
        self.input.of_windows.retain(|window, _| layout.window(*window).is_some());
        self.set_layout(self.input.of_windows.get(&window).copied().unwrap_or(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_of_the_system_is_read_from_its_file() {
        let file = "# Written by systemd-localed(8)\nSection \"InputClass\"\n        Identifier \"system-keyboard\"\n\
                    \x20       Option \"XkbLayout\" \"es,us\"\n        Option \"XkbVariant\" \",intl\"\n\
                    #       Option \"XkbLayout\" \"de\"\n        Option \"XkbOptions\" \"caps:escape\"\nEndSection\n";
        let names = Names::of_system(file);
        assert_eq!((&*names.layouts, &*names.variants), ("es,us", ",intl"));
        assert_eq!(names.options.as_deref(), Some("caps:escape"));
        assert_eq!(Names::of_system("nothing \"of\" \"that\""), Names::default());
    }
}

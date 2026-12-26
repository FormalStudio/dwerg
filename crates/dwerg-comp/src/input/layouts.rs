//! The layouts of the keyboard: which there are, which one is in use, and that of each window.

use dwerg_protocol::server::{dwerg_desktop_v1::DwergDesktopV1, dwerg_lock_v1::DwergLockV1};
use dwerg_settings::keys::{KeyboardLayout, KeyboardOption};
use smithay::input::keyboard::{KeyboardHandle, Layout, ModifiersState, XkbConfig, xkb};

use crate::State;

/// Where `localectl` writes the layout of the whole system.
const SYSTEM: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";
/// The bar has room for so many letters.
const SHORT: usize = 3;

/// A keymap in XKB's words. Nothing in it is XKB's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Names {
    /// Each with its variant, which can be empty.
    layouts: Vec<(String, String)>,
    options: Option<String>,
}

impl Names {
    fn of_system() -> Self {
        std::fs::read_to_string(SYSTEM).map(|file| Self::read(&file)).unwrap_or_default()
    }

    /// Of the system's file for X11, `Option "XkbLayout" "es,us"`.
    fn read(file: &str) -> Self {
        let (mut layouts, mut variants, mut options) = ("", "", None);
        // Nothing that XKB is asked for can have a zero in it.
        for line in file.lines().filter(|line| !line.contains('\0')) {
            let mut words = line.split('"');
            let is_option = words.next().is_some_and(|word| word.trim() == "Option");
            let (Some(key), Some(value), true) = (words.next(), words.nth(1), is_option) else { continue };
            match key {
                "XkbLayout" => layouts = value,
                "XkbVariant" => variants = value,
                "XkbOptions" => options = Some(value.to_owned()),
                _ => {}
            }
        }
        let layouts = layouts.split(',').filter(|_| !layouts.is_empty()).map(ToString::to_string);
        let variants = variants.split(',').map(ToString::to_string).chain(std::iter::repeat(String::new()));
        Self { layouts: layouts.zip(variants).collect(), options }
    }

    /// The layouts and the variants, each a list with commas.
    fn lists(&self) -> (String, String) {
        let list = |part: fn(&(String, String)) -> &str| self.layouts.iter().map(part).collect::<Vec<_>>().join(",");
        (list(|of| &of.0), list(|of| &of.1))
    }

    fn compiles(&self) -> bool {
        let (context, (layouts, variants)) = (xkb::Context::new(xkb::CONTEXT_NO_FLAGS), self.lists());
        let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
        xkb::Keymap::new_from_names(&context, "", "", &layouts, &variants, self.options.clone(), flags).is_some()
    }

    /// What is left when each layout that does not exist costs itself only.
    fn those_there(&self) -> Option<Self> {
        let there = |layout: &&(String, String)| {
            let there = Self { layouts: vec![(*layout).clone()], options: self.options.clone() }.compiles();
            if !there {
                tracing::error!(layout = layout.0, variant = layout.1, "there is no such keyboard layout");
            }
            there
        };
        let layouts: Vec<_> = self.layouts.iter().filter(there).cloned().collect();
        (!layouts.is_empty()).then(|| Self { layouts, options: self.options.clone() })
    }

    /// Where the layout is that `before` has at a place.
    fn place(&self, before: &Self, at: u32) -> Option<u32> {
        match before.layouts.get(at as usize) {
            Some(layout) => self.layouts.iter().position(|other| other == layout).map(|at| at as u32),
            None => (self.layouts == before.layouts).then_some(at),
        }
    }
}

impl State {
    /// Takes over layouts, options and the repeating of keys. What is typed with, Caps Lock and Num Lock stay as they are.
    pub(super) fn set_keymap(&mut self) {
        self.reads_by_seat();
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let settings = &self.settings.keyboard;
        let rate = if settings.repeat { settings.repeat_rate as i32 } else { 0 };
        let repeats = (rate, settings.repeat_delay as i32);
        if keyboard.repeat_info() != repeats {
            keyboard.change_repeat_info(repeats.0, repeats.1);
        }
        let options: Vec<_> = settings.options.iter().map(KeyboardOption::as_str).collect();
        let options = (!options.is_empty()).then(|| options.join(","));
        let with_options = |names: Names| Names { options: options.clone().or(names.options), ..names };
        let mut layouts = Vec::new();
        for KeyboardLayout { layout, variant } in &settings.layouts {
            let layout = (layout.clone(), variant.clone());
            if layouts.len() < KeyboardLayout::MOST && !layouts.contains(&layout) {
                layouts.push(layout);
            }
        }
        let asked = Names { layouts, options: None };
        let asked = with_options(if asked.layouts.is_empty() { Names::of_system() } else { asked });
        if self.input.names.as_ref() == Some(&asked) {
            return;
        }
        self.input.names = Some(asked.clone());
        let locks = keyboard.modifier_state();
        let tries = std::iter::once_with(|| Some(asked.clone()))
            .chain(std::iter::once_with(|| asked.those_there()))
            .chain(std::iter::once_with(|| Some(with_options(Names::of_system()))))
            .chain(std::iter::once_with(|| Some(Names::default())));
        let Some(used) = tries.flatten().find(|names| self.load_keymap(&keyboard, names)) else {
            tracing::error!(?asked, "there is no keymap for this, so the one before stays");
            return;
        };
        self.input.layouts = self.name_layouts(&used);
        let before = std::mem::replace(&mut self.input.used, used);
        let used = &self.input.used;
        self.input.of_windows = std::mem::take(&mut self.input.of_windows)
            .into_iter()
            .filter_map(|(window, layout)| Some((window, used.place(&before, layout)?)))
            .collect();
        self.input.before_lock = self.input.before_lock.map(|layout| used.place(&before, layout).unwrap_or(0));
        let layout = used.place(&before, self.input.layout).unwrap_or(0);
        let locks =
            ModifiersState { caps_lock: locks.caps_lock, num_lock: locks.num_lock, ..keyboard.modifier_state() };
        keyboard.set_modifier_state(locks);
        keyboard.with_xkb_state(self, |mut context| context.set_layout(Layout(layout)));
        keyboard.advertise_modifier_state(self);
        self.show_leds(keyboard.led_state());
        self.input.layout = layout;
        self.tell_layouts(true);
    }

    fn load_keymap(&mut self, keyboard: &KeyboardHandle<Self>, names: &Names) -> bool {
        let (layout, variant) = names.lists();
        let options = names.options.clone();
        let config = XkbConfig { layout: &layout, variant: &variant, options, ..XkbConfig::default() };
        keyboard.set_xkb_config(self, config).is_ok()
    }

    /// The list, and which one is in use.
    pub(crate) fn send_layouts(&self, to: &DwergDesktopV1) {
        for (i, (short, name)) in self.input.layouts.iter().enumerate() {
            to.layout(i as u32, short.clone(), name.clone());
        }
        to.active_layout(self.input.layout);
    }

    /// The same for whoever shows the lock.
    pub(crate) fn send_layouts_to_lock(&self, to: &DwergLockV1) {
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
            let mut short = names.layouts.iter().map(|(layout, _)| &**layout);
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

    /// The lock begins with the first layout, whatever was typed with before, and the session goes on with its own.
    pub(crate) fn layout_of_lock(&mut self, locked: bool) {
        if locked {
            self.input.before_lock = Some(self.input.layout);
            self.set_layout(0);
        } else if let Some(layout) = self.input.before_lock.take() {
            self.set_layout(layout);
        }
    }

    /// Another window may be in use, which has its own layout when the settings say so.
    pub(crate) fn layout_follows_window(&mut self) {
        if self.is_locked() {
            return;
        }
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
        let names = Names::read(file);
        assert_eq!(names.lists(), ("es,us".into(), ",intl".into()));
        assert_eq!(names.options.as_deref(), Some("caps:escape"));
        assert_eq!(Names::read("nothing \"of\" \"that\""), Names::default());
    }
}

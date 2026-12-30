//! XKB gives both the legend and the keystroke. Accents absent from this layout travel with a one-key map.

use std::{io::Write, os::fd::AsFd};

use dwerg_settings::{Keyboard, keys::SystemKeyboard};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use xkbcommon::xkb;

use crate::surface::wayland_flush;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Letter(char),
    Shift,
    Erase,
    Return,
    Symbols,
    More,
    Emoji,
    Next,
    Hide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Shift {
    #[default]
    Off,
    Once,
    Locked,
}

impl Shift {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Once,
            Self::Once => Self::Locked,
            Self::Locked => Self::Off,
        }
    }
}

impl Key {
    pub fn alternatives(self) -> Vec<Self> {
        let Self::Letter(letter) = self else { return Vec::new() };
        let more = match letter.to_lowercase().next().unwrap_or(letter) {
            'a' => "áàâäãåæ",
            'c' => "çćč",
            'e' => "éèêëēę",
            'i' => "íìîïī",
            'l' => "ł",
            'r' => "ř",
            'α' => "ά",
            'ε' => "έ",
            'η' => "ή",
            'ι' => "ίϊΐ",
            'ο' => "ό",
            'υ' => "ύϋΰ",
            'ω' => "ώ",
            'е' => "ё",
            'n' => "ñń",
            'o' => "óòôöõøœ",
            's' => "śšß",
            'u' => "úùûüū",
            'y' => "ýÿ",
            'z' => "žźż",
            '?' => "¿",
            '!' => "¡",
            '$' => "€£¥₩₹",
            '-' => "–_−",
            '(' => "[{<",
            ')' => "]}>",
            '/' => "\\|",
            '+' => "=±",
            '&' => "*^~",
            '.' => "…",
            _ => "",
        };
        more.chars()
            .map(|c| Self::Letter(if letter.is_uppercase() { c.to_uppercase().next().unwrap_or(c) } else { c }))
            .collect()
    }
}

#[derive(Clone, Copy)]
struct Letter {
    code: Option<u32>,
    lower: char,
    upper: char,
}

pub(super) struct Layout {
    pub name: String,
    group: u32,
    rows: [Vec<Letter>; 3],
    extra: Vec<Key>,
}

fn layout_name(settings: &Keyboard, at: usize) -> (String, String) {
    settings
        .layouts
        .get(at)
        .map(|name| (name.layout.clone(), name.variant.clone()))
        .or_else(|| SystemKeyboard::of_this().layouts.get(at).cloned())
        .unwrap_or_else(|| ("us".into(), String::new()))
}

const PER_PAGE: usize = 27;

fn character(symbol: xkb::Keysym) -> Option<char> {
    // The XKB dead keys are instructions for a compose state, not Unicode keysyms.
    const MARKS: &str = "\u{300}\u{301}\u{302}\u{303}\u{304}\u{306}\u{307}\u{308}\u{30a}\
        \u{30b}\u{30c}\u{327}\u{328}\u{345}\u{3099}\u{309a}\u{323}\u{309}\u{31b}\u{338}\u{313}\
        \u{314}\u{30f}\u{325}\u{331}\u{32d}\u{330}\u{32e}\u{324}\u{311}\u{326}";
    let code = symbol.raw();
    if (0xfe50..=0xfe6e).contains(&code) {
        return MARKS.chars().nth((code - 0xfe50) as usize);
    }
    char::from_u32(xkb::keysym_to_utf32(symbol)).filter(|c| !c.is_control())
}

impl Layout {
    pub fn new(settings: &Keyboard, at: usize) -> Self {
        let (name, variant) = layout_name(settings, at);
        let options = if settings.layouts.is_empty() {
            SystemKeyboard::of_this().options
        } else {
            Some(settings.options.iter().map(|option| option.as_str()).collect::<Vec<_>>().join(","))
        };
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(&context, "", "", &name, &variant, options, xkb::KEYMAP_COMPILE_NO_FLAGS);
        let row = |(first, fallback): (u32, &str)| {
            let mut letters = Vec::new();
            for index in 0..if first == 16 { 12 } else { 11 } {
                let code = first + index;
                let symbol = |level| {
                    let keys = map.as_ref()?.key_get_syms_by_level((code + 8).into(), 0, level);
                    char::from_u32(xkb::keysym_to_utf32(*keys.first()?)).filter(|c| !c.is_control())
                };
                if let Some(lower) = symbol(0).filter(|c| c.is_alphabetic() || c.is_numeric()) {
                    letters.push(Letter { code: Some(code), lower, upper: symbol(1).unwrap_or(lower) });
                }
            }
            if letters.len() < 5 {
                return fallback
                    .chars()
                    .map(|lower| Letter { code: None, lower, upper: lower.to_ascii_uppercase() })
                    .collect();
            }
            letters
        };
        let rows = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")].map(row);
        let mut layout = Self { name: name.to_uppercase(), group: at as u32, rows, extra: Vec::new() };
        let mut seen = std::collections::BTreeSet::new();
        let mut alternatives = Vec::new();
        for (shift, symbols) in [(Shift::Off, false), (Shift::Once, false), (Shift::Off, true)] {
            for key in layout.rows(shift, symbols).into_iter().flatten() {
                if let Key::Letter(c) = key {
                    seen.insert(c);
                    alternatives.extend(key.alternatives());
                }
            }
        }
        // Number row, the keys beside Return and the extra ISO key are language keys too.
        if let Some(map) = map {
            for code in (2_u32..=13).chain(16..=27).chain(30..=41).chain(43..=53).chain([86, 89, 124]) {
                let key = (code + 8_u32).into();
                for level in 0..map.num_levels_for_key(key, 0) {
                    for &symbol in map.key_get_syms_by_level(key, 0, level) {
                        if let Some(c) = character(symbol)
                            && seen.insert(c)
                        {
                            layout.extra.push(Key::Letter(c));
                        }
                    }
                }
            }
        }
        for key in alternatives {
            if let Key::Letter(c) = key
                && seen.insert(c)
            {
                layout.extra.push(key);
            }
        }
        layout
    }

    pub fn rows(&self, shift: Shift, symbols: bool) -> [Vec<Key>; 4] {
        use Key::{Emoji, Erase, Hide, Letter, Next, Return, Shift as ShiftKey, Symbols};
        let [first, second, mut third]: [Vec<Key>; 3] = if symbols {
            ["1234567890", "@#$%&-+()", "!?/:;\"'"].map(|s| s.chars().map(Letter).collect())
        } else {
            self.rows
                .each_ref()
                .map(|line| line.iter().map(|k| Letter(if shift == Shift::Off { k.lower } else { k.upper })).collect())
        };
        if !symbols {
            third.insert(0, ShiftKey);
        }
        third.push(Erase);
        [first, second, third, vec![Symbols, Next, Emoji, Letter(','), Letter(' '), Letter('.'), Return, Hide]]
    }

    pub fn pages(&self) -> usize {
        1 + self.extra.len().div_ceil(PER_PAGE)
    }

    pub fn symbols(&self, page: usize) -> [Vec<Key>; 4] {
        let mut rows = self.rows(Shift::Off, true);
        if page > 0 {
            let mut letters = self.extra.iter().skip((page - 1) * PER_PAGE).copied();
            for (row, count) in rows.iter_mut().zip([10, 9, 8]) {
                *row = letters.by_ref().take(count).collect();
            }
            rows[2].push(Key::Erase);
        }
        rows[2].insert(0, Key::More);
        rows
    }

    fn stroke(&self, key: Key) -> Option<(u32, bool)> {
        match key {
            Key::Erase => Some((14, false)),
            Key::Return => Some((28, false)),
            Key::Letter(' ') => Some((57, false)),
            Key::Letter(c) => self
                .rows
                .iter()
                .flatten()
                .find(|k| k.lower == c || k.upper == c)
                .and_then(|k| Some((k.code?, k.lower != c))),
            _ => None,
        }
    }
}

pub(super) struct Device {
    keyboard: ZwpVirtualKeyboardV1,
    map: Option<Option<char>>,
}

impl Drop for Device {
    fn drop(&mut self) {
        self.keyboard.destroy();
    }
}

impl Device {
    pub fn new(keyboard: ZwpVirtualKeyboardV1) -> Self {
        Self { keyboard, map: None }
    }

    pub fn tap(&mut self, layout: &Layout, key: Key) -> std::io::Result<()> {
        let (code, shift, symbol) = match (layout.stroke(key), key) {
            (Some((code, shift)), _) => (code, shift, None),
            (None, Key::Letter(c)) => (30, false, Some(c)),
            _ => return Ok(()),
        };
        if self.map != Some(symbol) {
            let mut file = tempfile::tempfile()?;
            let text = symbol.map_or_else(String::new, |c| format!(
                "xkb_keymap {{ xkb_keycodes {{ minimum=8; maximum=255; <K>=38; }}; xkb_types {{ include \"complete\" }}; \
                 xkb_compat {{ include \"complete\" }}; xkb_symbols {{ key <K> {{ [ U{:04X} ] }}; }}; }};",c as u32));
            file.write_all(text.as_bytes())?;
            file.write_all(&[0])?;
            self.keyboard.keymap(u32::from(symbol.is_some()), file.as_fd(), text.len() as u32 + 1);
            self.map = Some(symbol);
        }
        self.keyboard.modifiers(shift.into(), 0, 0, if symbol.is_none() { layout.group } else { 0 });
        self.keyboard.key(0, code, 1);
        self.keyboard.key(0, code, 0);
        if shift {
            self.keyboard.modifiers(0, 0, 0, layout.group);
        }
        wayland_flush(&self.keyboard);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_printable_level_and_composed_letters_are_reachable_without_a_preview() {
        for (name, needed) in [
            ("pl", "łŁ"),
            ("cz", "ěř"),
            ("ru", "ёЁ"),
            ("gr", "άέήί"),
            ("in", "्"),
            ("th", "่้๊๋"),
            ("us", "éÉ"),
            ("jp", "\\|"),
        ] {
            let keyboard = Keyboard { layouts: vec![name.to_owned().try_into().unwrap()], ..Keyboard::default() };
            let layout = Layout::new(&keyboard, 0);
            let mut keys = Vec::new();
            for shift in [Shift::Off, Shift::Once] {
                keys.extend(layout.rows(shift, false).into_iter().flatten());
            }
            for page in 0..layout.pages() {
                keys.extend(layout.symbols(page).into_iter().flatten());
            }
            let check = |c| assert!(keys.contains(&Key::Letter(c)), "{name} lacks {c:?}");
            needed.chars().for_each(check);
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let map =
                xkb::Keymap::new_from_names(&context, "", "", name, "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap();
            for code in (10_u32..=21).chain(24..=35).chain(38..=49).chain(51..=61).chain([94, 97, 132]) {
                for level in 0..map.num_levels_for_key(code.into(), 0) {
                    map.key_get_syms_by_level(code.into(), 0, level)
                        .iter()
                        .copied()
                        .filter_map(character)
                        .for_each(check);
                }
            }
        }
    }

    #[test]
    fn layout_gives_the_physical_key_and_its_shifted_legend() {
        let keyboard = Keyboard {
            layouts: vec!["us".to_owned().try_into().unwrap(), "fr".to_owned().try_into().unwrap()],
            ..Keyboard::default()
        };
        let french = Layout::new(&keyboard, 1);
        assert_eq!(french.rows(Shift::Off, false)[0][0], Key::Letter('a'));
        assert_eq!(french.stroke(Key::Letter('A')), Some((16, true)));
        assert_eq!(Layout::new(&keyboard, 0).stroke(Key::Letter('a')), Some((30, false)));
        assert_eq!(Shift::Off.next().next(), Shift::Locked);
        assert_eq!(Shift::Locked.next(), Shift::Off);
        assert!(Key::Letter('E').alternatives().contains(&Key::Letter('É')));
        assert_eq!(french.rows(Shift::Off, true)[0][0], Key::Letter('1'));
    }
}

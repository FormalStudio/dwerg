//! Which key of the keyboard a shortcut means.
//!
//! A shortcut names a symbol. In each layout it is on another key, or on none: then it is the key that has it in one of the
//! other layouts, and at last in the American one, so that Super+Q works while Greek is typed. That is found out once for
//! each keymap and not with each press.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use dwerg_settings::{
    Action, Keys,
    keys::{Bound, Command, Modifiers, Scope, Shortcut},
};
use smithay::input::keyboard::{Keysym, xkb};

use crate::seat::XKB_KEYS;

/// `KEY_GRAVE` of `linux/input-event-codes.h`, which is above Tab on every keyboard.
const ABOVE_TAB: u32 = 41;

/// What a key does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Does {
    Action(Action),
    Command(Command),
}

impl Does {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Action(action) => action.scope(),
            Self::Command(_) => Scope::Any,
        }
    }
}

/// One of the two Super keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Super {
    Left,
    Right,
}

/// What each key does in one layout. Keys have their numbers from `linux/input-event-codes.h`.
#[derive(Debug, Default)]
struct Layout {
    keys: HashMap<(u32, Modifiers), Vec<Does>>,
    supers: BTreeMap<u32, Super>,
    symbols: Symbols,
}

/// The same for each layout of a keymap.
#[derive(Debug, Default)]
pub(super) struct Bindings {
    layouts: Vec<Layout>,
    /// What each key has without Shift, in all layouts.
    symbols: HashMap<u32, BTreeSet<Keysym>>,
    /// The keys that write in one of the layouts, whatever it takes.
    letters: HashSet<u32>,
}

/// The keys that have a symbol, and whether it takes Shift to get it.
type Symbols = HashMap<Keysym, (bool, Vec<u32>)>;

impl Bindings {
    pub fn new(keymap: &xkb::Keymap, keys: &Keys) -> Self {
        let bindings: Vec<_> =
            keys.bindings().filter_map(|(shortcut, bound)| Some((wanted(shortcut)?, bound))).collect();
        let mut layouts: Vec<_> = (0..keymap.num_layouts()).map(|layout| symbols(keymap, layout)).collect();
        let is_there = |(wanted, _): &(Wanted, Bound<'_>)| match wanted.key {
            Key::Symbol(sym) => layouts.iter().any(|symbols| symbols.contains_key(&sym)),
            Key::AboveTab => true,
        };
        let count = layouts.len();
        if !bindings.iter().all(is_there) {
            layouts.extend(american().map(|american| symbols(&american, 0)));
        }
        let of = |own: usize| {
            let mut layout = Layout { symbols: layouts[own].clone(), ..Layout::default() };
            for (name, side) in [(Keysym::Super_L, Super::Left), (Keysym::Super_R, Super::Right)] {
                let keys = layouts[own].get(&name).into_iter().flat_map(|(_, keys)| keys);
                layout.supers.extend(keys.map(|key| (*key, side)));
            }
            let mut missing = Vec::new();
            for (wanted, bound) in &bindings {
                match wanted.on(&layouts[own]) {
                    Some(places) => layout.bind(&places, bound),
                    None => missing.push((wanted, bound)),
                }
            }
            // After all others, since what is written on a key counts before what is on it elsewhere.
            for (wanted, bound) in missing {
                match layouts.iter().find_map(|symbols| wanted.on(symbols)) {
                    Some(places) => layout.bind(&places, bound),
                    None => tracing::info!(symbol = ?wanted.key, ?bound, "no key for this shortcut"),
                }
            }
            layout
        };
        let layouts: Vec<_> = (0..count).map(of).collect();
        let mut symbols: HashMap<_, BTreeSet<_>> = HashMap::new();
        for layout in &layouts {
            for sym in layout.symbols.keys() {
                for key in layout.unshifted(*sym) {
                    symbols.entry(*key).or_default().insert(*sym);
                }
            }
        }
        Self { layouts, symbols, letters: letters(keymap) }
    }

    /// What a key does in a layout on a workspace of this scope, with these held.
    pub fn find(&self, layout: u32, key: u32, held: Modifiers, scope: Scope) -> Option<&Does> {
        let all = self.layouts.get(layout as usize)?.keys.get(&(key, held))?;
        all.iter().find(|does| does.scope().meets(scope))
    }

    /// Whether a symbol with these held does something, on whichever layout and workspace.
    pub fn has(&self, sym: Keysym, held: Modifiers) -> bool {
        self.layouts
            .iter()
            .any(|layout| layout.unshifted(sym).iter().any(|key| layout.keys.contains_key(&(*key, held))))
    }

    /// What a key has without Shift, in any of the layouts.
    pub fn symbols_of(&self, key: u32) -> impl Iterator<Item = Keysym> {
        self.symbols.get(&key).into_iter().flatten().copied()
    }

    /// Whether a symbol writes, or is on a key that does in one of the layouts.
    pub fn is_on_a_letter(&self, sym: Keysym) -> bool {
        let on = self.layouts.iter().flat_map(|layout| layout.unshifted(sym));
        writes(sym) || on.into_iter().any(|key| self.letters.contains(key))
    }

    /// Which Super key this is, if it is one.
    pub fn is_super(&self, layout: u32, key: u32) -> Option<Super> {
        self.layouts.get(layout as usize)?.supers.get(&key).copied()
    }
}

impl Layout {
    /// The keys that have a symbol without Shift. On the keypad with it as well, where it is Num Lock.
    fn unshifted(&self, sym: Keysym) -> &[u32] {
        let there = self.symbols.get(&sym).filter(|(shifted, _)| !shifted || sym.is_keypad_key());
        there.map_or(&[], |(_, keys)| keys)
    }

    fn bind(&mut self, places: &BTreeSet<(u32, Modifiers)>, bound: &Bound<'_>) {
        let does = match bound {
            Bound::To(action) => Does::Action(*action),
            Bound::Command(command) => Does::Command((*command).clone()),
        };
        for place in places {
            let there = self.keys.entry(*place).or_default();
            if there.iter().any(|other| other.scope().meets(does.scope())) {
                tracing::debug!(?place, ?does, "another binding has this shortcut");
            } else {
                there.push(does.clone());
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Key {
    Symbol(Keysym),
    AboveTab,
}

struct Wanted {
    key: Key,
    held: Modifiers,
}

impl Wanted {
    fn on(&self, symbols: &Symbols) -> Option<BTreeSet<(u32, Modifiers)>> {
        let Key::Symbol(sym) = self.key else { return Some([(ABOVE_TAB, self.held)].into()) };
        let (shifted, keys) = symbols.get(&sym)?;
        // A digit is meant as the key it is on, also where it takes Shift, as in France. On the keypad it is Num Lock.
        let raw = sym.raw();
        let as_key = (Keysym::_0.raw()..=Keysym::_9.raw()).contains(&raw) || sym.is_keypad_key();
        let shift = self.held.shift || *shifted && !as_key;
        Some(keys.iter().map(|key| (*key, Modifiers { shift, ..self.held })).collect())
    }
}

fn wanted(shortcut: Shortcut) -> Option<Wanted> {
    let Shortcut { modifiers: held, key } = shortcut;
    if key == Shortcut::ABOVE_TAB {
        return Some(Wanted { key: Key::AboveTab, held });
    }
    let mut chars = key.chars();
    let sym = match (chars.next(), chars.next()) {
        // Shift is a word of its own in a shortcut.
        (Some(one), None) => xkb::utf32_to_keysym(one.to_lowercase().next().unwrap_or(one).into()),
        _ => {
            let exact = xkb::keysym_from_name(&key, xkb::KEYSYM_NO_FLAGS);
            if exact == Keysym::NoSymbol { xkb::keysym_from_name(&key, xkb::KEYSYM_CASE_INSENSITIVE) } else { exact }
        }
    };
    if sym == Keysym::NoSymbol {
        tracing::warn!(key, "there is no key of this name");
        return None;
    }
    Some(Wanted { key: Key::Symbol(sym), held })
}

fn symbols(keymap: &xkb::Keymap, layout: u32) -> Symbols {
    let mut found = Symbols::new();
    for shifted in [false, true] {
        for code in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
            let Some(key) = code.checked_sub(XKB_KEYS) else { continue };
            for sym in keymap.key_get_syms_by_level(code.into(), layout, shifted.into()) {
                let (with, keys) = found.entry(*sym).or_insert((shifted, Vec::new()));
                if *with == shifted && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
    }
    found
}

/// Whether a symbol has a part in writing. Enter and Tab do, and so does an accent that waits for its letter.
fn writes(sym: Keysym) -> bool {
    let is_in = |first: Keysym, last: Keysym| (first.raw()..=last.raw()).contains(&sym.raw());
    is_in(Keysym::dead_grave, Keysym::dead_longsolidusoverlay)
        || is_in(Keysym::ch, Keysym::C_H)
        || is_in(Keysym::braille_dot_1, Keysym::braille_dot_10)
        || matches!(sym, Keysym::Multi_key | Keysym::ISO_Left_Tab)
        || xkb::keysym_to_utf32(sym) != 0
}

fn letters(keymap: &xkb::Keymap) -> HashSet<u32> {
    let codes = keymap.min_keycode().raw()..=keymap.max_keycode().raw();
    let is_letter = |code: &u32| {
        (0..keymap.num_layouts_for_key((*code).into())).any(|layout| {
            let levels = 0..keymap.num_levels_for_key((*code).into(), layout);
            levels
                .into_iter()
                .any(|level| keymap.key_get_syms_by_level((*code).into(), layout, level).iter().any(|sym| writes(*sym)))
        })
    };
    codes.filter(is_letter).filter_map(|code| code.checked_sub(XKB_KEYS)).collect()
}

fn american() -> Option<xkb::Keymap> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    xkb::Keymap::new_from_names(&context, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
}

#[cfg(test)]
mod tests {
    use dwerg_settings::{Origin, Settings};

    use super::*;

    /// From `linux/input-event-codes.h`.
    const Q: u32 = 16;
    const ONE: u32 = 2;
    const ZERO: u32 = 11;
    const SEMICOLON: u32 = 39;
    const LEFT_BRACE: u32 = 26;
    const DOT: u32 = 52;
    const KEYPAD_7: u32 = 71;
    const LEFT: u32 = 105;
    const TAB: u32 = 15;
    const CAPS: u32 = 58;

    fn bindings(layouts: &str, options: &str, keys: &str) -> Bindings {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
        let keymap = xkb::Keymap::new_from_names(&context, "", "", layouts, "", Some(options.into()), flags).unwrap();
        let layer = (Origin::User, format!("[keys]\n{keys}"));
        let (settings, mistakes) = Settings::from_layers([layer], &Settings::default());
        assert_eq!(mistakes, []);
        Bindings::new(&keymap, &settings.keys)
    }

    fn held(names: &str) -> Modifiers {
        format!("{names}x").parse::<Shortcut>().unwrap().modifiers
    }

    fn name(bindings: &Bindings, layout: u32, with: &str, key: u32, scope: Scope) -> &'static str {
        match bindings.find(layout, key, held(with), scope) {
            Some(Does::Action(action)) => action.name(),
            Some(Does::Command(_)) => "a command",
            None => "",
        }
    }

    #[test]
    fn a_shortcut_is_the_key_with_its_symbol_in_each_layout_and_else_the_american_one() {
        let keys = "close = [\"Super+q\"]\nclipboard = [\"Super+ñ\"]\nfullscreen = [\"Super+[\"]";
        // Spanish, French, and Greek, which has no Latin letters at all.
        let of = bindings("es,fr,gr", "", keys);
        let free = |layout, with, key| name(&of, layout, with, key, Scope::Free);
        assert_eq!((free(0, "Super+", Q), free(1, "Super+", Q), free(1, "Super+", 30)), ("close", "apps", "close"));
        assert_eq!(free(2, "Super+", Q), "close", "by the first layout that has it");
        assert_eq!(free(0, "Super+", SEMICOLON), "clipboard");
        assert_eq!(free(0, "Super+", LEFT_BRACE), "fullscreen", "it takes AltGr in Spanish, so by the American one");
        // On a French keyboard digits take Shift, and a key is one all the same.
        assert_eq!((free(0, "Super+", ONE), free(1, "Super+", ONE)), ("workspace-1", "workspace-1"));
        assert_eq!(free(1, "Super+Shift+", ONE), "to-workspace-1");
        // Equals is on Shift and zero in Spanish.
        assert_eq!((free(0, "Super+Alt+Shift+", ZERO), free(0, "Super+Alt+", ZERO)), ("zoom-in", ""));
        assert_eq!(free(0, "Super+", KEYPAD_7), "tile-top-left");
        assert_eq!((free(0, "Super+", ABOVE_TAB), free(0, "Super+", TAB)), ("switch-windows-of-app", "super-tab"));
        assert_eq!((free(0, "Super+", DOT), free(0, "", Q)), ("emoji", ""));
    }

    /// What is wrong is refused where it is read, and nothing that is taken ends the process.
    #[test]
    fn any_text_can_be_a_shortcut_in_the_file() {
        const PARTS: [&str; 20] = [
            "Super",
            "ctrl",
            "+",
            "+",
            "a",
            "Left",
            "KP_7",
            "AboveTab",
            "\0",
            "\n",
            " ",
            "ñ",
            "ß",
            "İ",
            "\u{10ffff}",
            "_",
            "U",
            "0x",
            "1",
            "€",
        ];
        // Knuth's numbers for a row that is the same each time.
        let mut random = 1_u64;
        let mut next = |below: usize| {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (random >> 33) as usize % below
        };
        let any = (0..3000).map(|_| (0..next(6)).map(|_| PARTS[next(PARTS.len())]).collect::<String>());
        let (right, wrong): (Vec<_>, Vec<_>) = any.partition(|text| text.parse::<Shortcut>().is_ok());
        assert!(right.len() > 300 && wrong.iter().any(|text| text.contains('\0')), "{}", right.len());
        assert!(right.iter().all(|text| !text.contains('\0')));
        let quoted = |text: &String| {
            let escaped = text.chars().map(|c| format!("\\U{:08x}", u32::from(c)));
            format!("\"{}\"", escaped.collect::<String>())
        };
        bindings("us", "", &format!("emoji = [{}]", right.iter().map(quoted).collect::<Vec<_>>().join(", ")));
    }

    #[test]
    fn one_shortcut_means_one_thing_among_free_windows_and_another_among_tiles() {
        let of = bindings("us", "", "");
        assert_eq!(name(&of, 0, "Super+", LEFT, Scope::Free), "tile-left");
        assert_eq!(name(&of, 0, "Super+", LEFT, Scope::Tiled), "focus-left");
        assert_eq!(name(&of, 0, "Super+Shift+", LEFT, Scope::Tiled), "move-left");
    }

    #[test]
    fn the_first_of_two_has_the_shortcut_and_super_may_be_another_key() {
        let of = bindings("us", "caps:super", "emoji = [\"Super+Left\"]\ntile-left = [\"Super+w\"]");
        for scope in [Scope::Free, Scope::Tiled] {
            assert_eq!(name(&of, 0, "Super+", LEFT, scope), "emoji", "{scope:?}");
        }
        assert_eq!(of.is_super(0, CAPS), Some(Super::Left));
        assert_eq!((of.is_super(0, 126), of.is_super(0, Q)), (Some(Super::Right), None));
    }
}

//! GNOME's shortcuts in the words of the table of keys.

use toml::{Table, Value};

use super::{Command, Modifiers, Shortcut, table::Row};

/// Where GNOME has the shortcuts of a row.
#[derive(Clone, Copy)]
pub(super) struct Gnome {
    /// Its names for them.
    pub names: &'static [&'static str],
    how: How,
}

/// What of them is the row's.
#[derive(Clone, Copy)]
enum How {
    /// All.
    Whole,
    /// All, and besides them these keys, of which GNOME has nothing.
    Beside(&'static [&'static str]),
    /// All of the first name, and the keys that a keyboard has for it, which are under the second one.
    Fixed,
    /// This one, if it is there.
    Only(&'static str),
    /// All but this one.
    Without(&'static str),
    /// Nothing. They stand for something else as well.
    Apart,
}

impl Gnome {
    pub const NONE: Self = Self::apart(&[]);

    pub const fn whole(names: &'static [&'static str]) -> Self {
        Self { names, how: How::Whole }
    }

    pub const fn beside(names: &'static [&'static str], keys: &'static [&'static str]) -> Self {
        Self { names, how: How::Beside(keys) }
    }

    pub const fn fixed(names: &'static [&'static str]) -> Self {
        Self { names, how: How::Fixed }
    }

    pub const fn only(names: &'static [&'static str], key: &'static str) -> Self {
        Self { names, how: How::Only(key) }
    }

    pub const fn without(names: &'static [&'static str], key: &'static str) -> Self {
        Self { names, how: How::Without(key) }
    }

    pub const fn apart(names: &'static [&'static str]) -> Self {
        Self { names, how: How::Apart }
    }
}

/// The shortcuts of a row from what is set under its names, or nothing if one of them can not be had.
pub(super) fn shortcuts(row: &Row, said: &[Option<&Value>]) -> Option<Value> {
    let of = |at: usize| said.get(at).copied().flatten().map(accelerators);
    let own = |keys: &[&str]| keys.iter().filter_map(|key| key.parse().ok()).collect::<Vec<Shortcut>>();
    let mut keys = match row.gnome.how {
        How::Whole => of(0)??,
        How::Beside(others) => [of(0)??, own(others)].concat(),
        How::Fixed => {
            [of(0).unwrap_or_else(|| Some(Vec::new()))?, of(1).unwrap_or_else(|| Some(own(row.keys)))?].concat()
        }
        How::Only(key) => of(0)??.into_iter().filter(|one| one.to_string() == key).collect(),
        How::Without(key) => of(0)??.into_iter().filter(|one| one.to_string() != key).collect(),
        How::Apart => return None,
    };
    let mut seen = std::collections::BTreeSet::new();
    keys.retain(|key| seen.insert(key.clone()));
    Some(keys.iter().map(ToString::to_string).collect::<Vec<_>>().into())
}

fn accelerators(list: &Value) -> Option<Vec<Shortcut>> {
    let texts = list.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
    texts.into_iter().filter(|text| !["", "disabled"].contains(text)).map(accelerator).collect()
}

/// A shortcut as GTK writes it: `<Super><Shift>Left`.
fn accelerator(text: &str) -> Option<Shortcut> {
    let (mut modifiers, mut key) = (Modifiers::default(), text);
    while let Some((name, rest)) = key.strip_prefix('<').and_then(|rest| rest.split_once('>')) {
        let held = match &*name.to_ascii_lowercase() {
            "super" | "mod4" => &mut modifiers.super_,
            "control" | "ctrl" | "ctl" | "primary" => &mut modifiers.ctrl,
            "alt" | "mod1" => &mut modifiers.alt,
            "shift" | "shft" => &mut modifiers.shift,
            _ => return None,
        };
        *held = true;
        key = rest;
    }
    let mut chars = key.chars();
    let key = match (key, chars.next(), chars.next()) {
        ("Above_Tab", ..) => Shortcut::ABOVE_TAB.to_owned(),
        // GTK takes a letter for its small one.
        (_, Some(letter), None) => letter.to_lowercase().collect(),
        // The number of a key, which has no name here.
        _ if key.starts_with("0x") => return None,
        _ => key.to_owned(),
    };
    let shortcut = Shortcut { modifiers, key };
    // Only what can be read back is one.
    shortcut.to_string().parse().ok().filter(|read| *read == shortcut)
}

/// One of `keys.command`, if the shortcut and the command can both be had.
pub(crate) fn command(name: Option<&Value>, binding: Option<&Value>, command: Option<&Value>) -> Option<Value> {
    let command: Command = command?.as_str()?.to_owned().try_into().ok()?;
    let shortcut = accelerator(binding?.as_str()?)?;
    if command.legacy_picker(&shortcut) {
        return None;
    }
    let mut table = Table::new();
    if let Some(name) = name.and_then(Value::as_str).filter(|name| !name.is_empty()) {
        table.insert("name".into(), name.into());
    }
    table.insert("shortcut".into(), shortcut.to_string().into());
    table.insert("command".into(), String::from(command).into());
    Some(table.into())
}

/// What the left or the right Super does alone, from GNOME's `overlay-key`.
pub(super) fn super_tap(right: bool, said: &[Option<&Value>]) -> Option<Value> {
    let tap = match (said[0]?.as_str()?, right) {
        ("Super" | "Super_L", false) | ("Super_R", true) => "overview",
        ("" | "Super_R", false) | ("Super_L", true) => super::NONE,
        _ => return None,
    };
    Some(tap.into())
}

/// The layouts among GNOME's input sources, as many as can be in use. The others are input methods.
pub(crate) fn layouts(sources: &Value) -> Vec<Value> {
    let layout = |source: &Value| match source.as_array()?.as_slice() {
        [kind, name] if kind.as_str() == Some("xkb") => Some(match name.as_str()?.split_once('+') {
            Some((layout, variant)) => format!("{layout}({variant})").into(),
            None => name.clone(),
        }),
        _ => None,
    };
    sources.as_array().into_iter().flatten().filter_map(layout).take(super::KeyboardLayout::MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_of_gtks_is_one_here_or_none() {
        for (text, wanted) in [
            ("<Super><Shift>Left", Some("Super+Shift+Left")),
            ("<Primary><Alt>F1", Some("Ctrl+Alt+F1")),
            ("<Ctrl><Shift><Alt>R", Some("Ctrl+Alt+Shift+r")),
            ("<control><SUPER>Above_Tab", Some("Super+Ctrl+AboveTab")),
            ("<Mod4>plus", Some("Super+plus")),
            ("<Super>+", Some("Super++")),
            ("XF86AudioPlay", Some("XF86AudioPlay")),
            ("<Hyper>a", None),
            ("<Super>0x29", None),
            ("<Super>", None),
            ("<Super", None),
            ("Super", None),
        ] {
            assert_eq!(accelerator(text).map(|key| key.to_string()).as_deref(), wanted, "{text}");
        }
    }
}

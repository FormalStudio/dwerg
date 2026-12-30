//! The layout of a program that types, as every app can read it.
//!
//! xkbcommon writes a layout without what no key of it uses. `xkbcomp`, which Xwayland reads layouts with, then leaves out
//! the whole section, and Xwayland refuses the layout and goes on with the one before: it wants virtual modifiers and a
//! compatibility map of each. It also knows no name of a key with more than four characters.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Write as _},
    os::{fd::AsFd as _, unix::fs::FileExt as _},
};

use rustix::fs::{MemfdFlags, memfd_create};
use smithay::{
    input::keyboard::KeymapFile,
    reexports::wayland_server::protocol::wl_keyboard::{KeymapFormat, WlKeyboard},
};

/// The most characters in the name of a key in X11.
const NAME: usize = 4;

/// Gives an app the layout.
pub(super) fn send(layout: &KeymapFile, to: &WlKeyboard) -> io::Result<()> {
    let mut text = Ok(String::new());
    layout.with_fd(true, |fd, size| text = fd.try_clone_to_owned().and_then(|fd| read(&File::from(fd), size)))?;
    let Some(text) = complete(&text?) else { return layout.send(to) };
    let mut file = File::from(memfd_create("dwerg-layout", MemfdFlags::CLOEXEC)?);
    file.write_all(text.as_bytes())?;
    file.write_all(&[0])?;
    to.keymap(KeymapFormat::XkbV1, file.as_fd(), text.len() as u32 + 1);
    Ok(())
}

/// The text of a file that ends with a zero.
fn read(file: &File, size: usize) -> io::Result<String> {
    let mut text = vec![0; size.saturating_sub(1)];
    file.read_exact_at(&mut text, 0)?;
    String::from_utf8(text).map_err(io::Error::other)
}

/// A layout that xkbcommon wrote, with what Xwayland needs besides, or none when it has all of that.
fn complete(text: &str) -> Option<String> {
    let says = |what: &str| text.lines().any(|line| line.trim_start().starts_with(what));
    let mut more = String::new();
    if !says("virtual_modifiers ") {
        more.push_str("\tvirtual_modifiers NumLock;\n");
    }
    if !says("interpret ") {
        // No key has this symbol, so it changes none.
        more.push_str("\tinterpret VoidSymbol+AnyOfOrNone(all) { action= NoAction(); };\n");
    }
    let names = short_names(text);
    if more.is_empty() && names.is_empty() {
        return None;
    }
    let section = text.find("\nxkb_compatibility")? + 1;
    let (before, after) = text.split_at(section + text[section..].find('\n')? + 1);
    let mut whole = String::with_capacity(text.len() + more.len());
    for part in [before, &more, after] {
        let mut rest = part;
        while let Some((name, at)) = next_name(rest) {
            whole.push_str(&rest[..at]);
            whole.push_str(names.get(name).map_or(name, String::as_str));
            rest = &rest[at + name.len()..];
        }
        whole.push_str(rest);
    }
    Some(whole)
}

/// The next name of a key and where it begins.
fn next_name(text: &str) -> Option<(&str, usize)> {
    let at = text.find('<')? + 1;
    Some((&text[at..at + text[at..].find('>')?], at))
}

/// Another name for each that is too long.
fn short_names(text: &str) -> BTreeMap<&str, String> {
    let mut names = BTreeSet::new();
    let mut rest = text;
    while let Some((name, at)) = next_name(rest) {
        names.insert(name);
        rest = &rest[at + name.len()..];
    }
    let mut free = (0..).map(|number| format!("~{number:03x}")).filter(|name| !names.contains(name.as_str()));
    names.iter().filter(|name| name.len() > NAME).filter_map(|name| Some((*name, free.next()?))).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use smithay::input::keyboard::xkb;

    use super::*;

    fn written(text: &str) -> String {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
        xkb::Keymap::new_from_string(&context, text.to_owned(), format, flags).unwrap().get_as_string(format)
    }

    #[test]
    fn a_layout_gets_what_it_lacks_and_stays_the_same_for_xkbcommon() {
        let complete_ones = "xkb_types { include \"complete\" }; xkb_compat { include \"complete\" };";
        for (sections, name) in [(complete_ones, "K"), ("", "K"), (complete_ones, "LONG"), ("", "A_LONG_NAME")] {
            let text = written(&format!(
                "xkb_keymap {{ xkb_keycodes {{ <~000> = 40; <{name}> = 38; <LONGER> = 39; }}; {sections} \
                 xkb_symbols {{ key <{name}> {{ [ eacute ] }}; key <LONGER> {{ [ U1F600 ] }}; }}; }};"
            ));
            let whole = complete(&text).unwrap();
            assert!(["\tvirtual_modifiers ", "\tinterpret "].iter().all(|part| whole.contains(part)), "{whole}");
            assert!(short_names(&whole).is_empty(), "{whole}");
            assert_eq!(complete(&whole), None);
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
            let layout = xkb::Keymap::new_from_string(&context, whole, format, flags).unwrap();
            let symbols = [38_u32, 39].map(|key| layout.key_get_syms_by_level(key.into(), 0, 0)[0].raw());
            assert_eq!(symbols, [0xe9, 0x0101_f600]);
            assert!(layout.key_repeats(38_u32.into()));
        }
    }

    #[test]
    fn a_whole_layout_is_handed_on_as_it_is() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
        let layout = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, flags).unwrap();
        assert_eq!(complete(&layout.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)), None);
    }
}

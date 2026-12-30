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

/// A layout that xkbcommon wrote, with what Xwayland needs besides, or none when it has all of that or cannot be given it.
fn complete(text: &str) -> Option<String> {
    let parts = parts(text)?;
    let says = |what: &str| {
        // `interpret.repeat` sets what the others begin with and is none itself.
        parts.windows(2).any(|two| two[0].1 == Part::Word(what) && two[1].1 != Part::Sign('.'))
    };
    let mut more = String::new();
    if !says("virtual_modifiers") {
        more.push_str("\n\tvirtual_modifiers NumLock;");
    }
    if !says("interpret") {
        // No key has this symbol, so it changes none.
        more.push_str("\n\tinterpret VoidSymbol+AnyOfOrNone(all) { action= NoAction(); };");
    }
    let names = short_names(&parts)?;
    if more.is_empty() && names.is_empty() {
        return None;
    }
    let mut after = parts.iter().skip_while(|(_, part)| *part != Part::Word("xkb_compatibility"));
    let section = after.find(|(_, part)| *part == Part::Sign('{'))?.0 + 1;
    let mut whole = String::with_capacity(text.len() + more.len());
    let mut copied = 0;
    for (at, part) in &parts {
        if copied < section && section <= *at {
            whole.push_str(&text[copied..section]);
            whole.push_str(&more);
            copied = section;
        }
        if let Part::Name(name) = part
            && let Some(short) = names.get(name)
        {
            whole.push_str(&text[copied..*at]);
            whole.push_str(short);
            copied = at + name.len();
        }
    }
    whole.push_str(&text[copied..]);
    Some(whole)
}

/// What a layout is made of. Numbers are words here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part<'a> {
    Word(&'a str),
    /// What a key is called, without the `<` and `>` around it.
    Name(&'a str),
    Sign(char),
}

/// Each part of a layout and where it begins. Strings and comments are left out, since they can hold all that the others can.
/// There are none when a string or a name has no end.
fn parts(text: &str) -> Option<Vec<(usize, Part<'_>)>> {
    let is_word = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
    let mut parts = Vec::new();
    let mut at = 0;
    while let Some(first) = text[at..].chars().next() {
        let rest = &text[at..];
        at += match first {
            '"' => string(rest)?,
            '#' => rest.find('\n').unwrap_or(rest.len()),
            '/' if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
            '<' => {
                let name = &rest[1..rest.find('>')?];
                if !name.chars().all(|letter| letter.is_ascii_graphic()) {
                    return None;
                }
                parts.push((at + 1, Part::Name(name)));
                name.len() + 2
            }
            _ if is_word(first) => {
                let word = &rest[..rest.find(|letter| !is_word(letter)).unwrap_or(rest.len())];
                parts.push((at, Part::Word(word)));
                word.len()
            }
            _ => {
                if !first.is_whitespace() {
                    parts.push((at, Part::Sign(first)));
                }
                first.len_utf8()
            }
        };
    }
    Some(parts)
}

/// The length of the string that a text begins with. It ends on its line.
fn string(text: &str) -> Option<usize> {
    let mut letters = text.char_indices().skip(1);
    loop {
        match letters.next()? {
            (at, '"') => return Some(at + 1),
            (_, '\n') => return None,
            (_, '\\') => _ = letters.next().filter(|(_, letter)| *letter != '\n')?,
            _ => {}
        }
    }
}

/// Another name for each that is too long, or none when there are more of them than short names.
fn short_names<'a>(parts: &[(usize, Part<'a>)]) -> Option<BTreeMap<&'a str, String>> {
    let names: BTreeSet<&str> =
        parts.iter().filter_map(|(_, part)| if let Part::Name(name) = part { Some(*name) } else { None }).collect();
    let mut free = (0..0x1000).map(|number| format!("~{number:03x}")).filter(|name| !names.contains(name.as_str()));
    names.iter().filter(|name| name.len() > NAME).map(|name| Some((*name, free.next()?))).collect()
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
            assert!(short_names(&parts(&whole).unwrap()).unwrap().is_empty(), "{whole}");
            assert_eq!(complete(&whole), None);
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
            let layout = xkb::Keymap::new_from_string(&context, whole, format, flags).unwrap();
            let symbols = [38_u32, 39].map(|key| layout.key_get_syms_by_level(key.into(), 0, 0)[0].raw());
            assert_eq!(symbols, [0xe9, 0x0101_f600]);
            assert!(layout.key_repeats(38_u32.into()));
        }
    }

    /// All that is no name of a key and looks like one, and all that is no statement and looks like one.
    #[test]
    fn what_a_layout_says_in_strings_and_comments_is_no_part_of_it() {
        let labels = [
            r#"A < B"#,
            r#"A > B"#,
            r#"<A_LONG_NAME>"#,
            r#"a \\"#,
            r#"\" < \\\" <"#,
            r#"// # xkb_compatibility {"#,
            r#"interpret a"#,
            r#"virtual_modifiers b;"#,
        ];
        for label in labels {
            let text = written(&format!(
                "xkb_keymap {{ xkb_keycodes {{ <A_LONG_NAME> = 38; }}; \
                 xkb_symbols {{ name[Group1] = \"{label}\"; key <A_LONG_NAME> {{ [ z ] }}; }}; }};"
            ));
            let whole = complete(&text).unwrap_or_else(|| panic!("{text}"));
            let names = |text: &str| -> Vec<String> {
                text.lines().filter(|line| line.contains("name[")).map(str::to_owned).collect()
            };
            assert_eq!(names(&whole), names(&text));
            assert!(whole.contains("key <~000>") && !whole.contains("key <A_LONG_NAME>"), "{whole}");
            assert!(["\n\tvirtual_modifiers ", "\n\tinterpret "].iter().all(|part| whole.contains(part)), "{whole}");
            // xkbcommon reads it as it did.
            assert_eq!(names(&written(&whole)), names(&text));
        }
        let commented = "xkb_keymap {\n// < \" {\nxkb_keycodes { <K> = 38; # <LONGER>\n};\n\
                         # xkb_compatibility {\nxkb_compatibility { }; // }\n\
                         xkb_symbols { key <K> { [ z ] }; }; }; # \"";
        let whole = complete(commented).unwrap();
        assert!(whole.contains("\nxkb_compatibility {\n\tvirtual_modifiers "), "{whole}");
        assert!(whole.contains("// < \" {\n") && whole.contains("# <LONGER>\n"), "{whole}");
        written(&whole);
    }

    #[test]
    fn a_layout_that_cannot_be_read_is_left_alone() {
        let section = "xkb_compatibility { };";
        for text in ["name = \"A", "name = \"A\n\";", "name = \"A\\\n\";", "key <K", "key <A B>", "x > <"] {
            assert_eq!(complete(&format!("{section} {text}")), None, "{text}");
        }
        assert_eq!(complete("xkb_symbols { };"), None, "it has no section to add to");
        let many: String = (0..0x1001).map(|key| format!("<LONG{key}> = 9; ")).collect();
        assert_eq!(complete(&format!("{section} {many}")), None, "no short name is left");
    }

    #[test]
    fn a_whole_layout_is_handed_on_as_it_is() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
        let layout = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, flags).unwrap();
        assert_eq!(complete(&layout.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)), None);
    }
}

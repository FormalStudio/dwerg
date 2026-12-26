//! What is to be read of a text that an app sends.

/// The longest title and the longest text, in letters, as in GNOME.
pub const TITLE: usize = 150;
pub const BODY: usize = 850;

/// How much of what an app sends is looked at, in bytes. A message on the bus can have 128 MiB.
const MOST: usize = 16 * 1024;
/// The longest tag and the longest name of a letter, in bytes with what is round them.
const TAG: usize = 2048;
const LETTER: usize = 11;

/// One line: what breaks it is a space.
pub fn line(text: &str, longest: usize) -> String {
    let text = begin(text);
    let words: Vec<_> = text.split_whitespace().collect();
    cut(&visible(&words.join(" ")), longest)
}

/// A text with the lines it has, but no empty ones around it.
pub fn text(text: &str, longest: usize) -> String {
    cut(visible(begin(text)).trim(), longest)
}

/// A text that can have markup in it. Apps escape what they send, or not, and the specification leaves it open, so what
/// is no markup is a letter.
pub fn marked(from: &str, longest: usize) -> String {
    let mut rest = begin(from);
    let mut read = String::with_capacity(rest.len());
    while let Some(at) = rest.find(['<', '&']) {
        read.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = if rest.starts_with('<') { tag(rest) } else { letter(rest) };
        let (means, long) = known.unwrap_or_else(|| (rest[..1].into(), 1));
        read.push_str(&means);
        rest = &rest[long..];
    }
    read.push_str(rest);
    text(&read, longest)
}

/// As much of a text as is looked at.
fn begin(text: &str) -> &str {
    &text[..text.floor_char_boundary(MOST)]
}

/// Where the first of these is, when it is not further than so many bytes.
fn near(from: &str, end: u8, most: usize) -> Option<usize> {
    from.bytes().take(most).position(|byte| byte == end)
}

/// A tag of those that notifications have, what is to be read of it, and how long it is.
fn tag(from: &str) -> Option<(String, usize)> {
    let end = near(from, b'>', TAG)?;
    let inside = from[1..end].trim_start_matches('/').trim_end_matches('/');
    let name = inside.split(char::is_whitespace).next()?.to_ascii_lowercase();
    let reads = match &*name {
        "b" | "i" | "u" | "s" | "tt" | "a" | "span" | "big" | "small" | "sub" | "sup" => String::new(),
        "br" | "p" => "\n".into(),
        "img" => {
            inside.split_once("alt=\"").and_then(|(_, alt)| Some(alt.split_once('"')?.0.into())).unwrap_or_default()
        }
        _ => return None,
    };
    Some((reads, end + 1))
}

/// A letter that is written with its name or its number.
fn letter(from: &str) -> Option<(String, usize)> {
    let end = near(from, b';', LETTER)?;
    let letter = match &from[1..end] {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        name => {
            let number = name.strip_prefix('#')?;
            let number = match number.strip_prefix(['x', 'X']) {
                Some(number) => u32::from_str_radix(number, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(number)?
        }
    };
    Some((letter.into(), end + 1))
}

/// Without what can not be seen and turns the text round it into another one.
fn visible(text: &str) -> String {
    let hidden = |letter: char| match letter {
        '\n' => false,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => true,
        _ => letter.is_control(),
    };
    text.replace("\r\n", "\n").replace('\t', " ").chars().filter(|letter| !hidden(*letter)).collect()
}

fn cut(text: &str, longest: usize) -> String {
    match text.char_indices().nth(longest) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_not_read_and_what_only_looks_like_it_is() {
        let read = |from| marked(from, BODY);
        assert_eq!(read("<b>Ana</b> &amp; <a href=\"https://example.org\">Leo</a>"), "Ana & Leo");
        assert_eq!(read("one<br/>two"), "one\ntwo");
        assert_eq!(read("<img src=\"x.png\" alt=\"a boat\"/> at sea"), "a boat at sea");
        for plain in ["if a < b && c > d", "Q&A; now", "I <3 you", "x <y> z", "a &#0x; b", "&", "<", "&amp"] {
            assert_eq!(read(plain), plain);
        }
        assert_eq!(read("&#8364;&#x20AC; &lt;b&gt;"), "€€ <b>");
        assert_eq!(read("&#1114112;"), "&#1114112;", "there is no such letter");
        assert_eq!(read("é<b>ü</b>"), "éü");
    }

    #[test]
    fn a_title_is_one_line_and_nothing_turns_it_round() {
        assert_eq!(line(" one\n\ttwo  three ", TITLE), "one two three");
        assert_eq!(line("pay\u{202e}gnp.exe", TITLE), "paygnp.exe");
        assert_eq!(text("\n one\r\ntwo\u{7}\n", BODY), "one\ntwo");
    }

    #[test]
    fn no_more_is_looked_at_than_can_be_shown() {
        let far = format!("{}<b>é", " ".repeat(MOST - 4));
        assert_eq!((&*marked(&far, BODY), &*line(&far, TITLE), &*text(&far, BODY)), ("", "<b>", "<b>"));
        let long = format!("<a href=\"{}\">Leo</a>", "x".repeat(TAG));
        assert!(marked(&long, BODY).starts_with("<a href"), "it ends too far away to be a tag");
    }

    #[test]
    fn a_long_text_ends_after_as_many_letters_as_it_may() {
        assert_eq!(line("ééééé", 4), "éééé…");
        assert_eq!(line("éééé", 4), "éééé");
        assert_eq!(line("one two", 4), "one…");
    }
}

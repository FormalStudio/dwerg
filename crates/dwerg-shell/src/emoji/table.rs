//! All emoji and characters with what they are called, and the search over them.

use std::sync::LazyLock;

use icu_normalizer::DecomposingNormalizerBorrowed;

/// How many languages there are names in. All of them are searched, whatever the desktop's is.
pub const LANGUAGES: usize = 3;

/// In the order of the sections, and in each as Unicode has them.
pub static ALL: LazyLock<Vec<Entry>> = LazyLock::new(|| include_str!("table.tsv").lines().filter_map(read).collect());

/// An emoji, or a character that few keyboards have.
#[derive(Debug)]
pub struct Entry {
    /// Without a skin tone.
    pub emoji: &'static str,
    /// From 1 on, since the first section is what was used most.
    pub section: usize,
    words: [Words; LANGUAGES],
    /// With a skin tone at `~`, or empty.
    one: &'static str,
    /// Two people, the second with a tone at `^`, or empty.
    two: &'static str,
}

#[derive(Clone, Copy, Debug)]
struct Words {
    name: &'static str,
    /// The words of the name, and more to find it by, without capitals and accents.
    folded: &'static str,
    more: &'static str,
}

/// The skin tones of the person on the left and of the one on the right: 0 is none, and 5 the darkest.
pub type Tone = [u8; 2];

const TONES: [&str; 6] = ["", "\u{1f3fb}", "\u{1f3fc}", "\u{1f3fd}", "\u{1f3fe}", "\u{1f3ff}"];

impl Entry {
    /// What it is called in one of the languages.
    pub fn name(&self, language: usize) -> &'static str {
        self.words[language].name
    }

    /// Whether it is a picture of its own, and not a letter.
    pub fn is_emoji(&self) -> bool {
        self.section < CHARACTERS
    }

    /// Whether there are skin tones of it.
    pub fn has_tones(&self) -> bool {
        !self.one.is_empty()
    }

    /// Whether it shows two people with a tone for each.
    pub fn is_two(&self) -> bool {
        !self.two.is_empty()
    }

    /// The emoji with these tones. When only one of two people has one, both get it.
    pub fn toned(&self, [left, right]: Tone) -> String {
        let of = |tone: u8| TONES[usize::from(tone).min(TONES.len() - 1)];
        match (left, right) {
            (0, 0) => self.emoji.to_owned(),
            _ if !self.has_tones() => self.emoji.to_owned(),
            (left, right) if left != right && left.min(right) > 0 && self.is_two() => {
                self.two.replace('~', of(left)).replace('^', of(right))
            }
            (left, right) => self.one.replace('~', of(if left > 0 { left } else { right })),
        }
    }
}

/// The section of characters, which is the last one.
pub const CHARACTERS: usize = 10;

fn read(line: &'static str) -> Option<Entry> {
    let mut fields = line.split('\t');
    let emoji = fields.next().filter(|first| !first.starts_with("# "))?;
    let section = fields.next()?.parse().ok()?;
    let mut words = || Some(Words { name: fields.next()?, folded: fields.next()?, more: fields.next()? });
    let words = [words()?, words()?, words()?];
    Some(Entry { emoji, section, words, one: fields.next()?, two: fields.next()? })
}

/// One of the table: which it is, and the language in which it is called what was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub entry: usize,
    pub language: usize,
}

impl Found {
    pub fn get(self) -> &'static Entry {
        &ALL[self.entry]
    }
}

/// The words of a text without capitals and accents.
fn fold(text: &str) -> Vec<String> {
    let plain = DecomposingNormalizerBorrowed::new_nfd().normalize(&text.to_lowercase()).into_owned();
    let plain = plain.replace(|c| matches!(c, '\u{300}'..='\u{36f}'), "");
    plain.split(|c: char| !c.is_alphanumeric() && c != '+').filter(|word| !word.is_empty()).map(Into::into).collect()
}

/// How well these words fit, or nothing when one of them does not. A whole word is better than a beginning, and one of
/// the name better than another.
fn score(words: &Words, asked: &[String]) -> Option<f64> {
    let name = || words.folded.split(' ');
    let (count, asked_count) = (name().count(), asked.len());
    let points = |asked: &String| {
        let begins = |word: &str| word.starts_with(&**asked);
        if name().any(|word| word == asked) {
            let is_an_end = name().next() == Some(asked) || name().next_back() == Some(asked);
            Some(if asked_count == count {
                8.
            } else if is_an_end {
                7.
            } else {
                6.
            })
        } else if words.more.split(' ').any(|word| word == asked) {
            Some(5.)
        } else if name().any(begins) {
            Some(4.)
        } else {
            words.more.split(' ').any(begins).then_some(2.)
        }
    };
    let sum: f64 = asked.iter().map(points).sum::<Option<f64>>()?;
    let first = asked.first().is_some_and(|word| words.folded.starts_with(&**word));
    Some(sum + f64::from(u8::from(first)) - count as f64 * 0.1)
}

/// All that every word of a text fits, the best first. `used` has the points for how much an emoji is used.
pub fn search(text: &str, used: impl Fn(&str) -> f64) -> Vec<Found> {
    let asked = fold(text);
    if asked.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (entry, of) in ALL.iter().enumerate() {
        let scores =
            of.words.iter().enumerate().filter_map(|(language, words)| Some((score(words, &asked)?, language)));
        // Of equal ones the first language.
        let best = scores.reduce(|best, next| if next.0 > best.0 { next } else { best });
        if let Some((score, language)) = best {
            found.push((score + used(of.emoji), Found { entry, language }));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, found)| found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best(text: &str) -> &'static str {
        search(text, |_| 0.).first().map_or("", |found| found.get().emoji)
    }

    #[test]
    fn the_table_is_whole() {
        let lines = include_str!("table.tsv").lines().filter(|line| !line.starts_with("# ")).count();
        assert_eq!((ALL.len(), lines), (1964, 1964));
        assert!(ALL.is_sorted_by_key(|entry| entry.section));
        assert_eq!(ALL.iter().filter(|entry| !entry.is_emoji()).count(), 58);
        assert_eq!(ALL.iter().filter(|entry| entry.is_two()).count(), 11);
    }

    #[test]
    fn a_name_is_found_in_each_language_without_its_accents() {
        for (text, emoji, name) in [
            ("waving hand", "👋", "waving hand"),
            ("corazon rojo", "❤️", "corazón rojo"),
            ("CORAZÓN ROJO", "❤️", "corazón rojo"),
            ("vuur", "🔥", "vuur"),
            ("grado", "°", "grado"),
            ("n with tilde", "ñ", "n with tilde"),
        ] {
            let found = search(text, |_| 0.)[0];
            assert_eq!((found.get().emoji, found.get().name(found.language)), (emoji, name), "for {text}");
        }
    }

    #[test]
    fn every_word_has_to_fit_and_what_is_used_comes_first() {
        assert!(search("red qwzx", |_| 0.).is_empty() && search(" , ", |_| 0.).is_empty());
        assert_eq!(best("red hea"), "❤️");
        assert_ne!(best("hart"), "❤️");
        let used = |emoji: &str| if emoji == "❤️" { 3. } else { 0. };
        assert_eq!(search("hart", used)[0].get().emoji, "❤️");
    }

    #[test]
    fn a_tone_is_put_where_unicode_has_it() {
        let of = |emoji: &str| ALL.iter().find(|entry| entry.emoji == emoji).unwrap();
        assert_eq!([[0, 0], [3, 3]].map(|tone| of("👋").toned(tone)), ["👋", "👋🏽"]);
        let hands = of("🤝");
        assert_eq!(hands.toned([1, 5]), "🫱🏻\u{200d}🫲🏿");
        assert_eq!([[2, 2], [2, 0], [0, 2]].map(|tone| hands.toned(tone)), ["🤝🏼"; 3]);
        assert_eq!(of("🔥").toned([3, 3]), "🔥");
    }

    /// In processor time of this thread, of which the least of many runs is hardly touched by what else the machine does.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "only with optimisation, as it is shipped")]
    fn a_search_takes_less_than_a_millisecond() {
        let now = || rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
        search("a", |_| 0.);
        for text in ["a", "co", "face with", "waving hand dark"] {
            let least = (0..50).map(|_| {
                let before = now();
                std::hint::black_box(search(text, |_| 0.));
                let after = now();
                (after.tv_sec - before.tv_sec) * 1_000_000_000 + after.tv_nsec - before.tv_nsec
            });
            let least = least.min().unwrap();
            println!("{text}: {} µs", least / 1000);
            assert!(least < 1_000_000, "{text} takes {least} ns");
        }
    }
}

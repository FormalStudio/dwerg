//! How hard a password is to guess, said while it is written. It is an estimate for the user: the system has rules of its own.

use zeroize::Zeroizing;

/// How hard a password is to guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    /// It is guessed at once.
    Weak,
    /// It holds for a while.
    Fair,
    /// It holds.
    Good,
    /// Nobody guesses it.
    Strong,
}

/// What would make it better.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    /// It is shorter than eight characters.
    Longer,
    /// It has a word that many use.
    CommonWord,
    /// It has the name of the user in it.
    OwnName,
    /// It has a row of the same characters, or of neighbours like `1234` and `qwer`.
    Row,
    /// More words or other kinds of characters.
    MoreKinds,
}

const SHORTEST: usize = 8;
/// So many bits a letter has in a word, and not in a row of any letters.
const IN_WORD: f64 = 3.;
/// What a word costs that is tried first, and the user's own name.
const COMMON: f64 = 8.;
const OWN: f64 = 3.;
/// The next one of a row.
const NEXT: f64 = 0.5;

/// Parts of the passwords that are used most, without capitals and with letters in place of the digits that look like them.
/// A longer one comes before one that is in it.
const WORDS: &str = "administrator contraseña contrasena wachtwoord motdepasse passwort password superman starwars princess \
    football baseball sunshine iloveyou trustnoi computer internet whatever michelle charlie welcome letmein \
    mustang michael jessica default changeme freedom shadow master monkey dragon secret summer winter spring \
    autumn ashley batman soccer hockey killer jordan hunter daniel thomas tequiero flower hello admin login \
    linux love pass";
/// Neighbours on keyboards. Those in the alphabet and among the digits have numbers next to each other.
const KEYS: [&str; 4] = ["qwertyuiop", "asdfghjkl", "zxcvbnm", "azertyuiop"];

/// Judges a password. `names` are what somebody would try first: the name and the user name.
pub fn strength(password: &str, names: &[&str]) -> (Strength, Vec<Hint>) {
    let written: Zeroizing<Vec<char>> = Zeroizing::new(password.chars().collect());
    // Never longer than what was written, so it does not move and leave a copy.
    let plain: Zeroizing<Vec<char>> = Zeroizing::new(written.iter().map(|c| looks_like(*c)).collect());
    let small: Zeroizing<Vec<char>> = Zeroizing::new(written.iter().map(|c| lower(*c)).collect());
    let names: Vec<Vec<char>> = names
        .iter()
        .flat_map(|name| name.split(|c: char| !c.is_alphanumeric()))
        .map(|name| name.chars().map(lower).collect::<Vec<_>>())
        .filter(|name| name.len() > 2)
        .collect();
    let of_each = f64::from(kinds(&written)).max(2.).log2();
    let (mut bits, mut at) = (0., 0);
    let mut hints = Vec::new();
    let mut hint = |hint| {
        if !hints.contains(&hint) {
            hints.push(hint);
        }
    };
    if written.len() < SHORTEST {
        hint(Hint::Longer);
    }
    while at < written.len() {
        let begins = |word: &[char]| small[at..].starts_with(word) || plain[at..].starts_with(word);
        if let Some(name) = names.iter().filter(|name| begins(name)).max_by_key(|name| name.len()) {
            hint(Hint::OwnName);
            (bits, at) = (bits + OWN, at + name.len());
            continue;
        }
        let common = WORDS.split_whitespace().map(|word| word.chars()).find(|word| {
            let mut there = small[at..].iter().zip(&plain[at..]);
            word.clone().all(|c| there.next().is_some_and(|(small, plain)| c == *small || c == *plain))
        });
        if let Some(word) = common {
            hint(Hint::CommonWord);
            (bits, at) = (bits + COMMON, at + word.count());
            continue;
        }
        let row = 1 + small[at..].windows(3).take_while(|three| is_row(three)).count();
        // Many words have three of them.
        if row > 2 {
            hint(Hint::Row);
            (bits, at) = (bits + of_each + NEXT * row as f64, at + row + 1);
            continue;
        }
        let letters = small[at..].iter().take_while(|c| c.is_alphabetic()).count();
        bits += if letters > 3 || (letters > 0 && at > 2 && small[at - 3..at].iter().all(|c| c.is_alphabetic())) {
            IN_WORD.min(of_each)
        } else {
            of_each
        };
        at += 1;
    }
    let strength = match bits {
        _ if written.len() < SHORTEST => Strength::Weak,
        ..35. => Strength::Weak,
        ..50. => Strength::Fair,
        ..70. => Strength::Good,
        _ => Strength::Strong,
    };
    if strength < Strength::Good && hints.is_empty() {
        hints.push(Hint::MoreKinds);
    }
    (strength, hints)
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The letter that a digit or a sign is written for.
fn looks_like(c: char) -> char {
    match c {
        '0' => 'o',
        '1' | '!' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        c => lower(c),
    }
}

/// How many characters somebody has to try for each, who knows which kinds are in it.
fn kinds(written: &[char]) -> u32 {
    let has = |is: fn(&char) -> bool| written.iter().any(is);
    let mut count = 0;
    for (is_there, many) in [
        (has(char::is_ascii_lowercase), 26),
        (has(char::is_ascii_uppercase), 26),
        (has(char::is_ascii_digit), 10),
        (has(|c| c.is_ascii() && !c.is_ascii_alphanumeric()), 33),
        (has(|c| !c.is_ascii()), 100),
    ] {
        count += if is_there { many } else { 0 };
    }
    count
}

/// Whether three follow each other, in either direction, or are the same.
fn is_row(three: &[char]) -> bool {
    let step = |a: char, b: char| i64::from(u32::from(b)) - i64::from(u32::from(a));
    let steps = (step(three[0], three[1]), step(three[1], three[2]));
    if steps.0 == steps.1 && steps.0.abs() < 2 {
        return true;
    }
    KEYS.iter().any(|keys| {
        let places = three.iter().map(|c| keys.find(*c).map(|at| at as i64)).collect::<Option<Vec<_>>>();
        places.is_some_and(|at| at[1] - at[0] == at[2] - at[1] && (at[1] - at[0]).abs() == 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_tried_first_is_weak_and_says_why() {
        let of = |password: &str| strength(password, &["Kyan de Sutter", "kyan"]);
        for (password, hint) in [
            ("", Hint::Longer),
            ("aB3$x", Hint::Longer),
            ("P4ssw0rd!", Hint::CommonWord),
            ("Sutter2026", Hint::OwnName),
            ("aaaaaaaaaaaa", Hint::Row),
            ("1234567890", Hint::Row),
            ("qwertzuiop", Hint::Row),
            ("lkjhgfdsa", Hint::Row),
            ("lampshade", Hint::MoreKinds),
        ] {
            let (strength, hints) = of(password);
            assert_eq!(strength, Strength::Weak, "{password}");
            assert!(hints.contains(&hint), "{password}: {hints:?}");
        }
    }

    #[test]
    fn a_longer_one_is_better() {
        let of = |password: &str| strength(password, &["Kyan"]).0;
        assert_eq!(of("tR7#kq"), Strength::Weak);
        assert_eq!(of("tR7#kqw2"), Strength::Good);
        assert_eq!(of("tR7#kqw2Lz9!"), Strength::Strong);
        assert_eq!(of("lantern kumquat"), Strength::Fair);
        assert_eq!(of("lantern kumquat bridge velvet"), Strength::Strong);
        assert!(strength("lantern kumquat bridge velvet", &[]).1.is_empty());
    }
}

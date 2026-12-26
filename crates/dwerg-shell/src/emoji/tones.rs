//! The strip under an emoji that offers its skin tones.

use super::table::{Found, Tone};

/// How many there are, with none.
pub const TONES: u8 = 6;

/// The strip while it is open.
#[derive(Clone, Copy, Debug)]
pub struct Tones {
    /// The emoji.
    pub of: Found,
    /// What is selected.
    pub at: Tone,
    /// Whose tone the keys change: 0 is the person on the left.
    pub person: usize,
    /// When it opened.
    pub since: Option<f64>,
}

impl Tones {
    pub fn new(of: Found, at: Tone, since: Option<f64>) -> Self {
        Self { of, at, person: 0, since }
    }

    /// The tones with another one for a person. Two people have both one or none, and there is no picture of others.
    pub fn with(&self, person: usize, tone: u8) -> Tone {
        let other = self.at[1 - person];
        if !self.of.get().is_two() || tone == 0 || other == 0 {
            return [tone; 2];
        }
        let mut at = self.at;
        at[person] = tone;
        at
    }

    /// Goes on to the next tone, and from the last to the first.
    pub fn step(&mut self, right: bool) {
        let by = if right { 1 } else { TONES - 1 };
        self.at = self.with(self.person, (self.at[self.person] + by) % TONES);
    }

    /// The tones to name: one for each person.
    pub fn named(&self, at: Tone) -> Vec<u8> {
        if self.of.get().is_two() && at[0] != at[1] { at.to_vec() } else { vec![at[0]] }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::table::ALL, *};

    fn strip(emoji: &str, at: Tone) -> Tones {
        let entry = ALL.iter().position(|entry| entry.emoji == emoji).unwrap();
        Tones::new(Found { entry, language: 0 }, at, None)
    }

    #[test]
    fn one_person_has_one_tone_and_goes_round() {
        let mut strip = strip("👋", [5, 5]);
        strip.step(true);
        assert_eq!(strip.at, [0, 0]);
        strip.step(false);
        assert_eq!((strip.at, strip.named(strip.at)), ([5, 5], vec![5]));
    }

    #[test]
    fn two_people_have_a_tone_each_or_none() {
        let mut strip = strip("👫", [0, 0]);
        assert_eq!(strip.with(0, 2), [2, 2]);
        strip.at = [2, 2];
        strip.person = 1;
        strip.step(true);
        assert_eq!((strip.at, strip.named(strip.at)), ([2, 3], vec![2, 3]));
        assert_eq!(strip.with(0, 0), [0, 0]);
    }
}

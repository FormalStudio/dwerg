//! What the user chooses: how often each emoji, and with which skin tones. It is kept in a file of the shell's own.

use std::{collections::HashMap, fmt::Write as _, fs, io, path::Path};

use super::table::Tone;

/// After as many seconds a use counts half.
const HALVES: f64 = 30. * 24. * 3600.;
/// Less than one use a long time ago, which is forgotten.
const FORGOTTEN: f64 = 0.1;
/// How many of the most used are shown.
pub const MOST_USED: usize = 18;

/// What people use most, for as long as the user has not used as many.
const COMMON: [&str; MOST_USED] =
    ["😂", "👍", "❤️", "🙏", "🎉", "🔥", "😅", "👀", "✨", "🤔", "🙌", "👋", "😍", "🚀", "✅", "😭", "💪", "→"];

#[derive(Clone, Debug, Default, PartialEq)]
struct Habit {
    /// How often it was used, as it counted at the time of the last.
    count: f64,
    /// When that was, in seconds since 1970.
    last: u64,
    tone: Option<Tone>,
}

/// What is known of the user's choices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Habits {
    of: HashMap<String, Habit>,
    /// The tone that was picked last, for an emoji without one of its own.
    tone: Tone,
}

impl Habits {
    /// Reads them. A line that says nothing is left out.
    pub fn read(text: &str) -> Self {
        let mut habits = Self::default();
        for line in text.lines() {
            let mut fields = line.split('\t');
            let Some(emoji) = fields.next() else { continue };
            if emoji == "tone" {
                habits.tone = fields.next().and_then(read_tone).unwrap_or_default();
                continue;
            }
            let count = fields.next().and_then(|count| count.parse().ok()).filter(|count: &f64| count.is_finite());
            let last = fields.next().and_then(|last| last.parse().ok());
            let Some((count, last)) = count.zip(last) else { continue };
            habits.of.insert(emoji.to_owned(), Habit { count, last, tone: fields.next().and_then(read_tone) });
        }
        habits
    }

    /// As [`Habits::read`] reads it.
    pub fn text(&self) -> String {
        let mut text = format!("tone\t{}{}\n", self.tone[0], self.tone[1]);
        for (emoji, Habit { count, last, tone }) in &self.of {
            let tone = tone.map(|[left, right]| format!("{left}{right}")).unwrap_or_default();
            // Writing into a string can not fail.
            let _ = writeln!(text, "{emoji}\t{count:.3}\t{last}\t{tone}");
        }
        text
    }

    /// How often it was used, of which each use counts less the longer ago it was.
    fn count(&self, emoji: &str, now: u64) -> f64 {
        let habit = self.of.get(emoji);
        habit.map_or(0., |habit| habit.count * 0.5_f64.powf(now.saturating_sub(habit.last) as f64 / HALVES))
    }

    /// What its use is worth among what a search found, up to 3 points.
    pub fn points(&self, emoji: &str, now: u64) -> f64 {
        let common = COMMON.iter().position(|common| *common == emoji).map_or(0., |place| 40. - 2. * place as f64);
        ((1. + common + self.count(emoji, now)).log2() / 2.).min(3.)
    }

    /// The most used, first those of the user and then what is common.
    pub fn most_used(&self, now: u64) -> Vec<String> {
        let counted = self.of.keys().map(|emoji| (self.count(emoji, now), emoji.as_str()));
        let mut used: Vec<_> = counted.filter(|(count, _)| *count >= FORGOTTEN).collect();
        used.sort_by(|(a, first), (b, second)| b.total_cmp(a).then(first.cmp(second)));
        let mut most: Vec<_> = used.into_iter().map(|(_, emoji)| emoji).collect();
        let common: Vec<_> = COMMON.into_iter().filter(|common| !most.contains(common)).collect();
        most.extend(common);
        most.into_iter().take(MOST_USED).map(Into::into).collect()
    }

    /// The tone it is shown with.
    pub fn tone(&self, emoji: &str) -> Tone {
        self.of.get(emoji).and_then(|habit| habit.tone).unwrap_or(self.tone)
    }

    /// It was chosen.
    pub fn use_it(&mut self, emoji: &str, now: u64) {
        let count = self.count(emoji, now) + 1.;
        let habit = self.of.entry(emoji.to_owned()).or_default();
        (habit.count, habit.last) = (count, now);
    }

    /// This tone was picked for it.
    pub fn set_tone(&mut self, emoji: &str, tone: Tone) {
        self.of.entry(emoji.to_owned()).or_default().tone = Some(tone);
        self.tone = [tone[0]; 2];
    }
}

fn read_tone(text: &str) -> Option<Tone> {
    let mut digits = text.chars().map(|digit| digit.to_digit(6).map(|digit| digit as u8));
    Some([digits.next()??, digits.next()??])
}

/// Puts this text in place of a file's, at once and whole.
pub fn save(file: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600;

    #[test]
    fn an_old_habit_fades() {
        let mut habits = Habits::default();
        for _ in 0..6 {
            habits.use_it("🦉", 0);
        }
        assert_eq!(habits.count("🦉", 30 * DAY), 3.);
        for _ in 0..4 {
            habits.use_it("🐸", 30 * DAY);
        }
        let most = habits.most_used(30 * DAY);
        assert_eq!((&*most[0], &*most[1], &*most[2], most.len()), ("🐸", "🦉", "😂", MOST_USED));
        assert_eq!(habits.most_used(300 * DAY)[0], "😂", "nobody has used either for long");
        // The clock was put back.
        assert_eq!(habits.count("🐸", 0), 4.);
    }

    #[test]
    fn what_was_common_moves_behind_what_the_user_uses() {
        let mut habits = Habits::default();
        habits.use_it("😭", 0);
        let most = habits.most_used(0);
        assert_eq!(most[..2], ["😭", "😂"]);
        assert_eq!(most.iter().filter(|emoji| *emoji == "😭").count(), 1);
        assert!(habits.points("😂", 0) > habits.points("🦉", 0) && habits.points("😂", 0) <= 3.);
    }

    #[test]
    fn a_tone_is_remembered_for_each_and_the_last_for_the_others() {
        let mut habits = Habits::default();
        assert_eq!(habits.tone("👍"), [0, 0]);
        habits.set_tone("👍", [3, 3]);
        habits.set_tone("🤝", [1, 5]);
        assert_eq!([habits.tone("👍"), habits.tone("🤝"), habits.tone("👋")], [[3, 3], [1, 5], [1, 1]]);
    }

    #[test]
    fn a_file_brings_them_back_and_a_broken_one_ends_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("dwerg/emoji");
        let mut habits = Habits::default();
        habits.use_it("👍", 5);
        habits.set_tone("👍", [3, 3]);
        habits.set_tone("🤝", [1, 5]);
        save(&file, &habits.text()).unwrap();
        assert_eq!(Habits::read(&fs::read_to_string(&file).unwrap()), habits);
        let broken = Habits::read("tone\t9\n👍\tmany\t5\t33\n\n🔥\t2\t0\t7\n🎉\tNaN\t0\t\n");
        assert_eq!((broken.count("🔥", 0), broken.of.len(), broken.tone("🔥")), (2., 1, [0, 0]));
    }
}

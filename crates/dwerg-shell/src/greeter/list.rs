//! Which of several people it is: the row in use, and the rows that there is room for.

use std::time::{Duration, Instant};

use super::people::Person;
use crate::search::folded;

/// Letters that come sooner after one another than this are of one name.
const TYPED: Duration = Duration::from_millis(750);
/// The most rows that are shown at once.
pub const ROWS: usize = 6;
/// How many rows are above the one in use when the list opens in its middle.
const ABOVE: usize = 3;

/// The list of people, while it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    /// The row in use.
    pub at: usize,
    /// The first row that is shown.
    pub first: usize,
    /// Whose prompt it was opened from.
    pub from: Option<Person>,
    /// The beginning of a name that is written, and when its last letter was.
    typed: Option<(String, Instant)>,
}

impl List {
    pub fn new(from: Option<Person>, people: &[Person]) -> Self {
        let at = from.as_ref().and_then(|from| people.iter().position(|person| person.id == from.id)).unwrap_or(0);
        Self { at, first: at.saturating_sub(ABOVE), from, typed: None }
    }

    /// Keeps to the rows there are, `rows` of which are shown. The one in use stays in sight.
    pub fn fit(&mut self, count: usize, rows: usize) {
        self.at = self.at.min(count.saturating_sub(1));
        let rows = rows.max(1);
        self.first = self.first.min(self.at).max((self.at + 1).saturating_sub(rows)).min(count.saturating_sub(rows));
    }

    /// Goes to another row. False when the key is none of those that do.
    pub fn step(&mut self, key: &str, count: usize, rows: usize) -> bool {
        let last = count.saturating_sub(1);
        self.at = match key {
            "up" => self.at.saturating_sub(1),
            "down" => (self.at + 1).min(last),
            "pageup" => self.at.saturating_sub(rows),
            "pagedown" => (self.at + rows).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        self.typed = None;
        self.fit(count, rows);
        true
    }

    /// Shows other rows. The one in use stays that, also out of sight.
    pub fn scroll(&mut self, by: isize, count: usize, rows: usize) {
        self.first = self.first.saturating_add_signed(by).min(count.saturating_sub(rows));
    }

    /// Goes to the next one whose name begins with what is written. The same letter again goes on to the next of its names.
    pub fn find(&mut self, letters: &str, now: Instant, people: &[Person], rows: usize) {
        let goes_on = self.typed.take().filter(|(_, last)| now.duration_since(*last) < TYPED);
        let mut typed = goes_on.map_or_else(String::new, |(typed, _)| typed);
        typed.push_str(&folded(letters));
        let Some(letter) = typed.chars().next() else { return };
        let is_one_letter = typed.chars().all(|other| other == letter);
        let wanted = if is_one_letter { letter.to_string() } else { typed.clone() };
        // A longer beginning can still be that of the row in use.
        let from = self.at + usize::from(is_one_letter);
        let mut next = (0..people.len()).map(|by| (from + by) % people.len());
        if let Some(at) = next.find(|at| folded(&people[*at].name).starts_with(&wanted)) {
            self.at = at;
            self.fit(people.len(), rows);
        }
        self.typed = Some((typed, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(names: &[&str]) -> Vec<Person> {
        let person =
            |(name, id): (&&str, u32)| Person { id, login: name.to_lowercase(), name: (*name).into(), look: None };
        names.iter().zip(1000..).map(person).collect()
    }

    #[test]
    fn it_opens_at_the_one_it_was_opened_from_with_some_above() {
        let all = people(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"]);
        let mut list = List::new(Some(all[6].clone()), &all);
        list.fit(all.len(), 6);
        assert_eq!((list.at, list.first), (6, 3));
        let mut last = List::new(Some(all[11].clone()), &all);
        last.fit(all.len(), 6);
        assert_eq!((last.at, last.first), (11, 6), "nothing is empty below the last");
        assert_eq!(List::new(None, &all).at, 0);
    }

    #[test]
    fn keys_go_to_rows_and_end_at_the_ends() {
        let mut list = List::new(None, &[]);
        let mut at = |key| {
            assert!(list.step(key, 12, 5), "{key}");
            (list.at, list.first)
        };
        assert_eq!(
            ["up", "down", "pagedown", "pagedown", "end", "down"].map(&mut at),
            [(0, 0), (1, 0), (6, 2), (11, 7), (11, 7), (11, 7)]
        );
        assert_eq!(["pageup", "up", "home"].map(&mut at), [(6, 6), (5, 5), (0, 0)]);
        assert!(!list.step("a", 12, 5));
    }

    #[test]
    fn a_wheel_leaves_the_one_in_use_and_a_key_brings_it_back() {
        let mut list = List::new(None, &[]);
        list.scroll(3, 12, 6);
        assert_eq!((list.at, list.first), (0, 3));
        list.scroll(30, 12, 6);
        assert_eq!(list.first, 6);
        list.step("down", 12, 6);
        assert_eq!((list.at, list.first), (1, 1));
        list.scroll(-9, 12, 6);
        assert_eq!(list.first, 0);
    }

    #[test]
    fn letters_find_a_name_without_its_accents() {
        let all = people(&["Alba", "Álvaro", "Inés", "Leo", "Lia"]);
        let begin = Instant::now();
        let mut list = List::new(None, &all);
        let mut at = |letters: &str, after| {
            list.find(letters, begin + Duration::from_millis(after), &all, 6);
            list.at
        };
        assert_eq!([at("a", 0), at("a", 100), at("a", 200)], [1, 0, 1], "the same letter goes on");
        assert_eq!([at("l", 2000), at("i", 2100)], [3, 4]);
        assert_eq!(at("i", 4000), 2, "a new name after a while");
        assert_eq!(at("x", 6000), 2);
        assert_eq!(at(" ", 8000), 2);
    }

    #[test]
    fn it_keeps_to_a_shorter_list() {
        let mut list = List::new(None, &[]);
        list.step("end", 12, 6);
        list.fit(3, 6);
        assert_eq!((list.at, list.first), (2, 0));
        list.fit(0, 0);
        assert_eq!((list.at, list.first), (0, 0));
    }
}

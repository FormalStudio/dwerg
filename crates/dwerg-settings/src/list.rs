//! A list in a TOML file as its text, so that what the user has put between its values stays.

use std::ops::Range;

use toml::Value;

use crate::edit::{line_end, on_one_line};

/// How many values may differ at once for the shortest way from one list to the other to be looked for. That takes
/// their number squared.
const FEW: usize = 1000;

/// One value of it.
struct One {
    /// What is before it on its own line, and the lines of comments over it.
    before: String,
    value: String,
    /// The rest of its line: a comma, and a comment that goes where the value goes.
    after: String,
}

/// All of it.
pub(super) struct List {
    /// Where it is in the file, from the bracket to the bracket.
    at: Range<usize>,
    /// What follows the first bracket on its line.
    head: String,
    all: Vec<One>,
    /// What is before the last bracket.
    end: String,
    /// Whether there is a comma after the last value.
    comma: bool,
}

impl List {
    /// From the places of a list and its values in a text.
    pub(super) fn new(text: &str, at: Range<usize>, values: impl Iterator<Item = Range<usize>>) -> Option<Self> {
        let (mut from, mut all) = (at.start + 1, Vec::<One>::new());
        let mut head = String::new();
        for value in values {
            let (after, before) = divide(text.get(from..value.start)?, !all.is_empty());
            all.last_mut().map_or(&mut head, |one| &mut one.after).push_str(after);
            all.push(One { before: before.into(), value: text.get(value.clone())?.into(), after: String::new() });
            from = value.end;
        }
        let last = text.get(from..at.end - 1)?;
        let comma = !all.is_empty() && comma(last).is_some();
        let (after, end) = divide(last, comma);
        all.last_mut().map_or(&mut head, |one| &mut one.after).push_str(after);
        Some(Self { at, head, all, end: end.into(), comma })
    }

    /// The text of the file with another list, where `now` are the values of this one. What is in both keeps its text and
    /// its comment, and as many as possible their places. Of more than a thousand that differ only the comments over them
    /// stay.
    pub(super) fn with(mut self, text: &str, mut now: Vec<Value>, wanted: &[Value]) -> String {
        let new_line = line_end(text);
        let (first, last) = ends(&now, wanted);
        let (old, mut more) = (first..now.len() - last, wanted[first..wanted.len() - last].to_vec());
        let many = old.len().max(more.len()) > FEW && one_move(&now[old.clone()], &more).is_none();
        let out: Vec<_> = old.filter(|at| many || !take_one(&mut more, &now[*at])).collect();
        for at in out.into_iter().rev() {
            now.remove(at);
            self.take(at);
        }
        while let Some((from, mut to, value)) = step(&now, wanted) {
            let (text, after) = match from {
                Some(from) => {
                    now.remove(from);
                    to -= usize::from(from < to);
                    let one = self.take(from);
                    (one.value, one.after)
                }
                None => (on_one_line(&value), String::new()),
            };
            self.put(to, text, after, new_line);
            now.insert(to, value);
        }
        self.settle(new_line);
        let mut list = format!("[{}", self.head);
        self.all.iter().for_each(|one| list.extend([&*one.before, &one.value, &one.after]));
        format!("{}{list}{}]{}", &text[..self.at.start], self.end, &text[self.at.end..])
    }

    /// Takes a value out. The comments over it stay, since they may be for more than this one.
    fn take(&mut self, at: usize) -> One {
        let one = self.all.remove(at);
        let last = at == self.all.len();
        let next = self.all.get_mut(at).map_or(&mut self.end, |next| &mut next.before);
        let alone = own_line(&one.before).map(|start| &one.before[..start]);
        match alone.filter(|over| over.contains('#')) {
            Some(over) if next.contains('\n') => next.insert_str(0, over),
            Some(_) => one.before.clone_into(next),
            None if !last && !next.contains('\n') => one.before.clone_into(next),
            None => {}
        }
        one
    }

    /// Puts a value in, on a line of its own where the one beside it has that.
    fn put(&mut self, at: usize, value: String, after: String, new_line: &str) {
        let beside = self.all.get(at).or(self.all.last()).map(|one| &*one.before);
        let before = match beside.map(|before| (own_line(before), before)) {
            None if self.end.contains('\n') => {
                self.comma = true;
                format!("{new_line}    ")
            }
            None => String::new(),
            Some((Some(start), before)) => before[start..].to_owned(),
            Some((None, _)) if at == 0 => std::mem::replace(&mut self.all[0].before, " ".into()),
            Some((None, _)) => " ".into(),
        };
        self.all.insert(at, One { before, value, after });
    }

    /// Has a comma after each value that needs one, and nothing on the line of a comment after it.
    fn settle(&mut self, new_line: &str) {
        let count = self.all.len();
        for (at, one) in self.all.iter_mut().enumerate() {
            match (comma(&one.after), at + 1 < count || self.comma) {
                (None, true) => one.after.insert(0, ','),
                (Some(at), false) => drop(one.after.remove(at)),
                _ => {}
            }
        }
        let mut open = ends_in_comment(&self.head);
        for one in &mut self.all {
            if open && !one.before.contains('\n') {
                one.before.insert_str(0, new_line);
            }
            open = ends_in_comment(&one.after);
        }
        if open && !self.end.contains('\n') {
            self.end.insert_str(0, new_line);
        }
    }
}

/// Takes a value out of others, if it is there.
fn take_one(from: &mut Vec<Value>, value: &Value) -> bool {
    let at = from.iter().position(|one| one == value);
    at.map(|at| from.remove(at)).is_some()
}

/// How many values two lists have in common at their beginnings, and how many of the others at their ends.
fn ends(a: &[Value], b: &[Value]) -> (usize, usize) {
    let first = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let last = a[first..].iter().rev().zip(b[first..].iter().rev()).take_while(|(a, b)| a == b).count();
    (first, last)
}

/// From where to where one value has to go for a list to be the other one, if that is all.
fn one_move(now: &[Value], wanted: &[Value]) -> Option<(usize, usize)> {
    let last = now.len().checked_sub(1).filter(|_| now.len() == wanted.len())?;
    if now[last] == wanted[0] && now[..last] == wanted[1..] {
        return Some((last, 0));
    }
    (now[0] == wanted[last] && now[1..] == wanted[..last]).then_some((0, last + 1))
}

/// The next value that has to come to its place, with where it is now, if it is there, and where it goes.
fn step(now: &[Value], wanted: &[Value]) -> Option<(Option<usize>, usize, Value)> {
    let (first, last) = ends(now, wanted);
    let (now, wanted) = (&now[first..now.len() - last], &wanted[first..wanted.len() - last]);
    let value = wanted.first()?;
    if now.is_empty() {
        return Some((None, first, value.clone()));
    }
    if let Some((from, to)) = one_move(now, wanted) {
        return Some((Some(first + from), first + to, now[from].clone()));
    }
    let (from, to, value) = search(now, wanted)?;
    Some((from.map(|from| first + from), first + to, value))
}

/// The same for what is between the ends.
fn search(now: &[Value], wanted: &[Value]) -> Option<(Option<usize>, usize, Value)> {
    // How many of the values from here to the ends can stay as they are.
    let mut stay = vec![vec![0_usize; wanted.len() + 1]; now.len() + 1];
    for (a, one) in now.iter().enumerate().rev() {
        for (b, other) in wanted.iter().enumerate().rev() {
            let both = if one == other { stay[a + 1][b + 1] + 1 } else { 0 };
            stay[a][b] = both.max(stay[a + 1][b]).max(stay[a][b + 1]);
        }
    }
    let (mut a, mut b, mut stays, mut place) = (0, 0, vec![false; now.len()], None);
    while b < wanted.len() {
        if a < now.len() && now[a] == wanted[b] && stay[a][b] == stay[a + 1][b + 1] + 1 {
            stays[a] = true;
            (a, b) = (a + 1, b + 1);
        } else if stay[a][b] == stay[a][b + 1] {
            // Of two that change places the later one is moved, so this is asked first.
            place.get_or_insert((b, stays.iter().rposition(|stays| *stays).map_or(0, |last| last + 1)));
            b += 1;
        } else {
            a += 1;
        }
    }
    let (at, to) = place?;
    let from = (0..now.len()).find(|from| !stays[*from] && now[*from] == wanted[at]);
    Some((from, to, wanted[at].clone()))
}

/// What is between two values: what belongs to the line of the first, and what is before the second. With a comma, the
/// first part goes on at least to that.
fn divide(between: &str, with_comma: bool) -> (&str, &str) {
    let from = if with_comma { comma(between).map_or(0, |at| at + 1) } else { 0 };
    let end = between[from..].find('\n').map(|at| from + at);
    let end = end.map_or(from, |at| if between[..at].ends_with('\r') { at - 1 } else { at });
    between.split_at(end.max(from))
}

/// Where the line begins that a value is on, with the end of the one before. Nothing when others are before it there.
fn own_line(before: &str) -> Option<usize> {
    let at = before.rfind('\n')?;
    Some(if before[..at].ends_with('\r') { at - 1 } else { at })
}

/// The comma in what is between two values, and not one in a comment.
pub(super) fn comma(between: &str) -> Option<usize> {
    let mut comment = false;
    between.char_indices().find_map(|(at, c)| {
        comment = c == '#' || comment && c != '\n';
        (c == ',' && !comment).then_some(at)
    })
}

fn ends_in_comment(text: &str) -> bool {
    text.rsplit('\n').next().is_some_and(|line| line.contains('#'))
}

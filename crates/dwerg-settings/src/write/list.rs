//! A list in a TOML file as its text, so that what the user has put between its values stays.

use std::ops::Range;

use toml_edit::Value;

use super::{Plan, line_end};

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
    pub(super) fn new(
        text: &str,
        at: Option<Range<usize>>,
        values: impl Iterator<Item = Option<Range<usize>>>,
    ) -> Option<Self> {
        let at = at?;
        let (mut from, mut all) = (at.start + 1, Vec::<One>::new());
        let mut head = String::new();
        for value in values {
            let value = value?;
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

    /// The text of the file with another list.
    pub(super) fn with(mut self, text: &str, plan: Plan) -> String {
        let new_line = line_end(text);
        let gone: Vec<_> = plan.out.iter().rev().map(|at| self.take(*at)).collect();
        if let Some((at, id)) = plan.into {
            let own = gone.into_iter().next_back();
            let (value, after) =
                own.map_or_else(|| (Value::from(id).to_string(), String::new()), |own| (own.value, own.after));
            self.put(at, value, after, new_line);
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
fn comma(between: &str) -> Option<usize> {
    let mut comment = false;
    between.char_indices().find_map(|(at, c)| {
        comment = c == '#' || comment && c != '\n';
        (c == ',' && !comment).then_some(at)
    })
}

fn ends_in_comment(text: &str) -> bool {
    text.rsplit('\n').next().is_some_and(|line| line.contains('#'))
}

//! The list of the picker, in lines of one height, and what is selected in it.

use super::table::{ALL, CHARACTERS, Found};

/// Cells in a line.
pub const COLUMNS: usize = 9;
/// Lines in view.
pub const LINES: usize = 7;
/// The most used, and those of the table.
pub const SECTIONS: usize = CHARACTERS + 1;

/// A line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// The heading of a section.
    Heading(usize),
    /// At most [`COLUMNS`].
    Cells(Vec<Found>),
}

impl Line {
    /// What is in it, which is nothing for a heading.
    pub fn cells(&self) -> &[Found] {
        match self {
            Self::Heading(_) => &[],
            Self::Cells(cells) => cells,
        }
    }
}

/// Where in the list something is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The line.
    pub line: usize,
    /// The cell in it.
    pub cell: usize,
}

/// The lines and the selected cell.
#[derive(Debug, Default)]
pub struct List {
    pub lines: Vec<Line>,
    /// The first line of each section. A list of what was found has none.
    starts: Vec<usize>,
    pub at: Place,
}

/// A step from the selected cell to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
}

fn lines(found: &[Found]) -> impl Iterator<Item = Line> {
    found.chunks(COLUMNS).map(|cells| Line::Cells(cells.to_vec()))
}

impl List {
    /// Everything there is, named in this language, after the most used.
    pub fn whole(most_used: &[String], language: usize) -> Self {
        let of = |emoji: &String| ALL.iter().position(|entry| entry.emoji == *emoji);
        let used: Vec<_> = most_used.iter().filter_map(of).map(|entry| Found { entry, language }).collect();
        let (mut all, mut starts) = (lines(&used).collect::<Vec<_>>(), vec![0]);
        for section in 1..SECTIONS {
            starts.push(all.len());
            all.push(Line::Heading(section));
            let of = ALL.iter().enumerate().filter(|(_, entry)| entry.section == section);
            all.extend(lines(&of.map(|(entry, _)| Found { entry, language }).collect::<Vec<_>>()));
        }
        Self { lines: all, starts, at: Place::default() }
    }

    /// What a search has found.
    pub fn found(found: &[Found]) -> Self {
        Self { lines: lines(found).collect(), starts: Vec::new(), at: Place::default() }
    }

    /// The selected one.
    pub fn selected(&self) -> Option<Found> {
        self.get(self.at)
    }

    pub fn get(&self, at: Place) -> Option<Found> {
        self.lines.get(at.line)?.cells().get(at.cell).copied()
    }

    /// How far it can be scrolled, in lines.
    pub fn most(&self) -> usize {
        self.lines.len().saturating_sub(LINES)
    }

    /// The section that a line in view belongs to.
    pub fn section(&self, line: usize) -> Option<usize> {
        self.starts.iter().rposition(|start| *start <= line)
    }

    /// Selects the first of a section, and returns the line to scroll to.
    pub fn go(&mut self, section: usize) -> usize {
        let start = self.starts.get(section).copied().unwrap_or_default();
        let heading = matches!(self.lines.get(start), Some(Line::Heading(_)));
        self.at = Place { line: start + usize::from(heading), cell: 0 };
        start.min(self.most())
    }

    /// The first line with cells from this one on.
    pub fn first_cells(&self, line: usize) -> usize {
        line + usize::from(matches!(self.lines.get(line), Some(Line::Heading(_))))
    }

    /// The next line up or down that has cells.
    fn beside(&self, line: usize, down: bool) -> Option<usize> {
        let has_cells = |line: &usize| !self.lines[*line].cells().is_empty();
        if down { (line + 1..self.lines.len()).find(has_cells) } else { (0..line).rev().find(has_cells) }
    }

    /// Moves the selection, which stays at an end of the list.
    pub fn step(&mut self, step: Step) {
        let Place { line, cell } = self.at;
        let count = self.lines.get(line).map_or(0, |line| line.cells().len());
        match step {
            Step::Left if cell > 0 => self.at.cell -= 1,
            Step::Right if cell + 1 < count => self.at.cell += 1,
            Step::Left => {
                if let Some(line) = self.beside(line, false) {
                    self.at = Place { line, cell: self.lines[line].cells().len() - 1 };
                }
            }
            Step::Right => {
                if let Some(line) = self.beside(line, true) {
                    self.at = Place { line, cell: 0 };
                }
            }
            Step::Up | Step::Down => {
                if let Some(line) = self.beside(line, step == Step::Down) {
                    self.at = Place { line, cell: cell.min(self.lines[line].cells().len() - 1) };
                }
            }
            Step::PageUp | Step::PageDown => {
                let one = if step == Step::PageUp { Step::Up } else { Step::Down };
                (1..LINES).for_each(|_| self.step(one));
            }
        }
    }

    /// Where a list that shows the lines from `first` on has to be scrolled to for the selection to be in view, with the
    /// heading over it.
    pub fn reveal(&self, first: usize) -> usize {
        let line = self.at.line;
        let heading = line.checked_sub(1).filter(|above| matches!(self.lines.get(*above), Some(Line::Heading(_))));
        first.min(heading.unwrap_or(line)).max((line + 1).saturating_sub(LINES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole() -> List {
        let used: Vec<_> = ALL[..12].iter().map(|entry| entry.emoji.to_owned()).collect();
        List::whole(&used, 0)
    }

    #[test]
    fn the_arrows_go_over_headings_and_from_line_to_line() {
        let mut list = whole();
        list.step(Step::Left);
        list.step(Step::Up);
        assert_eq!(list.at, Place::default(), "there is nothing before it");
        (0..9).for_each(|_| list.step(Step::Right));
        assert_eq!(list.at, Place { line: 1, cell: 0 });
        (0..3).for_each(|_| list.step(Step::Right));
        assert_eq!((list.at, &list.lines[2]), (Place { line: 3, cell: 0 }, &Line::Heading(1)));
        list.step(Step::Left);
        assert_eq!(list.at, Place { line: 1, cell: 2 });
        list.at = Place { line: 3, cell: 7 };
        list.step(Step::Up);
        assert_eq!(list.at, Place { line: 1, cell: 2 }, "the line has no more");
        list.step(Step::PageDown);
        assert_eq!(list.at.line, 8);
        list.at.line = list.lines.len() - 1;
        let end = list.at;
        list.step(Step::PageDown);
        assert_eq!(list.at, end);
        list.step(Step::PageUp);
        assert_eq!(list.at.line, end.line - 6);
    }

    #[test]
    fn a_section_is_shown_from_its_heading_on() {
        let mut list = whole();
        let start = list.go(4);
        assert_eq!((&list.lines[start], list.section(start)), (&Line::Heading(4), Some(4)));
        assert_eq!((list.at, list.first_cells(start)), (Place { line: start + 1, cell: 0 }, start + 1));
        assert_eq!(list.selected().unwrap().get().section, 4);
        assert_eq!(list.section(start - 1), Some(3));
        assert_eq!(list.reveal(start + 5), start, "the heading comes with its first line");
        list.at.line += 7;
        assert_eq!(list.reveal(start), start + 2);
        assert_eq!(list.go(0), 0);
        assert_eq!(list.at, Place::default());
        assert!(list.go(10) <= list.most());
    }

    #[test]
    fn nothing_found_has_nothing_selected() {
        let mut list = List::found(&[]);
        for step in [Step::Left, Step::Right, Step::Up, Step::Down, Step::PageUp, Step::PageDown] {
            list.step(step);
        }
        assert_eq!((list.selected(), list.section(0), list.reveal(0), list.most()), (None, None, 0, 0));
    }
}

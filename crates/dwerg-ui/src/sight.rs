//! Where each letter of a line is seen, also where some of it runs from right to left.

use std::{collections::BTreeMap, ops::Range};

use nd_gpui::gpui::{Pixels, ShapedLine, px};
use unicode_bidi::{BidiInfo, Direction, Level, get_base_direction};
use unicode_segmentation::UnicodeSegmentation;

/// A letter as a reader counts them, which can be several characters.
#[derive(Clone, Debug, PartialEq)]
struct Letter {
    /// In the text, in bytes.
    at: Range<usize>,
    left: Pixels,
    right: Pixels,
    rtl: bool,
}

impl Letter {
    /// The edges that the text comes in by and goes on from.
    fn edges(&self) -> [Pixels; 2] {
        if self.rtl { [self.right, self.left] } else { [self.left, self.right] }
    }
}

/// The letters of a line in the order of the text.
#[derive(Clone, Debug)]
pub(crate) struct Letters {
    letters: Vec<Letter>,
    /// Whether the line as a whole runs from right to left.
    rtl: bool,
    width: Pixels,
}

impl Letters {
    pub(crate) fn of(text: &str, line: &ShapedLine) -> Self {
        let glyphs = line.runs.iter().flat_map(|run| &run.glyphs);
        Self::new(text, line.width, glyphs.map(|glyph| (glyph.index, glyph.position.x)))
    }

    /// From the place in the text and the left edge of each glyph. The text's directions are found as the shaper does it.
    fn new(text: &str, width: Pixels, glyphs: impl Iterator<Item = (usize, Pixels)>) -> Self {
        let bidi = BidiInfo::new(text, None);
        let line = bidi.paragraphs.first();
        let levels = line.map(|line| bidi.reordered_levels(line, line.range.clone())).unwrap_or_default();
        let rtl = |at: usize| levels.get(at).is_some_and(Level::is_rtl);

        let mut glyphs: Vec<_> = glyphs.collect();
        glyphs.sort_by_key(|(_, left)| *left);
        // What a glyph shows begins at its index and ends where that of another one does.
        let mut shown: BTreeMap<usize, [Pixels; 2]> = BTreeMap::new();
        let mut next = width;
        for same in glyphs.chunk_by(|a, b| a.1 == b.1).rev() {
            let left = same[0].1;
            // Of several at one place all but one have no width: the last one read has, or going left the first.
            let last = same.iter().map(|(at, _)| *at).max_by_key(|at| if rtl(*at) { usize::MAX - at } else { *at });
            for (at, _) in same {
                let right = if Some(*at) == last { next } else { left };
                let edges = shown.entry(*at).or_insert([left, right]);
                *edges = [edges[0].min(left), edges[1].max(right)];
            }
            next = left;
        }

        let mut letters: Vec<Letter> = Vec::new();
        let starts: Vec<_> = text.grapheme_indices(true).map(|(at, letter)| at..at + letter.len()).collect();
        let first: Vec<_> = starts.iter().map(|letter| letter.start).collect();
        let glyphs: Vec<_> = shown.keys().copied().collect();
        for ([left, right], own) in shown.values().zip(shared(&first, &glyphs)) {
            let own = &starts[own];
            if own.is_empty()
                && let Some(before) = letters.last_mut()
            {
                (before.left, before.right) = (before.left.min(*left), before.right.max(*right));
            }
            // A glyph that stands for several letters is shared out among them.
            let share = (*right - *left) / own.len().max(1) as f32;
            for (i, at) in own.iter().enumerate() {
                let rtl = rtl(at.start);
                let place = if rtl { own.len() - 1 - i } else { i };
                let left = *left + share * place as f32;
                letters.push(Letter { at: at.clone(), left, right: left + share, rtl });
            }
        }
        Self { letters, rtl: line.is_some_and(|line| line.level.is_rtl()), width }
    }

    /// Whether the line runs from right to left.
    pub(crate) fn rtl(&self) -> bool {
        self.rtl
    }

    /// Where the caret is seen before the letter at a place. Between two directions there are two such places, and this
    /// is the one where a letter of the line's own direction would go.
    pub(crate) fn caret(&self, at: usize) -> Pixels {
        let next = self.letters.partition_point(|letter| letter.at.end <= at);
        let ends = if self.rtl { [self.width, px(0.)] } else { [px(0.), self.width] };
        match (next.checked_sub(1).map(|before| &self.letters[before]), self.letters.get(next)) {
            (None, _) => ends[0],
            (Some(before), _) if before.rtl == self.rtl => before.edges()[1],
            (_, Some(next)) => next.edges()[0],
            (_, None) => ends[1],
        }
    }

    /// The place that the caret comes to one step to the right or the left of here.
    pub(crate) fn beside(&self, at: usize, right: bool) -> usize {
        let from = self.caret(at);
        let away = |to: usize| if right { self.caret(to) - from } else { from - self.caret(to) };
        let places = [0].into_iter().chain(self.letters.iter().map(|letter| letter.at.end));
        // Less than this is what is left of adding up.
        let beyond = places.map(|to| (away(to), to)).filter(|(away, _)| *away > px(0.01));
        let nearest = beyond.min_by_key(|(away, to)| (*away, to.abs_diff(at)));
        nearest.map_or(at, |(_, to)| to)
    }

    /// The letter that is seen here, or the nearest one.
    fn seen(&self, x: Pixels) -> Option<&Letter> {
        let away = |letter: &Letter| (letter.left - x).max(x - letter.right).max(px(0.));
        self.letters.iter().min_by_key(|letter| away(letter))
    }

    /// Where the letter that is seen here begins in the text.
    pub(crate) fn letter(&self, x: Pixels) -> usize {
        self.seen(x).map_or(0, |letter| letter.at.start)
    }

    /// The place in the text that is nearest to here.
    pub(crate) fn place(&self, x: Pixels) -> usize {
        let len = self.letters.last().map_or(0, |letter| letter.at.end);
        match self.seen(x) {
            _ if x <= px(0.) => {
                if self.rtl {
                    len
                } else {
                    0
                }
            }
            _ if x >= self.width => {
                if self.rtl {
                    0
                } else {
                    len
                }
            }
            Some(letter) if (x < (letter.left + letter.right) / 2.) == letter.rtl => letter.at.end,
            Some(letter) => letter.at.start,
            None => 0,
        }
    }

    /// The left and right edges of all that is seen of a range, from left to right.
    pub(crate) fn spans(&self, range: &Range<usize>) -> Vec<[Pixels; 2]> {
        let within = |letter: &&Letter| letter.at.start < range.end && letter.at.end > range.start;
        let mut spans: Vec<_> = self.letters.iter().filter(within).map(|letter| [letter.left, letter.right]).collect();
        spans.sort_by_key(|[left, _]| *left);
        spans.dedup_by(|next, before| {
            let touch = next[0] <= before[1] + px(0.01);
            if touch {
                before[1] = before[1].max(next[1]);
            }
            touch
        });
        spans
    }
}

/// Which letters each glyph stands for: those that begin from its place on and before that of the next one. Both are in
/// the order of the text, and one walk goes through them, since a long line is laid out again for every frame.
fn shared<T: Ord>(letters: &[T], glyphs: &[T]) -> Vec<Range<usize>> {
    let mut at = letters.iter().take_while(|letter| glyphs.first().is_some_and(|first| *letter < first)).count();
    let ends = glyphs.iter().skip(1).map(Some).chain([None]);
    let shares = ends.take(glyphs.len()).map(|end| {
        let from = at;
        at += letters[from..].iter().take_while(|letter| end.is_none_or(|end| *letter < end)).count();
        from..at
    });
    shares.collect()
}

/// Whether a text runs from right to left, or nothing when it has no letter that says so.
pub(crate) fn runs_left(text: &str) -> Option<bool> {
    match get_base_direction(text) {
        Direction::Ltr => Some(false),
        Direction::Rtl => Some(true),
        Direction::Mixed => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, cmp::Ordering};

    use super::*;

    /// A line whose glyphs are 10 wide, given from left to right by where they begin in the text.
    fn line(text: &str, glyphs: &[usize]) -> Letters {
        let places = glyphs.iter().enumerate().map(|(i, at)| (*at, px(10. * i as f32)));
        Letters::new(text, px(10. * glyphs.len() as f32), places)
    }

    /// Where the caret comes by with one key.
    fn walk(line: &Letters, from: usize, right: bool) -> Vec<usize> {
        let mut all = vec![from];
        loop {
            let at = *all.last().unwrap();
            match line.beside(at, right) {
                next if next == at => return all,
                next => all.push(next),
            }
        }
    }

    fn carets(line: &Letters, places: &[usize]) -> Vec<f32> {
        places.iter().map(|at| line.caret(*at).as_f32()).collect()
    }

    fn spans(line: &Letters, range: Range<usize>) -> Vec<[f32; 2]> {
        line.spans(&range).into_iter().map(|span| span.map(Pixels::as_f32)).collect()
    }

    #[test]
    fn a_line_from_left_to_right_and_one_from_right_to_left() {
        let latin = line("note", &[0, 1, 2, 3]);
        assert_eq!(carets(&latin, &[0, 1, 4]), [0., 10., 40.]);
        assert_eq!(walk(&latin, 0, true), [0, 1, 2, 3, 4]);
        assert_eq!([-5., 4., 6., 38., 90.].map(|x| latin.place(px(x))), [0, 0, 1, 4, 4]);

        let hebrew = line("שלום", &[6, 4, 2, 0]);
        assert!(hebrew.rtl());
        assert_eq!(carets(&hebrew, &[0, 2, 8]), [40., 30., 0.]);
        assert_eq!(walk(&hebrew, 8, true), [8, 6, 4, 2, 0]);
        assert_eq!(walk(&hebrew, 0, false), [0, 2, 4, 6, 8]);
        assert_eq!([-5., 4., 6., 38., 90.].map(|x| hebrew.place(px(x))), [8, 8, 6, 0, 0]);
        assert_eq!(spans(&hebrew, 2..6), [[10., 30.]]);
    }

    #[test]
    fn letters_that_share_a_glyph_have_a_part_of_it_each() {
        // Seen from the left: meem, the one glyph of lam and alef, seen.
        let arabic = line("سلام", &[6, 2, 0]);
        assert_eq!(carets(&arabic, &[0, 2, 4, 6, 8]), [30., 20., 15., 10., 0.]);
        assert_eq!(walk(&arabic, 0, false), [0, 2, 4, 6, 8]);
        assert_eq!([12., 13., 18.].map(|x| arabic.place(px(x))), [6, 4, 2]);
        // The mark over a letter goes with it, as a glyph of its own and as a part of another.
        let marked = "e\u{301}a";
        for glyphs in [&[0, 1, 3][..], &[0, 3]] {
            assert_eq!(walk(&line(marked, glyphs), 0, true), [0, 3, 4]);
        }
        let none = Letters::new(marked, px(20.), [(0, px(0.)), (1, px(10.)), (3, px(10.))].into_iter());
        assert_eq!(carets(&none, &[0, 3, 4]), [0., 10., 20.], "a glyph without a width takes none from the next");
    }

    #[test]
    fn a_line_of_both_directions() {
        // Read from the right: two Hebrew letters, a space, "ab", a space and another one.
        let mixed = line("אב ab ג", &[8, 7, 5, 6, 4, 2, 0]);
        assert_eq!(walk(&mixed, 0, false), [0, 2, 4, 5, 6, 7, 8, 10]);
        assert_eq!(spans(&mixed, 2..6), [[20., 30.], [40., 60.]]);
        assert_eq!(spans(&mixed, 0..10), [[0., 70.]]);
        // "a " and two Hebrew letters: at their two ends the caret is where a Latin letter would go.
        let latin = line("a אב", &[0, 1, 4, 2]);
        assert_eq!(carets(&latin, &[0, 1, 2, 4, 6]), [0., 10., 20., 30., 40.]);
        assert_eq!(walk(&latin, 0, true), [0, 1, 2, 4, 6]);
        assert_eq!(latin.letter(px(39.)), 2);
    }

    #[test]
    fn a_long_line_is_walked_through_once() {
        /// A place that counts how often it is compared.
        #[derive(Debug)]
        struct Counted<'a>(usize, &'a Cell<usize>);
        impl PartialEq for Counted<'_> {
            fn eq(&self, other: &Self) -> bool {
                self.cmp(other) == Ordering::Equal
            }
        }
        impl Eq for Counted<'_> {}
        impl PartialOrd for Counted<'_> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for Counted<'_> {
            fn cmp(&self, other: &Self) -> Ordering {
                self.1.set(self.1.get() + 1);
                self.0.cmp(&other.0)
            }
        }
        let steps = Cell::new(0);
        let places = |every: usize| -> Vec<_> { (0..1000).step_by(every).map(|at| Counted(at, &steps)).collect() };
        for (letters, glyphs) in [(1, 1), (1, 4), (4, 1)] {
            let (letters, glyphs) = (places(letters), places(glyphs));
            steps.set(0);
            let shares = shared(&letters, &glyphs);
            assert!(steps.get() <= letters.len() + glyphs.len() + 1, "{} steps", steps.get());
            assert_eq!(shares.len(), glyphs.len());
            for (i, share) in shares.iter().enumerate() {
                let to = glyphs.get(i + 1).map_or(1000, |next| next.0);
                let own: Vec<_> =
                    letters.iter().map(|letter| letter.0).filter(|at| (glyphs[i].0..to).contains(at)).collect();
                assert_eq!(letters[share.clone()].iter().map(|letter| letter.0).collect::<Vec<_>>(), own);
            }
        }
        assert_eq!(shared(&[0, 1, 2, 3], &[1, 3]), [1..3, 3..4], "what no glyph shows has no place");
        assert!(shared(&[0, 1], &[]).is_empty());
    }

    #[test]
    fn no_text_has_one_place() {
        let none = line("", &[]);
        assert_eq!((none.caret(0), none.place(px(5.)), none.letter(px(5.)), none.beside(0, true)), (px(0.), 0, 0, 0));
        assert_eq!(["note", "שלום", "12 "].map(runs_left), [Some(false), Some(true), None]);
    }
}

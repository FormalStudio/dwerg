//! The workspaces in the bar: a dot each, and a long one for the workspace in view.
//!
//! Between two workspaces the long one flows from one dot into the next, and every length on the way is in between in the
//! same proportion. So the compositor can draw a swipe from what is at the whole numbers alone.

use nd_adwaita::Grid;
use nd_gpui::gpui::{Pixels, px};

use crate::style::Style;

/// How the workspaces are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dots {
    count: usize,
    high: Pixels,
    small: Pixels,
    long: Pixels,
    gap: Pixels,
}

/// One dot, its left edge counted from that of the first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dot {
    /// Its left edge.
    pub x: Pixels,
    /// How far below the top of the row it begins.
    pub y: Pixels,
    /// Its size.
    pub width: Pixels,
    /// Its height, and twice its radius.
    pub height: Pixels,
    /// Of the bar's text colour.
    pub opacity: f32,
}

impl Dots {
    /// The dots of this many workspaces.
    pub fn new(style: &Style, count: usize) -> Self {
        let grid: Grid = style.shell.look.grid;
        let high = style.em(8.);
        let long = match count {
            0..=2 => 3.625,
            3..=5 => 3.25,
            _ => 2.75,
        };
        Self {
            count,
            high,
            small: grid.centred(high * 0.75, high),
            long: grid.snap(high * long),
            gap: grid.snap(px(5.)),
        }
    }

    /// How many there are.
    pub fn count(&self) -> usize {
        self.count
    }

    /// The width of the row, which is the same wherever the view is.
    pub fn width(&self) -> Pixels {
        let others = self.count.saturating_sub(1) as f32;
        self.long + (self.high + self.gap) * others
    }

    /// The height of the row.
    pub fn height(&self) -> Pixels {
        self.high
    }

    /// The dot of a workspace while the view is at `at`, which is between two of them during a swipe.
    pub fn dot(&self, index: usize, at: f32) -> Dot {
        let at = at.clamp(0., self.count.saturating_sub(1) as f32);
        let near = |i: usize| (1. - (at - i as f32).abs()).clamp(0., 1.);
        // Its room is that of a full dot, so nothing beside it moves as it shrinks.
        let room = |i: usize| self.high + (self.long - self.high) * near(i);
        let before = (0..index).fold(px(0.), |x, i| x + room(i) + self.gap);
        let side = self.small + (self.high - self.small) * near(index);
        let inset = (self.high - side) / 2.;
        Dot {
            x: before + inset,
            y: inset,
            width: room(index) - inset * 2.,
            height: side,
            opacity: 0.5 + 0.5 * near(index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleOptions;

    fn dots(count: usize) -> Dots {
        Dots::new(&Style::new(&StyleOptions::default()), count)
    }

    #[test]
    fn the_one_in_view_is_as_long_as_gnomes() {
        for (count, long) in [(2, 29.), (4, 26.), (9, 22.)] {
            let dot = dots(count).dot(1, 1.);
            assert_eq!((dot.width, dot.height, dot.opacity), (px(long), px(8.), 1.), "of {count}");
        }
    }

    #[test]
    fn the_row_keeps_its_width_and_its_order_during_a_swipe() {
        let dots = dots(4);
        for step in 0..=30 {
            let at = step as f32 / 10.;
            let row: Vec<Dot> = (0..4).map(|i| dots.dot(i, at)).collect();
            assert!(row.windows(2).all(|pair| pair[0].x + pair[0].width < pair[1].x), "at {at}: {row:?}");
            let last = row[3];
            assert!((last.x + last.width + last.y - dots.width()).abs() < px(0.01), "at {at}");
        }
    }

    /// The compositor knows only what is at whole numbers and goes straight from one to the next.
    #[test]
    fn half_way_is_the_middle_of_both_ends() {
        let dots = dots(5);
        for i in 0..5 {
            let [from, half, to] = [1., 1.5, 2.].map(|at| dots.dot(i, at));
            let middle = |of: fn(&Dot) -> Pixels| ((of(&from) + of(&to)) / 2. - of(&half)).abs() < px(0.001);
            assert!(middle(|dot| dot.x) && middle(|dot| dot.y) && middle(|dot| dot.width) && middle(|dot| dot.height));
            assert!(((from.opacity + to.opacity) / 2. - half.opacity).abs() < 1e-5);
        }
    }
}

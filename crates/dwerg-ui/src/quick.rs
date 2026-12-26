//! The colours of the quick settings.

use nd_adwaita::{fade::Held, pointer::State};
use nd_gpui::gpui::{Hsla, black, white};
use nd_theme::color::{mix, over, with_alpha};

use crate::style::Style;

/// How dark everything but an open menu gets.
const DIM: f32 = 0.4;

/// At rest, under the pointer and pressed.
type Fills = [Hsla; 3];

/// What the quick settings are drawn with. Of two the second is for a tile that is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuickPaint {
    tile: [Fills; 2],
    arrow: [Fills; 2],
    /// Between a tile and its arrow.
    line: [Hsla; 2],
    ink: [Hsla; 2],
    flat: Fills,
    row: Fills,
    /// A menu, and the line between two groups of its rows.
    pub card: Hsla,
    /// See above.
    pub rule: Hsla,
    /// Behind the icon of a menu whose tile is off, and an entry in it.
    pub circle: Hsla,
}

impl Style {
    /// The colours of the quick settings.
    pub fn quick(&self) -> QuickPaint {
        let shell = &self.shell;
        let (surface, text, accent) = (shell.surface, shell.text, shell.look.accent);
        let share = |share: f32| with_alpha(text, text.a * share);
        let on = |at: f32| over(share(at), surface);
        let is_dark = self.is_dark();
        // GNOME makes what is on lighter for the pointer in the dark style and darker in the light one.
        let step = |by: f32| mix(accent, if is_dark { white() } else { black() }, by);
        let (arrow, line) = if is_dark { ([0.18, 0.23, 0.29], 0.26) } else { ([0.185, 0.235, 0.29], 0.255) };
        let arrow_on = if is_dark { [0.15, 0.21, 0.27] } else { [0.065, 0.12, 0.18] };
        let card = if is_dark { on(0.09) } else { shell.card };
        QuickPaint {
            tile: [shell.control, [step(0.), step(0.08), step(0.16)]],
            arrow: [arrow.map(on), arrow_on.map(step)],
            line: [on(line), mix(accent, white(), if is_dark { 0.3 } else { 0.19 })],
            ink: [text, shell.on_accent],
            flat: [share(0.), share(0.1), share(0.15)],
            row: [share(0.), share(0.07), share(0.12)],
            card,
            rule: over(share(if is_dark { 0.105 } else { 0.15 }), card),
            circle: over(share(0.1), card),
        }
    }
}

fn of(fills: &Fills, held: Held) -> Hsla {
    fills[match held.state() {
        State::Pressed => 2,
        State::Hovered => 1,
        _ => 0,
    }]
}

impl QuickPaint {
    /// A tile, or a round button of the first row.
    pub fn tile(&self, is_on: bool, held: Held) -> Hsla {
        of(&self.tile[usize::from(is_on)], held)
    }

    /// What opens the menu of a tile.
    pub fn arrow(&self, is_on: bool, held: Held) -> Hsla {
        of(&self.arrow[usize::from(is_on)], held)
    }

    /// Between the two.
    pub fn line(&self, is_on: bool) -> Hsla {
        self.line[usize::from(is_on)]
    }

    /// Text and icons on it.
    pub fn ink(&self, is_on: bool) -> Hsla {
        self.ink[usize::from(is_on)]
    }

    /// A button without a colour of its own.
    pub fn flat(&self, held: Held) -> Hsla {
        of(&self.flat, held)
    }

    /// A row of a menu.
    pub fn row(&self, held: Held) -> Hsla {
        of(&self.row, held)
    }

    /// What lies over everything but a menu that is so far open.
    pub fn dim(&self, share: f32) -> Hsla {
        black().opacity(DIM * share.clamp(0., 1.))
    }
}

#[cfg(test)]
mod tests {
    use nd_theme::color::{parse_hex, to_hex};

    use super::*;
    use crate::style::StyleOptions;

    /// `docs/research/gnome/shots/quick-settings-*`, which have a menu in the dark style alone.
    #[test]
    fn they_are_gnomes() {
        for (dark, all) in [
            (
                true,
                [
                    "#48484b", "#6a6a6c", "#5a5a5e", "#3584e4", "#72a8ec", "#5396e8", "#48484b", "#5b5b5d", "#202023",
                    "#204f88", "#48484b", "#eaeaea",
                ],
            ),
            (
                false,
                [
                    "#e0e0e1", "#c3c3c4", "#d2d2d3", "#3584e4", "#5c9ce9", "#337cd4", "", "", "", "", "#e4e4e5",
                    "#222226",
                ],
            ),
        ] {
            let style = Style::new(&StyleOptions { dark, ..StyleOptions::default() });
            let paint = style.quick();
            let rest = Held::default();
            let shown = [
                paint.tile(false, rest),
                paint.line(false),
                paint.arrow(false, rest),
                paint.tile(true, rest),
                paint.line(true),
                paint.arrow(true, rest),
                paint.card,
                paint.rule,
                over(paint.dim(1.), style.shell.surface),
                over(paint.dim(1.), paint.tile(true, rest)),
                over(style.shell.track, style.shell.surface),
                style.shell.knob,
            ];
            for (shown, measured) in shown.into_iter().zip(all).filter(|(_, measured)| !measured.is_empty()) {
                let [ours, theirs] = [shown, parse_hex(measured).unwrap()].map(|colour| {
                    let colour = colour.to_rgb();
                    [colour.r, colour.g, colour.b].map(|part| part * 255.)
                });
                let off = ours.iter().zip(theirs).map(|(ours, theirs)| (ours - theirs).abs()).fold(0., f32::max);
                assert!(off <= 3., "{} for {measured}", to_hex(shown));
            }
        }
    }
}

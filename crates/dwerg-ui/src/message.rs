//! The colours of a notification's card, alone as a banner and among others in the list.

use nd_adwaita::{fade::Held, pointer::State};
use nd_gpui::gpui::Hsla;
use nd_theme::color::{mix, over, with_alpha};

use crate::style::Style;

/// How far a card goes to the colour behind it while the user looks at another app's.
const DIM: f32 = 0.4;

/// What a card is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessagePaint {
    /// The card, and the same under the pointer.
    card: [Hsla; 2],
    /// Those that lie under it.
    under: [Hsla; 2],
    /// The line inside its edge, which only a light one has.
    pub line: Option<Hsla>,
    /// The app and the time.
    pub dim: Hsla,
    /// Title and text.
    pub text: Hsla,
    button: [Hsla; 3],
    surface: Hsla,
}

impl Style {
    /// The colours of a card.
    pub fn message(&self) -> MessagePaint {
        let (surface, text) = (self.shell.surface, self.shell.text);
        let on = |share: f32, base| over(with_alpha(text, text.a * share), base);
        // GNOME makes a card lighter than what it is on. The light one is white, and goes darker under the pointer too.
        let (card, under) = match self.is_dark() {
            true => ([0.149, 0.13], [0.075, 0.045]),
            false => ([0., 0.05], [0.028, 0.075]),
        };
        let base = if self.is_dark() { surface } else { self.shell.card };
        let card = card.map(|share| on(share, base));
        MessagePaint {
            card,
            under: under.map(|share| on(share, surface)),
            line: (!self.is_dark()).then(|| on(0.1, card[0])),
            dim: on(if self.is_dark() { 0.55 } else { 0.67 }, card[0]),
            text,
            button: [0.15, 0.2, 0.26].map(|share| with_alpha(text, text.a * share)),
            surface,
        }
    }
}

impl MessagePaint {
    /// The card, with what the pointer does.
    pub fn card(&self, held: Held) -> Hsla {
        self.card[usize::from(held.hovered || held.pressed)]
    }

    /// The same so many cards down, and between two of them, and with a share of the way to the colour behind it.
    pub fn at(&self, card: Hsla, depth: f32, dim: f32) -> Hsla {
        let steps = [card, self.under[0], self.under[1]];
        let step = depth.clamp(0., 2.);
        let above = (step as usize).min(1);
        self.dimmed(mix(steps[above], steps[above + 1], step - above as f32), dim)
    }

    /// A colour with a share of the way to that behind the card.
    pub fn dimmed(&self, colour: Hsla, dim: f32) -> Hsla {
        mix(colour, self.surface, DIM * dim)
    }

    /// How opaque something on a card is with a share of that way.
    pub fn opacity(&self, dim: f32) -> f32 {
        1. - DIM * dim
    }

    /// A button on the card.
    pub fn button(&self, held: Held) -> Hsla {
        self.button[match held.state() {
            State::Pressed => 2,
            State::Hovered => 1,
            _ => 0,
        }]
    }
}

#[cfg(test)]
mod tests {
    use nd_theme::color::{parse_hex, to_hex};

    use super::*;
    use crate::style::StyleOptions;

    /// `docs/research/gnome/shots/banner-*`, `calendar-groups-*` and `calendar-expanded-*`.
    #[test]
    fn a_card_has_gnomes_colours() {
        for (dark, all) in [
            (true, ["#54545a", "#505056", "#45454a", "#3f3f44", "#b1b1b1", "#6d6d73", "#48484c"]),
            (false, ["#ffffff", "#f4f4f4", "#f4f4f5", "#eaeaeb", "#6a6a6c", "#dedede", "#fdfdfe"]),
        ] {
            let paint = Style::new(&StyleOptions { dark, ..StyleOptions::default() }).message();
            let card = paint.card(Held::default());
            let shown = [
                card,
                paint.card(Held { hovered: true, pressed: false }),
                paint.at(card, 1., 0.),
                paint.at(card, 2., 0.),
                paint.dim,
                over(paint.button(Held::default()), card),
                paint.at(card, 0., 1.),
            ];
            for (shown, measured) in shown.into_iter().zip(all) {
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

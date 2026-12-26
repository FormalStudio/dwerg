//! Where the cards of the notifications are, app by app: in a stack, or one under the other for the app that is open.

use dwerg_ui::gpui::{Pixels, SharedString, px};

/// Between cards.
const GAP: f32 = 12.;
/// How much lower and narrower at each side the cards under the first one are.
const UNDER: [(f32, f32); 3] = [(0., 0.), (10., 6.), (17., 12.)];
/// The name over the cards of the app that is open.
pub const HEADING: f32 = 44.;
/// Under the last card of that app.
const AFTER: f32 = 27.;

/// The notifications of an app.
pub struct Pile {
    pub name: SharedString,
    pub is_open: bool,
    /// Their numbers, and how high each is. The newest is first.
    pub cards: Vec<(u64, Pixels)>,
}

/// Something that the list has.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Thing {
    Card(u64),
    /// The name of an app.
    Heading(SharedString),
}

/// Where it is and how it looks there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub top: Pixels,
    /// What it is narrower at each side.
    pub inset: Pixels,
    pub high: Pixels,
    /// How many cards are over it, up to 2.
    pub depth: f32,
    /// How far it steps back for the app that is open.
    pub dim: f32,
    /// Whether it can be seen, from 0 to 1.
    pub seen: f32,
}

/// The place of everything, in the order that a reader goes through it, and how high all of it is. `em` makes a length of
/// GNOME's one of the user's.
pub fn places(piles: &[Pile], em: impl Fn(f32) -> Pixels) -> (Vec<(Thing, Spot)>, Pixels) {
    let has_open = piles.iter().any(|pile| pile.is_open);
    let (mut all, mut top) = (Vec::new(), px(0.));
    for pile in piles {
        if !all.is_empty() {
            top += em(GAP);
        }
        let spot = |top, high| Spot { top, inset: px(0.), high, depth: 0., dim: 0., seen: 1. };
        if pile.is_open {
            all.push((Thing::Heading(pile.name.clone()), spot(top, em(HEADING))));
            top += em(HEADING);
            for (i, (number, high)) in pile.cards.iter().enumerate() {
                if i > 0 {
                    top += em(GAP);
                }
                all.push((Thing::Card(*number), spot(top, *high)));
                top += *high;
            }
            top += em(AFTER);
            continue;
        }
        let Some((_, high)) = pile.cards.first() else { continue };
        let dim = if has_open { 1. } else { 0. };
        for (i, (number, _)) in pile.cards.iter().enumerate() {
            let depth = i.min(UNDER.len() - 1);
            let (lower, inset) = UNDER[depth];
            let seen = if i == depth { 1. } else { 0. };
            let spot = Spot { inset: em(inset), depth: depth as f32, dim, seen, ..spot(top + em(lower), *high) };
            all.push((Thing::Card(*number), spot));
        }
        top += *high + em(UNDER[(pile.cards.len() - 1).min(UNDER.len() - 1)].0);
    }
    (all, top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pile(name: &'static str, is_open: bool, cards: &[(u64, f32)]) -> Pile {
        Pile { name: name.into(), is_open, cards: cards.iter().map(|(number, high)| (*number, px(*high))).collect() }
    }

    fn tops(piles: &[Pile]) -> (Vec<(Thing, f32, f32)>, f32) {
        let (all, high) = places(piles, px);
        (all.into_iter().map(|(thing, spot)| (thing, spot.top.as_f32(), spot.inset.as_f32())).collect(), high.as_f32())
    }

    /// `docs/research/gnome/shots/calendar-groups-dark-1.png`, from the first card on.
    #[test]
    fn stacks_are_where_gnome_has_them() {
        let piles =
            [pile("Mail", false, &[(9, 108.)]), pile("Files", false, &[(8, 102.), (7, 141.), (6, 102.), (5, 102.)])];
        let all = [(9, 0., 0.), (8, 120., 0.), (7, 130., 6.), (6, 137., 12.), (5, 137., 12.)];
        assert_eq!(tops(&piles), (all.map(|(card, top, inset)| (Thing::Card(card), top, inset)).into(), 239.));
        let (all, _) = places(&piles, px);
        assert_eq!(all[2].1.high, px(102.), "one that is higher does not show under the first");
        assert_eq!(all.iter().map(|(_, spot)| spot.seen).collect::<Vec<_>>(), [1., 1., 1., 1., 0.]);
        assert!(all.iter().all(|(_, spot)| spot.dim == 0.));
    }

    /// `docs/research/gnome/shots/calendar-expanded-dark-1.png`.
    #[test]
    fn an_open_app_has_its_name_and_the_others_step_back() {
        let piles = [pile("Mail", false, &[(9, 108.)]), pile("Files", true, &[(8, 102.), (7, 102.), (6, 102.)])];
        let (all, high) = tops(&piles);
        let tops: Vec<_> = all.iter().map(|(_, top, _)| *top).collect();
        assert_eq!((&*tops, high), (&[0., 120., 164., 278., 392.][..], 521.));
        assert_eq!(all[1].0, Thing::Heading("Files".into()));
        let dims: Vec<_> = places(&piles, px).0.iter().map(|(_, spot)| spot.dim).collect();
        assert_eq!(dims, [1., 0., 0., 0., 0.]);
    }

    #[test]
    fn without_any_there_is_no_height() {
        assert_eq!(tops(&[]), (Vec::new(), 0.));
    }
}

//! A layout that goes on with the arrangement of another one.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{Random, layouts, output, tiles::*, w};
use dwerg_layout::{
    Arrangement, Ask, Column, Command, Desktop, Dwindle, Event, Field, Layout, Node, Output, Place, Rect, Scrolling,
    Side, Spot, WindowId,
};

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

/// Where every window is.
fn places(desktop: &Desktop) -> Vec<(WindowId, Rect)> {
    desktop.all_windows().map(|window| (window.id, window.rect)).collect()
}

/// Answers with a tree or a strip in which the windows lie in no order.
#[derive(Debug)]
struct Mixed;

impl Layout for Mixed {
    fn name(&self) -> &str {
        "mixed"
    }

    fn next(&self, _: Arrangement, _: &Event, field: &Field) -> Arrangement {
        let mut random =
            Random(field.order.iter().fold(field.area.width as u64, |sum, id| sum * 31 + u64::from(id.raw())));
        let mut next =
            if random.one_in(2) { Arrangement::Fill(layouts::wild(&mut random, 4)) } else { strip(&mut random) };
        let there = next.windows();
        // Whoever was left out comes to one that was not.
        let mut some = there.iter().copied().filter(|id| field.order.contains(id));
        match some.next() {
            Some(beside) => field.order.iter().filter(|id| !there.contains(id)).for_each(|id| {
                next.split(beside, random.pick(&SIDES).unwrap(), *id);
            }),
            None => {
                let mut all = field.order.iter().rev();
                next = Arrangement::Fill(Node::Window(*all.next().unwrap()));
                all.for_each(|id| next.split(field.order[field.order.len() - 1], random.pick(&SIDES).unwrap(), *id));
            }
        }
        next
    }
}

fn strip(random: &mut Random) -> Arrangement {
    let column = |random: &mut Random| Column {
        width: random.pick(&[0.3, 0.5, 0.8, 1.]).unwrap(),
        by_hand: random.one_in(2),
        node: layouts::wild(random, 2),
    };
    Arrangement::Strip((0..1 + random.below(5)).map(|_| column(random)).collect())
}

#[test]
fn whoever_takes_over_moves_no_window_and_then_only_the_one_that_is_moved() {
    let mut moved = 0;
    for seed in 0..400 {
        let mut random = Random(seed);
        let mut desktop = laid(&Mixed, 0);
        let rect = Rect::new(0., 0., 5000. + f64::from(random.below(2000)), 3000.);
        desktop.apply(Command::SetOutput(Output { rect, ..output(1) }));
        (1..=8).for_each(|raw| open(&mut desktop, raw));
        let on = first(&desktop);
        let strip = matches!(desktop.arrangement(on).unwrap(), Arrangement::Strip(_));
        let layout: &'static dyn Layout = if strip { &Scrolling } else { &Dwindle };
        let was = places(&desktop);
        desktop.apply(Command::TakeOver { workspace: on, layout });
        assert_eq!(places(&desktop), was, "seed {seed}");

        let (id, side) = (w(1 + random.below(8)), random.pick(&SIDES).unwrap());
        let others = |desktop: &Desktop| {
            let without = |windows: &[WindowId]| windows.iter().copied().filter(|w| *w != id).collect::<Vec<_>>();
            (without(&desktop.arrangement(on).unwrap().windows()), without(desktop.order(on)))
        };
        let was = others(&desktop);
        let changes = desktop.apply(if random.one_in(2) {
            Command::Ask { window: id, ask: Ask::Move(side) }
        } else {
            Command::Put { window: id, on, spot: Spot::At(Place::Beside(w(1 + random.below(8)), side)) }
        });
        moved += usize::from(!changes.is_empty());
        assert_eq!(others(&desktop), was, "seed {seed}");
    }
    assert!(moved > 200, "{moved}");
}

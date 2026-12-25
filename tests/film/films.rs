//! What is played in each film.

use super::{ALT, REST, SUPER, Set, T, TAB};

/// Up into the overview, back on the way because the hand changes its mind, and out of it by a window.
fn hero(style: &str) {
    let mut set = Set::new(style == "dark", "");
    set.furnish();
    set.roll(&format!("hero-{style}"));
    set.hold(700);
    set.swipe(3, &[(0., -190., 500), (0., 110., 360), (0., -320., 560)]);
    set.hold(900);
    set.still(&format!("overview-{style}"));
    set.go((930., 330.), 600);
    set.hold(350);
    set.go((420., 400.), 700);
    set.hold(250);
    set.click();
    set.hold(900);
    set.go(REST, 600);
    set.hold(300);
    set.cut();
}

/// Through the layouts and back.
fn layouts(style: &str) {
    let mut set = Set::new(style == "dark", "[tiling]\ngap = 8\nouter-gap = 8\n");
    set.furnish();
    set.roll(&format!("layouts-{style}"));
    set.hold(600);
    let choose = |set: &mut Set| {
        set.key(SUPER, true);
        set.tap(T);
        set.hold(500);
        set.key(SUPER, false);
        set.hold(1300);
    };
    choose(&mut set);
    set.still(&format!("dwindle-{style}"));
    choose(&mut set);
    set.swipe(3, &[(195., 0., 380)]);
    set.hold(900);
    set.still(&format!("strip-{style}"));
    set.swipe(3, &[(-195., 0., 380)]);
    set.hold(900);
    choose(&mut set);
    set.cut();
}

/// From app to app with Alt held.
fn switcher(style: &str) {
    let mut set = Set::new(style == "dark", "");
    set.furnish();
    set.roll(&format!("switcher-{style}"));
    set.hold(500);
    set.key(ALT, true);
    for _ in 0..3 {
        set.tap(TAB);
        set.hold(500);
        set.still(&format!("switcher-{style}"));
    }
    set.key(ALT, false);
    set.hold(900);
    set.cut();
}

macro_rules! films {
    ($($film:ident),*) => {
        $(mod $film {
            #[test]
            fn dark() {
                super::$film("dark");
            }

            #[test]
            fn light() {
                super::$film("light");
            }
        })*
    };
}

films!(hero, layouts, switcher);

//! What is drawn while windows change size: `docs/design/tiling.md` and the table in `docs/research/gnome/windows.md`.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;

use super::{carry, effects::open};
use crate::input::{keys::keys, press};
use crate::windows::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    ms, plain, rgba, shell, window_at,
};

const ALL: [f64; 4] = [0., 0., 1280., 800.];
const REST: [f64; 4] = [440., 300., 400., 200.];

/// What is brighter than the desktop behind.
fn seen(image: &Image) -> [f64; 4] {
    let pixels = image.pixels.chunks(4).enumerate();
    let at = pixels.filter(|(_, p)| p[..3].iter().any(|part| *part > 0x60));
    let at = at.map(|(i, _)| (i as u32 % image.width, i as u32 / image.width));
    let (left, top, right, bottom) = at.fold((u32::MAX, u32::MAX, 0, 0), |all, (x, y)| {
        (all.0.min(x), all.1.min(y), all.2.max(x + 1), all.3.max(y + 1))
    });
    [left, top, right - left, bottom - top].map(f64::from)
}

fn middle(image: &Image) -> [u8; 4] {
    image.part((image.width / 2, image.height / 2, 1, 1)).pixels.try_into().unwrap()
}

/// Whether the green picture is over the blue one and lets it through.
fn is_mixed(image: &Image) -> bool {
    let is_between = |part: usize| {
        let (one, other) = (rgba(BLUE)[part], rgba(GREEN)[part]);
        let at = middle(image)[part];
        at > one.min(other) + 5 && at + 5 < one.max(other)
    };
    // They have nearly the same red.
    is_between(1) && is_between(2)
}

/// A window of 400 by 200 in the middle of a display, which was asked to be maximized and has not answered.
fn asked() -> (Desk, App, Window) {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_maximized();
    app.sync();
    (desk, app, window)
}

fn answer(app: &mut App, window: &Window, size: (i32, i32), color: u32) {
    app.ack(&window.xdg);
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
}

/// The shares of the way that the four sides of a window have gone.
fn way(from: [f64; 4], to: [f64; 4], at: [f64; 4]) -> [f64; 4] {
    [0, 1, 2, 3].map(|i| (at[i] - from[i]) / (to[i] - from[i]))
}

#[test]
fn a_window_goes_to_its_new_size_with_its_old_picture_and_the_new_one_fades_in() {
    let (desk, mut app, window) = asked();
    desk.advance(ms(100));
    let image = desk.capture(1);
    // By then the curve has gone 1 - 0.6², and the four sides as far as one another.
    let gone = way(REST, ALL, seen(&image));
    assert!(gone.iter().all(|gone| (gone - 0.64).abs() < 0.02), "{gone:?}");
    assert_eq!(middle(&image), rgba(BLUE), "its picture is stretched");

    answer(&mut app, &window, (1280, 800), GREEN);
    desk.advance(ms(50));
    let image = desk.capture(1);
    let gone = way(REST, ALL, seen(&image));
    assert!(gone.iter().all(|gone| (gone - 0.84).abs() < 0.02), "it goes on where it was: {gone:?}");
    assert!(is_mixed(&image), "{:?}", middle(&image));
    desk.advance(ms(40));
    assert!(is_mixed(&desk.capture(1)), "it fades for as long as the window is on its way");
    desk.advance(ms(110));
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some(ALL));
    let costs = desk.cost(|| desk.advance(ms(1000)));
    assert!(costs.frames.is_empty(), "nothing is drawn any more");
}

#[test]
fn a_picture_that_comes_late_fades_in_a_tenth_of_a_second() {
    let (desk, mut app, window) = asked();
    desk.advance(ms(600));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(ALL), "it is stretched until its app has answered");
    answer(&mut app, &window, (1280, 800), GREEN);
    desk.advance(ms(50));
    assert!(is_mixed(&desk.capture(1)));
    desk.advance(ms(60));
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some(ALL));
}

#[test]
fn a_window_that_does_not_answer_is_seen_as_it_is_and_cut_off_at_its_place() {
    let (desk, mut app, window) = asked();
    desk.advance(ms(990));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(ALL));
    desk.advance(ms(40));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([0., 0., 400., 200.]));
    answer(&mut app, &window, (1280, 800), BLUE);
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(ALL));

    window.toplevel.unset_maximized();
    app.sync();
    desk.advance(ms(990));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(REST), "the large picture in the small place");
    desk.advance(ms(40));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(REST));
    // It answers after all, with a popup that reaches out of it, which nothing cuts off then.
    answer(&mut app, &window, (400, 200), GREEN);
    let popup = app.bare_popup(Some(&window.xdg), &app.below((200, 300), (0, 190, 200, 10)));
    app.show_popup(&popup, (200, 300), RED);
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).bounds(rgba(RED)).unwrap()[3], 300.);
}

#[test]
fn a_window_that_turns_on_its_way_does_not_jump() {
    let (desk, mut app, window) = asked();
    desk.advance(ms(80));
    let there = seen(&desk.capture(1));
    assert!(there[2] > 700. && there[2] < 1100., "{there:?}");
    window.toplevel.unset_maximized();
    app.sync();
    desk.frame();
    // It still has its speed, and has a way of 880 across and 600 down.
    let turned = seen(&desk.capture(1));
    let apart = [0, 1, 2, 3].map(|i| (turned[i] - there[i]).abs());
    assert!(apart.iter().all(|apart| *apart < 120.), "{there:?} {turned:?}");
    desk.advance(ms(8));
    let on = seen(&desk.capture(1));
    assert!(on[2] > there[2] && on[3] > there[3], "it goes on as it was before it turns: {there:?} {on:?}");
    desk.advance(ms(600));
    assert_eq!(seen(&desk.capture(1)), REST);
}

#[test]
fn with_reduced_motion_only_the_pictures_fade() {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: "motion.reduced = true\nwindows.round-corners = false".into() });
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_maximized();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(ALL));
    answer(&mut app, &window, (1280, 800), GREEN);
    desk.advance(ms(50));
    assert!(is_mixed(&desk.capture(1)));
    desk.advance(ms(60));
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some(ALL));
}

#[test]
fn a_window_that_gets_another_size_while_it_is_minimized_goes_on_to_the_corner() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(60));
    let there = seen(&desk.capture(1));
    assert!(there[2] < 380., "{there:?}");
    window.toplevel.set_maximized();
    app.sync();
    for _ in 0..25 {
        desk.advance(ms(16));
        let image = desk.capture(1);
        assert!(image.bounds(rgba(BLUE)).is_none_or(|[.., width, _]| width <= there[2]), "{:?}", seen(&image));
    }
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), None);
}

/// Its app draws nothing while it is minimized, and has as long as any other from when it is seen.
#[test]
fn a_window_that_got_its_size_while_it_was_minimized_is_stretched_when_it_comes_back() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(600));
    window.toplevel.set_maximized();
    app.sync();
    desk.advance(ms(2_000));
    let mut shell = shell(&desk);
    shell.bind::<ZwlrForeignToplevelManagerV1>();
    shell.sync();
    shell.heard.listed[0].activate(&shell.seat);
    shell.sync();
    desk.advance(ms(900));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(ALL));
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([0., 0., 400., 200.]));
}

#[test]
fn a_window_that_is_stretched_goes_straight_to_the_corner() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    carry(&desk, &mut app, &window, (450., 320.), (1270., 400.));
    desk.advance(ms(500));
    assert_eq!(seen(&desk.capture(1)), [640., 0., 640., 800.], "its app has not answered");
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(60));
    let [left, _, width, _] = seen(&desk.capture(1));
    assert!((10. ..600.).contains(&width) && (left - width).abs() < 12., "{left} {width}");
}

/// The old picture is only looked at.
#[test]
fn the_pointer_goes_through_an_old_picture_where_the_new_one_lets_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let behind = window_at(&desk, &mut app, "behind", (100., 100.), (200, 200), RED);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_maximized();
    app.sync();
    desk.advance(ms(600));
    let region = app.compositor.create_region(&app.handle, ());
    region.add(640, 0, 640, 800);
    window.surface.set_input_region(Some(&region));
    answer(&mut app, &window, (1280, 800), GREEN);
    desk.advance(ms(50));
    assert!(is_mixed(&desk.capture(1)));
    app.forget();
    desk.control(&Command::Pointer { x: 200., y: 200. });
    app.sync();
    let entered = app.last(&app.pointer, "Enter").map(ToOwned::to_owned).unwrap_or_default();
    assert!(entered.contains(&format!("{:?}", behind.surface)), "{entered}");
}

/// Its app hears of the second one before it has answered the first.
#[test]
fn a_window_waits_anew_for_each_size() {
    let (desk, app, _window) = asked();
    desk.advance(ms(600));
    press(&desk, &keys(&"Super+Left".parse().unwrap()));
    desk.advance(ms(900));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([0., 0., 640., 800.]));
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([0., 0., 400., 200.]));
    drop(app);
}

#[test]
fn an_answer_in_the_old_size_has_nothing_to_fade_over() {
    let (desk, mut app, window) = asked();
    desk.advance(ms(100));
    answer(&mut app, &window, (400, 200), GREEN);
    desk.frame();
    let image = desk.capture(1);
    let [left, top, ..] = seen(&image);
    assert_eq!(image.at(left as u32 + 20, top as u32 + 20), rgba(GREEN));
}

#[test]
fn nothing_stays_of_a_size_that_was_answered_while_the_one_before_faded() {
    let (desk, mut app, window) = asked();
    let nodes = desk.report().scene;
    for _ in 0..3 {
        answer(&mut app, &window, (1280, 800), GREEN);
        desk.advance(ms(40));
        window.toplevel.unset_maximized();
        app.sync();
        answer(&mut app, &window, (400, 200), BLUE);
        desk.advance(ms(40));
        window.toplevel.set_maximized();
        app.sync();
    }
    answer(&mut app, &window, (1280, 800), GREEN);
    desk.advance(ms(1_000));
    assert_eq!(desk.report().scene, nodes);
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some(ALL));
}

/// A red window that a green part of its own covers.
#[test]
fn a_window_fades_in_as_one_picture() {
    let (desk, mut app, window) = asked();
    let part = app.surface();
    let _role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    app.paint(&part, (1280, 800), GREEN);
    part.commit();
    answer(&mut app, &window, (1280, 800), RED);
    desk.advance(ms(60));
    let image = desk.capture(1);
    assert!(is_mixed(&image) && middle(&image)[0] < 0x50, "red shows through: {:?}", middle(&image));
}

/// It draws in the new size before anybody asks, and is a game that covers its display from then on.
#[test]
fn a_game_that_makes_itself_as_large_as_its_display_is_there_at_once() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = app.bare_window();
    window.toplevel.set_app_id("steam_app_620".into());
    app.paint(&window.surface, (400, 200), BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(300));
    app.paint(&window.surface, (1280, 800), GREEN);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some(ALL));
    assert_eq!(desk.report().fullscreen, [1]);
}

/// Some draw their shadow themselves, around what is their window.
#[test]
fn what_an_app_draws_around_its_window_shrinks_with_it() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    window.toplevel.set_maximized();
    app.sync();
    window.xdg.set_window_geometry(40, 40, 1280, 800);
    answer(&mut app, &window, (1360, 880), BLUE);
    desk.advance(ms(500));
    window.toplevel.unset_maximized();
    app.sync();
    desk.advance(ms(500));
    window.xdg.set_window_geometry(0, 0, 400, 200);
    answer(&mut app, &window, (400, 200), GREEN);
    desk.advance(ms(16));
    let [left, top, width, height] = seen(&desk.capture(1));
    let [across, down] = [40. * 400. / 1280., 40. * 200. / 800.];
    let around = [REST[0] - across, REST[1] - down, REST[2] + 2. * across, REST[3] + 2. * down];
    let is = [left, top, width, height];
    assert!(is.iter().zip(around).all(|(is, around)| (is - around).abs() <= 1.), "{is:?} {around:?}");
}

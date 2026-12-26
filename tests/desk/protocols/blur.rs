//! What is behind a see-through part of a window.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
};

use crate::windows::{
    GREEN, app,
    client::{App, Window},
    ms, plain, rgba, window_at,
};

const WHITE: u32 = 0xffff_ffff;
const SEE_THROUGH: u32 = 0;

type Part = (i32, i32, i32, i32);

fn set_region(app: &App, effect: &ExtBackgroundEffectSurfaceV1, parts: &[Part]) {
    let region = app.compositor.create_region(&app.handle, ());
    parts.iter().for_each(|(x, y, width, height)| region.add(*x, *y, *width, *height));
    effect.set_blur_region(Some(&region));
    region.destroy();
}

/// A see-through window of 200 by 100 over the edge between dark and white, which is in its middle.
fn sidebar(desk: &Desk, app: &mut App, parts: &[Part]) -> (Window, ExtBackgroundEffectSurfaceV1) {
    sidebar_of(desk, app, (200, 100), parts)
}

fn sidebar_of(desk: &Desk, app: &mut App, size: (i32, i32), parts: &[Part]) -> (Window, ExtBackgroundEffectSurfaceV1) {
    window_at(desk, app, "behind", (200., 0.), (200, 200), WHITE);
    let effects: ExtBackgroundEffectManagerV1 = app.bind();
    let window = window_at(desk, app, "app", (100., 50.), size, SEE_THROUGH);
    let effect = effects.get_background_effect(&window.surface, &app.handle, ());
    set_region(app, &effect, parts);
    window.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    (window, effect)
}

/// Whether the edge behind the window is blurred in this row of it.
fn is_blurred(image: &Image, row: u32) -> bool {
    let light = |x: u32| image.at(x, 50 + row)[0];
    let (left, right) = (light(196), light(204));
    assert!((left < 40 && right == 255) || (left > 60 && right < 200), "{left} and {right}");
    left > 60
}

#[test]
fn what_an_app_asks_for_is_blurred_and_nothing_beside_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(0, 0, 200, 30), (0, 60, 200, 40)]);
    let image = desk.capture(1);
    assert_eq!([10, 29, 30, 59, 60, 95].map(|row| is_blurred(&image, row)), [true, true, false, false, true, true]);

    set_region(&app, &effect, &[(0, 30, 200, 30)]);
    app.sync();
    desk.frame();
    assert!(is_blurred(&desk.capture(1), 10), "it goes with a commit");
    window.surface.commit();
    app.sync();
    desk.frame();
    let image = desk.capture(1);
    assert_eq!([10, 45, 80].map(|row| is_blurred(&image, row)), [false, true, false]);
    effect.destroy();
    window.surface.commit();
    app.sync();
    desk.frame();
    assert!(!is_blurred(&desk.capture(1), 45));
}

/// Whichever of its surfaces asks, the lowest that does so for anything has it.
#[test]
fn a_region_with_nothing_in_it_does_not_stand_in_the_way_of_another() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[]);
    let part = app.compositor.create_surface(&app.handle, ());
    let _role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    let of_part = app.bind::<ExtBackgroundEffectManagerV1>().get_background_effect(&part, &app.handle, ());
    set_region(&app, &of_part, &[(0, 0, 200, 100)]);
    app.paint(&part, (200, 100), SEE_THROUGH);
    part.commit();
    for nothing in [&[][..], &[(300, 0, 50, 50)]] {
        set_region(&app, &effect, nothing);
        window.surface.commit();
        app.sync();
        desk.frame();
        assert!(is_blurred(&desk.capture(1), 50), "{nothing:?}");
    }
}

#[test]
fn a_window_costs_one_blur_however_many_parts_it_has() {
    let desk = Desk::start(&["640x480"]);
    plain(&desk);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(0, 0, 200, 100)]);
    let mut cost = |parts: &[Part]| {
        set_region(&app, &effect, parts);
        window.surface.commit();
        app.sync();
        desk.cost(|| desk.advance(ms(100))).passes()
    };
    let one = cost(&[(0, 0, 200, 99)]);
    let rows: Vec<_> = (0..50).map(|y| (y % 7, y * 2, 190, 1)).collect();
    assert_eq!(cost(&rows), one);
}

#[test]
fn a_region_of_a_hundred_thousand_rectangles_is_gone_through_once() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(0, 0, 200, 100)]);
    let gone_through = |app: &mut App| {
        desk.control(&Command::Reset);
        window.surface.commit();
        app.sync();
        desk.report().rectangles
    };
    assert_eq!(gone_through(&mut app), 1);
    let region = app.compositor.create_region(&app.handle, ());
    for i in 0..100_000 {
        region.add(i % 200, i % 100, 1, 1);
        app.push();
    }
    effect.set_blur_region(Some(&region));
    // One is the box around all of them, which is what is laid.
    assert_eq!(gone_through(&mut app), 100_000 + 1);
    assert_eq!(gone_through(&mut app), 1);
}

#[test]
fn an_app_has_time_to_draw_itself_opaque_when_blur_ends() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(0, 0, 200, 100)]);
    let manager: ExtBackgroundEffectManagerV1 = app.bind();
    app.sync();
    assert!(app.last(&manager, "Capabilities").unwrap().contains("Blur"));

    // It draws anew: every picture is blurred, or the opaque one.
    desk.control(&Command::SavePower(true));
    app.sync();
    assert!(!app.last(&manager, "Capabilities").unwrap().contains("Blur"));
    desk.advance(ms(100));
    assert!(is_blurred(&desk.capture(1), 50));
    effect.set_blur_region(None);
    app.paint(&window.surface, (200, 100), GREEN);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(196, 100), rgba(GREEN));
    desk.advance(ms(500));
    assert!(!desk.log().contains("did not draw"));

    desk.control(&Command::SavePower(false));
    app.sync();
    assert!(app.last(&manager, "Capabilities").unwrap().contains("Blur"));
    set_region(&app, &effect, &[(0, 0, 200, 100)]);
    app.paint(&window.surface, (200, 100), SEE_THROUGH);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert!(is_blurred(&desk.capture(1), 50));

    // It never does.
    desk.control(&Command::Settings { toml: "[appearance]\nblur = 0.0\n".into() });
    desk.advance(ms(240));
    assert!(is_blurred(&desk.capture(1), 50));
    desk.advance(ms(40));
    assert!(!is_blurred(&desk.capture(1), 50));
    assert_eq!(desk.log().matches("did not draw").count(), 1);
}

#[test]
fn blur_that_comes_back_in_time_was_never_gone() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    sidebar(&desk, &mut app, &[(0, 0, 200, 100)]);
    desk.control(&Command::SavePower(true));
    desk.advance(ms(100));
    desk.control(&Command::SavePower(false));
    desk.advance(ms(500));
    assert!(is_blurred(&desk.capture(1), 50));
    assert!(!desk.log().contains("did not draw"));
}

/// The numbers and how many there are is the app's to say, and costs only itself.
#[test]
fn a_region_without_measure_harms_nobody() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(i32::MIN, 0, i32::MAX, i32::MAX), (0, 0, i32::MAX, 40)]);
    let image = desk.capture(1);
    assert_eq!([10, 60].map(|row| is_blurred(&image, row)), [true, false]);

    // The box around so many that no window needs them.
    let rows: Vec<_> = (0..3000).map(|i| (i % 200, 20 + i % 40, 1, 1)).collect();
    set_region(&app, &effect, &rows);
    window.surface.commit();
    app.sync();
    desk.frame();
    let image = desk.capture(1);
    assert_eq!([10, 40, 80].map(|row| is_blurred(&image, row)), [false, true, false]);
}

/// How many bytes a GPU has given for what can be made again.
fn caches(desk: &Desk, gpu: u32) -> u64 {
    desk.report().memory.iter().find(|(of, _)| *of == gpu).unwrap().1[1]
}

const HIGH: (i32, i32) = (200, 300);
const ALL_OF_IT: Part = (0, 0, 200, 300);

#[test]
fn what_was_blurred_before_goes_when_the_gpu_has_no_memory_for_the_next_one() {
    let needs = {
        let desk = Desk::start(&["640x480"]);
        let mut app = app(&desk);
        sidebar_of(&desk, &mut app, HIGH, &[ALL_OF_IT]);
        caches(&desk, 0)
    };
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let (window, effect) = sidebar(&desk, &mut app, &[(0, 0, 200, 100)]);
    effect.destroy();
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.advance(ms(500));
    assert!(caches(&desk, 0) > 0, "it is kept for the next one");
    desk.control(&Command::LimitBlurs(0, needs));
    sidebar_of(&desk, &mut app, HIGH, &[ALL_OF_IT]);
    assert!(is_blurred(&desk.capture(1), 50));
    assert!(caches(&desk, 0) <= needs);
    assert!(desk.log().contains("a frame was not shown"), "there was memory for both");
}

#[test]
fn a_gpu_without_memory_keeps_its_picture_and_the_other_one_goes_on() {
    let desk = Desk::start(&["640x480", "640x480+gpu=1"]);
    let mut app = app(&desk);
    let behind = window_at(&desk, &mut app, "behind", (200., 0.), (200, 200), GREEN);
    let window = window_at(&desk, &mut app, "app", (100., 50.), HIGH, SEE_THROUGH);
    app.sync();
    desk.advance(ms(1000));
    desk.control(&Command::LimitBlurs(0, 0));
    desk.control(&Command::Reset);
    let effects: ExtBackgroundEffectManagerV1 = app.bind();
    let effect = effects.get_background_effect(&window.surface, &app.handle, ());
    set_region(&app, &effect, &[ALL_OF_IT]);
    window.surface.commit();
    app.paint(&behind.surface, (200, 200), WHITE);
    behind.surface.commit();
    window_at(&desk, &mut app, "other", (740., 100.), (100, 100), GREEN);
    desk.advance(ms(1000));
    assert!(desk.log().contains("a frame was not shown"));
    assert_eq!(caches(&desk, 0), 0);
    // The picture of a headless display is drawn into again and again, so what was shown is in the list alone.
    let shown = |output| desk.report().frames.iter().filter(|frame| frame.output == output).count();
    assert_eq!(shown(1), 0, "a frame without its blur was shown");
    assert!(shown(2) > 0, "the other display waits");
    assert!(desk.capture(2).bounds(rgba(GREEN)).is_some());

    desk.control(&Command::LimitBlurs(0, u64::MAX));
    desk.advance(ms(6000));
    assert!(shown(1) > 0);
    assert!(is_blurred(&desk.capture(1), 50));
    assert!(caches(&desk, 0) > 0);
}

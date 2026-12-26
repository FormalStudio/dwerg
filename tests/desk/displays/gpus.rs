//! Displays on two GPUs. Each has its own renderer, which has none of the other one's pictures.

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use super::{
    BLUE, RED,
    comes::{GREEN, PAPER, bar, come, pictures, stage},
    ms, on, two,
};
use crate::windows::{app, plain, rgba, window_at};

/// How many pictures the second GPU has.
fn guests(desk: &Desk) -> usize {
    desk.report().pictures.iter().find(|(gpu, _)| *gpu == 1).map_or(0, |(_, pictures)| *pictures)
}

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

#[test]
fn a_window_over_a_border_is_drawn_by_both_gpus_and_leaves_the_one_that_does_not_show_it() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 300.), (300, 200), BLUE);
    desk.control(&Command::Pointer { x: 50., y: 50. });
    desk.advance(ms(1000));
    let before = guests(&desk);
    let blue = |output| desk.capture(output).bounds(rgba(BLUE)).map(|[.., width, _]| width);
    assert_eq!([blue(1), blue(2)], [Some(300.), None]);
    window_moves(&desk, 1130.);
    assert_eq!([blue(1), blue(2)], [Some(150.), Some(150.)]);
    assert_eq!(guests(&desk), before + 1);
    // Both have what it draws next.
    app.paint(&window.surface, (300, 200), RED);
    window.surface.commit();
    app.sync();
    desk.advance(ms(100));
    let red = |output| desk.capture(output).bounds(rgba(RED)).map(|[.., width, _]| width);
    assert_eq!([red(1), red(2)], [Some(150.), Some(150.)]);
    window_moves(&desk, 100.);
    desk.advance(ms(9000));
    assert_eq!(guests(&desk), before + 1, "it may come back");
    desk.advance(ms(2000));
    assert_eq!(guests(&desk), before);
    window_moves(&desk, 1130.);
    assert_eq!([red(1), red(2)], [Some(150.), Some(150.)]);
}

/// Has the first window begin there, with a middle that stays on its display.
fn window_moves(desk: &Desk, x: f64) {
    let [left, top, ..] = desk.report().places[0].1;
    let grab = (left + 20., top + 20.);
    desk.control(&Command::Key { code: super::SUPER, pressed: true });
    desk.control(&Command::Pointer { x: grab.0, y: grab.1 });
    desk.control(&Command::Button { code: super::LEFT, pressed: true });
    desk.control(&Command::Pointer { x: x + 20., y: grab.1 });
    desk.control(&Command::Button { code: super::LEFT, pressed: false });
    desk.control(&Command::Key { code: super::SUPER, pressed: false });
    desk.advance(ms(1000));
    assert_eq!(desk.report().places[0].1[0], x);
}

#[test]
fn a_gpu_that_opens_later_has_the_wallpaper_the_panel_and_the_windows_it_shows() {
    let (desk, mut shell) = stage();
    say(&desk, "appearance.wallpaper = \"#203040\"\nbar.displays = \"all\"\nwindows.round-corners = false");
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (1130., 300.), (300, 200), BLUE);
    assert_eq!(desk.report().pictures.len(), 1);
    come(&desk, "800x600+gpu=1");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    let first = desk.capture(2);
    assert_eq!([first.at(400, 10), first.at(400, 300)], [GREEN, PAPER].map(rgba));
    assert_eq!(first.bounds(rgba(BLUE)), None);
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(1000));
    let picture = desk.capture(2);
    assert_eq!([picture.at(400, 10), picture.at(400, 400)], [GREEN, PAPER].map(rgba));
    let [left, .., width, _] = desk.report().places[0].1;
    assert_eq!(picture.bounds(rgba(BLUE)).map(|[.., width, _]| width), Some(left + width - 1280.));
}

#[test]
fn a_window_that_nobody_draws_any_more_goes_to_the_other_gpu_and_comes_back() {
    let (desk, _app, _window) = two();
    let blue = |output| desk.capture(output).bounds(rgba(BLUE)).is_some();
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(3000));
    assert_eq!((on(&desk), blue(1)), (1, true));
    // Longer than its picture stays behind.
    desk.advance(ms(20_000));
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(1000));
    assert_eq!((on(&desk), blue(1), blue(2)), (2, false, true));
}

#[test]
fn a_window_of_a_gpu_that_is_gone_is_seen_on_the_one_that_is_left() {
    let (desk, _app, _window) = two();
    // Longer than its picture stays on the first one.
    desk.advance(ms(20_000));
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::CloseGpu(1));
    desk.advance(ms(3000));
    assert_eq!(on(&desk), 1);
    assert!(desk.capture(1).bounds(rgba(BLUE)).is_some());
}

#[test]
fn a_mirror_on_another_gpu_shows_all_that_the_primary_display_does() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    say(&desk, "appearance.wallpaper = \"#203040\"\n[[display]]\nmodel = 'Headless 2'\nuse = 'mirror'\n");
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 300.), (300, 200), BLUE);
    desk.advance(ms(2000));
    let [one, two] = [1, 2].map(|output| desk.capture(output));
    assert_eq!([two.at(700, 700), two.at(250, 400)], [PAPER, BLUE].map(rgba));
    assert!(one.pixels == two.pixels);
}

#[test]
fn a_gpu_that_cannot_read_a_window_gets_its_picture_from_the_other() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    plain(&desk);
    desk.control(&Command::Unread(1));
    let mut app = app(&desk);
    // Its own display is the one of that GPU.
    let window = window_at(&desk, &mut app, "app", (1230., 300.), (300, 200), BLUE);
    desk.control(&Command::Pointer { x: 50., y: 50. });
    desk.advance(ms(1000));
    let widths = |color| [1, 2].map(|output| desk.capture(output).bounds(rgba(color)).map(|[.., width, _]| width));
    assert_eq!(widths(BLUE), [Some(50.), Some(250.)]);
    app.paint(&window.surface, (300, 200), RED);
    window.surface.commit();
    app.sync();
    desk.advance(ms(100));
    assert_eq!(widths(RED), [Some(50.), Some(250.)]);
}

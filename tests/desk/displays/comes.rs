//! A display on its way: its first picture, what waits for that, and what is left when it does not come.

use std::time::Duration;

use dwerg_comp::{
    ClockKind,
    control::{Client, Command},
};
use dwerg_protocol::client::dwerg_shell_v1::Role;
use dwerg_test::{Desk, DeskOptions, Image};

use super::{A, BLUE, key, lose_and, ms, on, place, two};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor};

use crate::guests::layers;
use crate::windows::{
    app,
    client::{App, Part, Window},
    rgba, shell, window_at,
};

pub(super) const GREEN: u32 = 0xff2e_c27e;
pub(super) const PAPER: u32 = 0xff20_3040;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const NONE: [(u32, bool); 0] = [];

/// A bar for each display.
const BARS: &str = "appearance.wallpaper = \"#203040\"\nbar.displays = \"all\"\n";

/// A display with a wallpaper and its panel, and the shell.
pub(super) fn stage() -> (Desk, App) {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: BARS.into() });
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (1280, 32), GREEN);
    desk.advance(ms(1000));
    (desk, shell)
}

/// The panel of the display that was announced last, without a picture.
pub(super) fn bar(shell: &mut App) -> Part {
    shell.sync();
    let index = shell.count("wl_output") + shell.heard.removed.len() - 1;
    let output = shell.output(index);
    shell.outputs.push(output);
    let index = shell.outputs.len() - 1;
    shell.part(Role::Panel, "", Some(index), (0, 32))
}

pub(super) fn come(desk: &Desk, output: &str) {
    desk.control(&Command::Come { output: output.into() });
}

/// Once the display that stays has had its next frame, behind which a first picture is drawn.
pub(super) fn pictures(desk: &Desk) -> Vec<(u32, bool)> {
    desk.advance(ms(17));
    pictures_now(desk)
}

fn pictures_now(desk: &Desk) -> Vec<(u32, bool)> {
    // What is to be done in this turn is done when the clock moves.
    desk.advance(Duration::from_nanos(1));
    desk.report().first_pictures
}

pub(super) fn outputs(desk: &Desk) -> Vec<u32> {
    desk.report().outputs.iter().map(|output| output.number).collect()
}

pub(super) fn count(app: &mut App) -> usize {
    app.sync();
    app.count("wl_output")
}

#[test]
fn a_display_is_lit_with_its_wallpaper_and_its_panel_and_apps_see_it_then() {
    let (desk, mut shell) = stage();
    let mut app = app(&desk);
    assert_eq!(count(&mut app), 1);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    assert_eq!((count(&mut shell), count(&mut app)), (2, 1));
    assert_eq!(pictures(&desk), NONE);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    let picture = desk.capture(2);
    assert_eq!([picture.at(400, 10), picture.at(400, 300)], [GREEN, PAPER].map(rgba));
    assert_eq!((outputs(&desk), count(&mut app)), (vec![1], 1));
    desk.control(&Command::Lit { output: 2 });
    assert_eq!((outputs(&desk), count(&mut app), count(&mut shell)), (vec![1, 2], 2, 2));
    desk.advance(ms(1000));
    assert_eq!(pictures(&desk).len(), 1);
    let picture = desk.capture(2);
    assert_eq!([picture.at(400, 10), picture.at(400, 300)], [GREEN, PAPER].map(rgba), "and nothing fades");
}

#[test]
fn a_display_that_becomes_the_primary_one_takes_the_bar_over() {
    let (desk, mut shell) = stage();
    let toml = "appearance.wallpaper = \"#203040\"\n[[display]]\nmodel = 'Headless 2'\nprimary = true";
    desk.control(&Command::Settings { toml: toml.into() });
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    let bars = || [(1, 640), (2, 400)].map(|(display, x)| desk.capture(display).at(x, 10) == rgba(GREEN));
    assert_eq!(bars(), [true, true], "the first picture has it, and the other is the primary one until then");
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(17));
    assert_eq!(bars(), [false, true]);
}

#[test]
fn a_display_that_gets_no_bar_waits_for_none() {
    let (desk, mut shell) = stage();
    desk.control(&Command::Settings { toml: "appearance.wallpaper = \"#203040\"".into() });
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    assert_eq!(pictures(&desk), [(2, true)]);
    desk.control(&Command::Lit { output: 2 });
    shell.fill(&panel, (800, 32), GREEN);
    desk.advance(ms(1000));
    assert_eq!(desk.capture(2).at(400, 10), rgba(PAPER));
}

#[test]
fn a_display_waits_half_a_second_for_its_panel_which_then_fades_in_where_it_has_room() {
    let (desk, mut shell) = stage();
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    desk.advance(ms(499));
    assert_eq!(pictures_now(&desk), NONE);
    desk.advance(ms(2));
    assert_eq!(pictures(&desk), [(2, true)]);
    assert_eq!(desk.capture(2).at(400, 10), rgba(PAPER));
    desk.control(&Command::Lit { output: 2 });
    desk.control(&Command::Pointer { x: 1600., y: 300. });
    let mut app = app(&desk);
    let window = app.bare_window();
    window.toplevel.set_maximized();
    window.surface.commit();
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (800, 568), BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(100));
    assert_eq!(desk.report().places[0].1, [1280., 32., 800., 568.]);
    app.sync();
    app.forget();
    shell.fill(&panel, (800, 32), GREEN);
    desk.advance(ms(50));
    let half = desk.capture(2).at(400, 10);
    assert!(half != rgba(PAPER) && half != rgba(GREEN), "{half:?}");
    desk.advance(ms(300));
    assert_eq!(desk.capture(2).at(400, 10), rgba(GREEN));
    app.sync();
    assert_eq!(app.told(&window.xdg), [""; 0], "nothing moves for it");
}

/// Not at a login, where the bar comes in the light.
#[test]
fn the_first_display_waits_five_seconds_for_its_panel() {
    let desk = Desk::start(&[]);
    let _shell = shell(&desk);
    come(&desk, "800x600");
    desk.advance(ms(4999));
    assert_eq!(pictures_now(&desk), NONE);
    desk.advance(ms(2));
    assert_eq!(pictures(&desk), [(1, true)]);
}

#[test]
fn a_panel_that_comes_when_the_time_is_over_gives_one_picture() {
    for early in [0, 1] {
        let (desk, mut shell) = stage();
        come(&desk, "800x600");
        let panel = bar(&mut shell);
        desk.advance(ms(500 - early));
        shell.paint(&panel.surface, (800, 32), GREEN);
        panel.surface.commit();
        shell.flush();
        desk.advance(ms(early));
        desk.advance(ms(1000));
        assert_eq!(pictures(&desk), [(2, true)]);
    }
}

#[test]
fn a_mode_that_is_refused_makes_its_picture_void() {
    let (desk, mut shell) = stage();
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    desk.advance(ms(450));
    desk.control(&Command::Refuse { output: 2, size: (640, 480) });
    desk.advance(ms(140));
    assert_eq!(pictures_now(&desk).len(), 1, "the panel is as wide as before");
    shell.fill(&panel, (640, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true), (2, true)]);
    let picture = desk.capture(2);
    assert_eq!((picture.width, picture.at(400, 10), picture.at(400, 300)), (640, rgba(GREEN), rgba(PAPER)));

    desk.control(&Command::Refuse { output: 2, size: (320, 240) });
    desk.advance(ms(149));
    assert_eq!(pictures_now(&desk).len(), 2);
    desk.advance(ms(2));
    assert_eq!(pictures(&desk).len(), 3, "the first half second is long over");
    desk.control(&Command::Lit { output: 2 });
    assert_eq!(outputs(&desk), [1, 2]);
}

#[test]
fn nothing_is_left_of_a_display_that_stays_away() {
    for lit in [false, true] {
        let (desk, mut shell) = stage();
        let mut app = app(&desk);
        come(&desk, "800x600");
        let mut panel = bar(&mut shell);
        for again in 1..4 {
            if lit {
                shell.fill(&panel, (800, 32), GREEN);
                assert_eq!(pictures(&desk).len(), again);
            }
            desk.control(&Command::StayAway { output: 2 });
            shell.sync();
            assert_eq!(shell.heard.removed.len(), again);
            assert!(shell.last(&panel.role, "Finished").is_some());
            // The same monitor at once, which is announced anew and has all of the time.
            desk.control(&Command::ComeBack { output: 2 });
            panel = bar(&mut shell);
            desk.advance(ms(400));
        }
        desk.control(&Command::StayAway { output: 2 });
        desk.advance(ms(1000));
        assert_eq!(pictures(&desk).len(), if lit { 3 } else { 0 });
        assert_eq!((outputs(&desk), count(&mut app)), (vec![1], 1));
        assert_eq!(desk.report().surfaces.len(), 1);
    }
}

#[test]
fn of_two_that_come_together_one_may_need_longer() {
    let (desk, mut shell) = stage();
    come(&desk, "800x600");
    let first = bar(&mut shell);
    come(&desk, "640x480");
    let second = bar(&mut shell);
    shell.fill(&first, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    shell.fill(&second, (640, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true), (3, true)]);
    desk.control(&Command::Refuse { output: 2, size: (320, 240) });
    desk.control(&Command::Lit { output: 3 });
    assert_eq!(outputs(&desk), [1, 3]);
    shell.fill(&first, (320, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true), (3, true), (2, true)]);
    desk.control(&Command::Lit { output: 2 });
    assert_eq!(outputs(&desk), [1, 2, 3]);
}

#[test]
fn a_lock_that_comes_while_a_display_waits_is_all_that_it_shows() {
    let (desk, mut shell) = stage();
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    desk.advance(ms(200));
    desk.control(&Command::Lock(true));
    shell.fill(&panel, (800, 32), GREEN);
    desk.advance(ms(299));
    assert_eq!(pictures_now(&desk), NONE, "the panel does not belong in it");
    desk.advance(ms(2));
    assert_eq!(pictures(&desk), [(2, true)]);
    assert_eq!(desk.capture(2).bounds(BLACK), Some([0., 0., 800., 600.]));
}

#[test]
fn a_lock_makes_a_picture_void_that_is_not_seen_yet() {
    let (desk, mut shell) = stage();
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    desk.control(&Command::Lock(true));
    assert_eq!(pictures(&desk), [(2, true), (2, true)]);
    assert_eq!(desk.capture(2).bounds(BLACK), Some([0., 0., 800., 600.]));
    desk.control(&Command::Lit { output: 2 });
    assert_eq!(outputs(&desk), [1, 2]);

    come(&desk, "640x480");
    let mut lock = App::new(desk.connect_as(Client::Lock).connection.clone());
    let shown = lock.part(Role::Lock, "", Some(2), (0, 0));
    lock.fill(&shown, (640, 480), BLUE);
    assert_eq!(pictures(&desk).last(), Some(&(3, true)));
    assert_eq!(desk.capture(3).bounds(rgba(BLUE)), Some([0., 0., 640., 480.]));
}

#[test]
fn a_display_that_is_held_is_not_waited_for_by_the_lock_and_comes_back_with_it() {
    let (desk, _app, _window) = two();
    lose_and(&desk, &Command::Lock(true));
    desk.frame();
    assert_eq!(desk.report().locked, (true, true));
    desk.advance(ms(60_000));
    assert_eq!(on(&desk), 2, "nobody has seen that it is gone");
    // What is typed is for the lock.
    key(&desk, A);
    assert_eq!(on(&desk), 2);
    desk.control(&Command::ComeBack { output: 2 });
    desk.advance(ms(501));
    assert_eq!(pictures(&desk), [(2, true)]);
    assert_eq!(desk.capture(2).bounds(BLACK), Some([0., 0., 1280., 800.]));
    desk.control(&Command::Lit { output: 2 });
    assert_eq!(desk.report().locked, (true, false));
    desk.frame();
    assert_eq!(desk.report().locked, (true, true), "with a frame of its own, though it looks the same");
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::Lock(false));
    assert_eq!(on(&desk), 1, "and then it is known at once");
}

#[test]
fn a_display_that_is_back_in_time_shows_its_windows_after_its_first_picture() {
    let (desk, mut app, window) = two();
    lose_and(&desk, &Command::ComeBack { output: 2 });
    assert_eq!(pictures(&desk), [(2, true)]);
    assert_eq!(desk.capture(2).bounds(rgba(BLUE)), None);
    desk.advance(ms(1000));
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(3000));
    assert_eq!(on(&desk), 2);
    assert!(desk.capture(2).bounds(rgba(BLUE)).is_some());
    app.sync();
    assert_eq!(app.told(&window.xdg), [""; 0]);
}

/// What the pointer of an app was told since the last call.
fn hears(app: &mut App) -> Vec<String> {
    app.sync();
    let told = app.told(&app.pointer).into_iter().map(str::to_owned).collect();
    app.forget();
    told
}

#[test]
fn a_display_that_comes_moves_none_of_those_that_are_lit() {
    // The second one is the left one, or the first.
    for second in [true, false] {
        let desk = Desk::start(&[]);
        come(&desk, "1280x800");
        come(&desk, "800x600");
        desk.advance(ms(5100));
        if second {
            desk.control(&Command::StayAway { output: 1 });
        }
        desk.control(&Command::Lit { output: 2 });
        if second {
            desk.control(&Command::ComeBack { output: 1 });
            desk.advance(ms(600));
        }
        desk.control(&Command::Lit { output: 1 });
        let mut app = app(&desk);
        let _window = window_at(&desk, &mut app, "app", (100., 300.), (300, 200), BLUE);
        desk.control(&Command::Pointer { x: 200., y: 400. });
        desk.advance(ms(100));
        hears(&mut app);
        come(&desk, "640x480");
        desk.control(&Command::Pointer { x: 201., y: 400. });
        let told = hears(&mut app);
        assert!(told.iter().any(|event| event.contains("surface_x: 101")), "{second}: {told:?}");
    }
}

/// The display at the left end, which is the primary one.
fn first(desk: &Desk, app: &mut App) -> u32 {
    let window = window_at(desk, app, "app", (100., 300.), (300, 200), BLUE);
    desk.advance(ms(100));
    let shows = |id: &u32| desk.capture(*id).bounds(rgba(BLUE)).is_some();
    let on = outputs(desk).into_iter().find(shows).unwrap();
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.advance(ms(500));
    on
}

#[test]
fn the_first_display_of_the_backend_is_the_primary_one_whichever_is_lit_first() {
    let start = || {
        let desk = Desk::start(&[]);
        come(&desk, "1280x800");
        come(&desk, "800x600");
        desk.advance(ms(5100));
        desk.control(&Command::Lit { output: 2 });
        let app = app(&desk);
        (desk, app)
    };
    let (desk, mut app) = start();
    desk.control(&Command::Lit { output: 1 });
    assert_eq!(first(&desk, &mut app), 1);

    // One that stays away at the start is a later one when it comes.
    let (desk, mut app) = start();
    desk.control(&Command::StayAway { output: 1 });
    desk.control(&Command::ComeBack { output: 1 });
    desk.advance(ms(600));
    desk.control(&Command::Lit { output: 1 });
    assert_eq!((outputs(&desk).len(), first(&desk, &mut app)), (2, 2));
}

/// Every frame of these displays shows this for longer than a switch takes, and so does the rest after it.
fn rest_at(desk: &Desk, displays: &[(u32, &Image)], when: &str) {
    for frame in 0..20 {
        for (output, there) in displays {
            assert!(desk.capture(*output) == **there, "{when}: frame {frame} of display {output} is another one");
        }
        desk.advance(ms(if frame < 18 { 17 } else { 1000 }));
    }
}

/// The primary display has the workspaces, and another one has them for as long as it is alone.
#[test]
fn workspaces_that_go_to_another_display_as_it_comes_or_goes_slide_on_none() {
    let paper = "appearance.wallpaper = \"#203040\"\n";
    let desk = Desk::start(&[]);
    desk.control(&Command::Settings { toml: paper.into() });
    come(&desk, "1280x800");
    come(&desk, "800x600");
    desk.advance(ms(5100));
    desk.control(&Command::Lit { output: 2 });
    let second = desk.capture(2);
    assert_eq!(second.at(400, 300), rgba(PAPER));
    desk.advance(ms(17));
    desk.control(&Command::Lit { output: 1 });
    rest_at(&desk, &[(2, &second)], "a session starts");

    desk.control(&Command::Settings { toml: format!("{paper}[[display]]\nmodel = 'Headless 3'\nprimary = true") });
    desk.advance(ms(1000));
    let first = desk.capture(1);
    come(&desk, "640x480");
    pictures(&desk);
    desk.control(&Command::Lit { output: 3 });
    rest_at(&desk, &[(1, &first), (2, &second)], "one is plugged in");
    desk.control(&Command::Disconnect { output: 3 });
    rest_at(&desk, &[(1, &first), (2, &second)], "it is taken away");
}

#[test]
fn a_held_display_that_comes_in_another_mode_moves_nothing_before_it_is_lit() {
    for size in [None, Some((640, 480))] {
        let desk = Desk::start(&["1280x800", "1280x800"]);
        let mut app = app(&desk);
        desk.control(&Command::Pointer { x: 1500., y: 400. });
        let _window = window_at(&desk, &mut app, "app", (1400., 300.), (300, 200), BLUE);
        desk.advance(ms(100));
        desk.control(&Command::Lose { output: 1 });
        desk.advance(ms(100));
        desk.control(&Command::ComeBack { output: 1 });
        if let Some(size) = size {
            desk.control(&Command::Refuse { output: 1, size });
        }
        hears(&mut app);
        desk.control(&Command::Pointer { x: 1501., y: 400. });
        let told = hears(&mut app);
        assert!(told.iter().any(|event| event.contains("surface_x: 101")), "{size:?}: {told:?}");
        pictures(&desk);
        let width = size.map_or(1280, |(width, _)| width);
        assert_eq!(desk.capture(1).width, width as u32);
        desk.control(&Command::Lit { output: 1 });
        assert_eq!(place(&desk)[0], 1400. - 1280. + f64::from(width), "it goes along then");
    }
}

#[test]
fn a_window_on_a_held_display_hears_nothing_of_a_mode_that_is_never_lit() {
    let (desk, mut app, window) = two();
    window.toplevel.set_maximized();
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (1280, 800), BLUE);
    window.surface.commit();
    desk.advance(ms(500));
    app.sync();
    app.forget();
    lose_and(&desk, &Command::ComeBack { output: 2 });
    desk.control(&Command::Refuse { output: 2, size: (640, 480) });
    desk.control(&Command::StayAway { output: 2 });
    desk.control(&Command::Connect { output: "800x600".into() });
    app.sync();
    assert_eq!(app.told(&window.toplevel), [""; 0]);
}

#[test]
fn what_is_used_before_its_display_is_lit_again_comes_over_and_goes_back() {
    let (desk, _app, _window) = two();
    lose_and(&desk, &Command::ComeBack { output: 2 });
    assert_eq!(pictures(&desk), [(2, true)]);
    key(&desk, A);
    assert_eq!((on(&desk), outputs(&desk)), (1, vec![1]));
    desk.advance(ms(1000));
    assert_eq!(pictures(&desk), [(2, true)], "the one it has is as good as before");
    desk.control(&Command::Lit { output: 2 });
    assert_eq!((on(&desk), outputs(&desk)), (2, vec![1, 2]));
}

#[test]
fn the_first_display_of_a_session_waits_longer_for_its_panel() {
    let desk = Desk::start(&[]);
    let mut shell = shell(&desk);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    desk.advance(ms(3000));
    assert_eq!(pictures(&desk), NONE);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(1, true)]);
    desk.control(&Command::Lit { output: 1 });
    desk.frame();
    assert_eq!(desk.capture(1).at(400, 10), rgba(GREEN));

    let desk = Desk::start(&[]);
    let _shell = self::shell(&desk);
    come(&desk, "800x600");
    desk.advance(ms(5001));
    assert_eq!(pictures(&desk), [(1, true)], "one without a panel is better than none");
}

#[test]
fn only_the_first_display_of_a_session_waits_longer() {
    let desk = Desk::start(&[]);
    desk.control(&Command::Settings { toml: BARS.into() });
    let mut shell = shell(&desk);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    come(&desk, "640x480");
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(1, true)]);
    desk.control(&Command::Lit { output: 1 });
    desk.advance(ms(500));
    assert_eq!(pictures(&desk), [(1, true), (2, true)]);
}

#[test]
fn no_display_waits_for_a_shell_that_has_ended() {
    let shell = ["sleep", "300"].map(Into::into).to_vec();
    let desk = Desk::with(DeskOptions { outputs: Vec::new(), clock: ClockKind::Virtual, shell });
    come(&desk, "800x600");
    desk.advance(ms(1000));
    assert_eq!(pictures(&desk), NONE);
    let pid = desk.report().shell.unwrap();
    std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
    desk.until("the shell is gone", |report| report.shell != Some(pid));
    assert_eq!(pictures(&desk), [(1, true)]);
}

#[test]
fn a_display_that_stays_misses_no_frame_for_one_that_comes() {
    let (desk, mut shell) = stage();
    let mut app = app(&desk);
    let window = app.window((200, 200), BLUE);
    desk.control(&Command::Reset);
    let mut callback = window.surface.frame(&app.handle, ());
    window.surface.commit();
    let mut panel = None;
    for step in 0..200_u32 {
        match step {
            20 => come(&desk, "800x600"),
            50 => panel = Some(bar(&mut shell)),
            80 => shell.fill(panel.as_ref().unwrap(), (800, 32), GREEN),
            120 => drop(desk.control(&Command::Lit { output: 2 })),
            _ => {}
        }
        app.sync();
        if !app.told(&callback).is_empty() {
            callback = window.surface.frame(&app.handle, ());
            app.paint(&window.surface, (200, 200), 0xff00_0000 | step);
            window.surface.commit();
            app.sync();
        }
        desk.advance(ms(5));
    }
    let report = desk.report();
    let seen: Vec<_> = report.frames.iter().filter(|frame| frame.output == 1 && frame.changed).collect();
    let longest = seen.windows(2).map(|two| two[1].seen_at - two[0].seen_at).max().unwrap();
    assert!(seen.len() > 55 && longest < 17_000_000, "{} frames, {longest} ns", seen.len());
}

#[test]
fn a_first_picture_is_drawn_behind_the_next_frame_of_a_display_that_stays() {
    let (desk, mut shell) = stage();
    let mut app = app(&desk);
    let window = app.window((200, 200), BLUE);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    desk.advance(ms(100));
    desk.control(&Command::Reset);
    app.paint(&window.surface, (200, 200), GREEN);
    window.surface.commit();
    app.sync();
    shell.fill(&panel, (800, 32), GREEN);
    let frames = || desk.report().frames.iter().filter(|frame| frame.output == 1).count();
    assert_eq!((pictures_now(&desk), frames()), (NONE.to_vec(), 0));
    while frames() == 0 {
        desk.advance(Duration::from_micros(100));
    }
    assert_eq!(pictures(&desk), [(2, true)]);
}

#[test]
fn a_first_picture_does_not_wait_for_a_frame_that_never_comes() {
    let (desk, mut shell) = stage();
    let mut app = app(&desk);
    let window = app.window((200, 200), BLUE);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    desk.advance(ms(100));
    app.paint(&window.surface, (200, 200), GREEN);
    window.surface.commit();
    app.sync();
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures_now(&desk), NONE);
    desk.control(&Command::Lose { output: 1 });
    desk.advance(ms(51));
    assert_eq!(pictures_now(&desk), [(2, true)]);
}

#[test]
fn a_held_display_that_stays_away_again_keeps_no_buffer_of_its_first_picture() {
    let (desk, mut shell) = stage();
    let kept = || desk.report().outputs[0].pictures;
    desk.control(&Command::Lose { output: 1 });
    desk.advance(ms(100));
    shell.sync();
    assert_eq!(kept(), 0);
    desk.control(&Command::ComeBack { output: 1 });
    assert_eq!((pictures(&desk), kept()), (vec![(1, true)], 1), "that of its panel");
    desk.control(&Command::StayAway { output: 1 });
    assert_eq!((outputs(&desk), kept()), (vec![1], 0));
}

#[test]
fn a_bar_of_an_app_is_as_wide_as_the_display_in_its_other_mode() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let bar = layers::bare(&app, None, Layer::Top);
    bar.layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
    bar.layer.set_size(0, 40);
    bar.surface.commit();
    app.sync();
    bar.layer.ack_configure(app.serial(&bar.layer));
    app.paint(&bar.surface, (1280, 40), GREEN);
    bar.surface.commit();
    let width = |app: &mut App, width: u32| {
        app.sync();
        app.last(&bar.layer, "Configure").is_some_and(|told| told.contains(&format!("width: {width},")))
    };
    assert!(width(&mut app, 1280));
    desk.control(&Command::Lose { output: 1 });
    desk.control(&Command::ComeBack { output: 1 });
    desk.control(&Command::Refuse { output: 1, size: (640, 480) });
    pictures(&desk);
    assert!(width(&mut app, 1280));
    desk.control(&Command::Lit { output: 1 });
    assert!(width(&mut app, 640));
}

/// Paints a window blue but for a spot, and says that only the spot is new.
fn spot(app: &mut App, window: &Window, color: u32) {
    let buffer = app.buffer((300, 200), |x, y| if x < 20 && y < 20 { color } else { BLUE });
    window.surface.attach(Some(&buffer), 0, 0);
    window.surface.damage_buffer(0, 0, 20, 20);
    window.surface.commit();
    app.sync();
}

#[test]
fn a_display_that_comes_back_has_all_that_changed_meanwhile() {
    for size in [None, Some((800, 600))] {
        let (desk, mut app, window) = two();
        for color in [GREEN, BLUE, GREEN, BLUE] {
            spot(&mut app, &window, color);
            desk.frame();
        }
        desk.control(&Command::Lose { output: 2 });
        spot(&mut app, &window, GREEN);
        desk.advance(ms(100));
        desk.control(&Command::ComeBack { output: 2 });
        if let Some(size) = size {
            desk.control(&Command::Refuse { output: 2, size });
        }
        pictures(&desk);
        desk.control(&Command::Lit { output: 2 });
        desk.advance(ms(500));
        let there = desk.capture(2);
        assert!(there.bounds(rgba(GREEN)).is_some() && there.bounds(rgba(BLUE)).is_some(), "{size:?}");
        desk.control(&Command::DrawAfresh);
        desk.frame();
        assert!(there.pixels == desk.capture(2).pixels, "{size:?}: it owes something to what was there before");
    }
}

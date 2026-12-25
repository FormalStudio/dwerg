//! Which app gets to the front, and which one asks for attention.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::{
    activation::v1::client::xdg_activation_v1::XdgActivationV1, shell::client::xdg_toplevel::XdgToplevel,
};

use crate::guests::nested::Nested;
use crate::windows::{BLUE, GREEN, LEFT, RED, app, click, client::App, ms, rgba, shell, window_at};

/// A press on the first of two apps, and the second one has the keyboard: the state in which somebody could steal it.
struct Two {
    desk: Desk,
    shell: App,
    model: DwergDesktopV1,
    first: App,
    second: App,
    /// Of the first and of the second.
    windows: [WlSurface; 2],
    toplevels: [XdgToplevel; 2],
}

fn two() -> Two {
    two_on(&["640x480"])
}

fn two_on(displays: &[&str]) -> Two {
    let desk = Desk::start(displays);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let (mut first, mut second) = (app(&desk), app(&desk));
    let one = window_at(&desk, &mut first, "first", (0., 100.), (100, 100), BLUE);
    let two = window_at(&desk, &mut second, "second", (300., 100.), (100, 100), GREEN);
    let (windows, toplevels) = ([one.surface, two.surface], [one.toplevel, two.toplevel]);
    Two { desk, shell, model, first, second, windows, toplevels }
}

fn token(app: &mut App, serial: Option<u32>) -> String {
    let token = app.bind::<XdgActivationV1>().get_activation_token(&app.handle, ());
    if let Some(serial) = serial {
        token.set_serial(serial, &app.seat);
    }
    token.commit();
    app.sync();
    app.last(&token, "Done").unwrap().split('"').nth(1).unwrap().to_owned()
}

fn activate(app: &mut App, token: &str, surface: &WlSurface) {
    app.bind::<XdgActivationV1>().activate(token.into(), surface);
    app.sync();
}

impl Two {
    /// The window with the focus, and those that ask for attention, as the shell has it.
    fn state(&mut self) -> (u32, Vec<u32>) {
        self.shell.sync();
        let focus = self.shell.last(&self.model, "Focus").unwrap();
        let number = |event: &str| {
            let rest = event.split_once("window: ").unwrap().1;
            rest.split([',', ' ']).next().unwrap().parse::<u32>().unwrap()
        };
        let focus = number(focus);
        let asks = |id: &u32| {
            let of = |event: &&str| event.starts_with("Window {") && number(event) == *id;
            self.shell.told(&self.model).into_iter().rfind(of).is_some_and(|event| event.contains("Urgent"))
        };
        (focus, (1..=9).filter(asks).collect())
    }

    fn press_serial(app: &App) -> u32 {
        app.serial(&app.pointer)
    }
}

#[test]
fn an_app_that_the_user_opened_something_from_gives_the_focus_to_it() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let good = token(&mut two.first, Some(serial));
    assert_eq!(two.state(), (1, vec![]));
    let surface = two.windows[1].clone();
    activate(&mut two.second, &good, &surface);
    assert_eq!(two.state(), (2, vec![]));

    // It works once.
    click(&two.desk, 50., 150.);
    activate(&mut two.second, &good, &surface);
    assert_eq!(two.state(), (1, vec![]));
}

#[test]
fn an_app_that_nobody_used_asks_for_attention_until_it_has_the_focus() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    let surface = two.windows[1].clone();
    let own = token(&mut two.second, None);
    activate(&mut two.second, &own, &surface);
    assert_eq!(two.state(), (1, vec![2]));
    click(&two.desk, 350., 150.);
    assert_eq!(two.state(), (2, vec![]));

    // A serial that it guessed.
    click(&two.desk, 50., 150.);
    two.first.sync();
    let guessed = Two::press_serial(&two.first) + 1000;
    let guess = token(&mut two.second, Some(guessed));
    activate(&mut two.second, &guess, &surface);
    assert_eq!(two.state(), (1, vec![2]));
}

#[test]
fn an_app_that_opens_slowly_does_not_take_the_focus_from_what_is_used_meanwhile() {
    let mut two = two();
    let surface = two.windows[0].clone();
    // From the second app to the first, while a third one is typed into.
    click(&two.desk, 350., 150.);
    two.second.sync();
    let serial = Two::press_serial(&two.second);
    let slow = token(&mut two.second, Some(serial));
    let mut third = app(&two.desk);
    window_at(&two.desk, &mut third, "third", (0., 300.), (100, 100), BLUE);
    click(&two.desk, 50., 350.);
    two.desk.control(&Command::Key { code: 30, pressed: true });
    two.desk.control(&Command::Key { code: 30, pressed: false });
    activate(&mut two.first, &slow, &surface);
    assert_eq!(two.state(), (3, vec![1]));
}

#[test]
fn the_app_with_the_keyboard_moves_it_among_its_windows() {
    let mut two = two();
    window_at(&two.desk, &mut two.first, "other", (0., 300.), (100, 100), BLUE);
    assert_eq!(two.state().0, 3);
    let surface = two.windows[0].clone();
    let own = token(&mut two.first, None);
    activate(&mut two.first, &own, &surface);
    assert_eq!(two.state(), (1, vec![]));
}

#[test]
fn the_word_of_the_shell_is_enough_until_something_else_is_used() {
    let mut two = two();
    let chosen = token(&mut two.shell, None);
    let surface = two.windows[0].clone();
    activate(&mut two.first, &chosen, &surface);
    assert_eq!(two.state(), (1, vec![]));

    let chosen = token(&mut two.shell, None);
    click(&two.desk, 50., 150.);
    let surface = two.windows[1].clone();
    activate(&mut two.second, &chosen, &surface);
    assert_eq!(two.state(), (1, vec![2]));
}

#[test]
fn a_token_is_good_for_a_minute() {
    let mut two = two();
    let [early, late] = [0; 2].map(|_| token(&mut two.shell, None));
    let surface = two.windows[0].clone();
    two.desk.advance(ms(59_000));
    activate(&mut two.first, &early, &surface);
    assert_eq!(two.state(), (1, vec![]));
    let surface = two.windows[1].clone();
    two.desk.advance(ms(1000));
    activate(&mut two.second, &late, &surface);
    assert_eq!(two.state(), (1, vec![2]));
}

#[test]
fn a_client_has_a_few_tokens_and_no_more() {
    let mut two = two();
    two.desk.control(&Command::Button { code: LEFT, pressed: false });
    let theirs = token(&mut two.shell, None);
    let mut own: Vec<_> = (0..17).map(|_| token(&mut two.first, None)).collect();
    let surface = two.windows[0].clone();
    activate(&mut two.first, &own.remove(0), &surface);
    assert_eq!(two.state(), (2, vec![]), "it is forgotten");
    activate(&mut two.first, &own.remove(0), &surface);
    assert_eq!(two.state(), (2, vec![1]));
    activate(&mut two.first, &theirs, &surface);
    assert_eq!(two.state(), (1, vec![]), "and nobody else's");
}

fn opens(two: &mut Two, app: &mut App, token: Option<&str>) {
    let window = app.bare_window();
    if let Some(token) = token {
        activate(app, token, &window.surface);
    }
    app.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    app.sync();
    two.shell.sync();
}

const A: u32 = 30;
const O: u32 = 24;
const ENTER: u32 = 28;
const DOWN: u32 = 108;
const CONTROL: u32 = 29;

fn press_key(two: &Two) {
    press(two, A, 1);
}

fn press(two: &Two, code: u32, times: u32) {
    for _ in 0..times {
        two.desk.control(&Command::Key { code, pressed: true });
        two.desk.control(&Command::Key { code, pressed: false });
    }
}

/// A window that opens without a token, of the first app or of the second. Says whether it is in front.
fn opens_in_front(two: &mut Two, which: usize) -> bool {
    let mut other = app(&two.desk);
    std::mem::swap(&mut other, [&mut two.first, &mut two.second][which]);
    opens(two, &mut other, None);
    std::mem::swap(&mut other, [&mut two.first, &mut two.second][which]);
    let opened = two.desk.report().windows.into_iter().map(|(id, ..)| id).max().unwrap();
    let (focus, asks) = two.state();
    assert_eq!(asks.contains(&opened), focus != opened, "it says that it is ready when it is behind");
    focus == opened
}

#[test]
fn a_program_that_starts_is_in_front_unless_another_app_was_used_since() {
    let mut two = two();
    // This process began before the click, and so did its first window as far as anybody knows.
    let mut slow = app(&two.desk);
    click(&two.desk, 350., 150.);
    opens(&mut two, &mut slow, None);
    assert_eq!(two.state(), (2, vec![3]));
    let _started = Nested::start(&two.desk);
    assert_eq!(two.state(), (4, vec![3]));
}

#[test]
fn a_dialog_of_the_portal_is_in_front_unless_somebody_is_typing() {
    let mut two = two();
    let used = |two: &Two| click(&two.desk, 50., 150.);
    used(&two);
    assert!(opens_in_front(&mut two, 1), "after a click");
    used(&two);
    press(&two, A, 3);
    two.desk.control(&Command::Key { code: CONTROL, pressed: true });
    press(&two, O, 1);
    two.desk.control(&Command::Key { code: CONTROL, pressed: false });
    assert!(opens_in_front(&mut two, 1), "after Ctrl+O");
    used(&two);
    press(&two, A, 2);
    assert!(opens_in_front(&mut two, 1), "after two letters");
    used(&two);
    press(&two, A, 3);
    two.desk.advance(ms(2_000));
    assert!(opens_in_front(&mut two, 1), "after a pause");
}

/// Somebody types into the first app while the second one opens a window, which is the third.
fn held_back() -> Two {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 3);
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    opens(&mut two, &mut second, None);
    std::mem::swap(&mut second, &mut two.second);
    assert_eq!(two.state(), (1, vec![]), "it waits, and says nothing");
    two
}

#[test]
fn a_window_that_opens_while_somebody_is_typing_comes_in_front_when_they_rest() {
    let mut two = held_back();
    two.desk.advance(ms(1_500));
    press_key(&two);
    two.desk.advance(ms(1_990));
    assert_eq!(two.state(), (1, vec![]));
    two.desk.advance(ms(10));
    assert_eq!(two.state(), (3, vec![]));

    // Enter is no text, and no other app: the time is that of the last letter.
    let mut two = held_back();
    two.desk.advance(ms(1_000));
    press(&two, ENTER, 1);
    two.desk.advance(ms(990));
    assert_eq!(two.state(), (1, vec![]));
    two.desk.advance(ms(10));
    assert_eq!(two.state(), (3, vec![]));
}

#[test]
fn a_window_that_waits_stays_behind_when_the_user_goes_elsewhere_and_says_that_it_is_ready() {
    // With a click in another app.
    let mut two = two();
    let mut third = app(&two.desk);
    window_at(&two.desk, &mut third, "third", (0., 300.), (100, 100), BLUE);
    click(&two.desk, 50., 150.);
    press(&two, A, 3);
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    opens(&mut two, &mut second, None);
    click(&two.desk, 50., 350.);
    assert_eq!(two.state(), (3, vec![4]));
    click(&two.desk, 50., 150.);
    two.desk.advance(ms(3_000));
    assert_eq!(two.state(), (1, vec![4]));

    // By the dash, where nothing is pressed in an app.
    let mut two = held_back();
    let mut third = app(&two.desk);
    window_at(&two.desk, &mut third, "third", (0., 300.), (100, 100), BLUE);
    two.model.activate_window(4);
    assert_eq!(two.state(), (4, vec![]));
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (4, vec![3]));

    // To a film.
    let mut two = held_back();
    two.toplevels[0].set_fullscreen(None);
    two.first.sync();
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (1, vec![3]));
}

#[test]
fn a_letter_between_the_start_of_a_program_and_its_window_has_it_wait_and_anything_else_keeps_it_behind() {
    // This process began before all of it, and its window has no token.
    for (code, in_front) in [(A, true), (ENTER, false), (DOWN, false)] {
        let mut two = two();
        press(&two, code, 1);
        press(&two, A, 3);
        let mut started = app(&two.desk);
        opens(&mut two, &mut started, None);
        assert_eq!(two.state(), (2, if in_front { vec![] } else { vec![3] }));
        two.desk.advance(ms(2_000));
        assert_eq!(two.state(), if in_front { (3, vec![]) } else { (2, vec![3]) });
    }
}

#[test]
fn a_program_that_starts_by_itself_does_not_take_the_text_and_is_not_left_waiting() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 3);
    Nested::start_apart(&two.desk);
    assert_eq!(two.state(), (1, vec![]));
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (3, vec![]));
}

#[test]
fn an_editor_that_runs_is_in_front_when_the_terminal_calls_it() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 6);
    press(&two, ENTER, 1);
    assert!(opens_in_front(&mut two, 1));
    // The count begins anew.
    click(&two.desk, 50., 150.);
    press(&two, A, 2);
    press(&two, ENTER, 1);
    press(&two, A, 2);
    assert!(opens_in_front(&mut two, 1));
}

#[test]
fn the_app_in_use_opens_windows_while_somebody_types_into_it_and_over_its_own_fullscreen_one() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 5);
    assert!(opens_in_front(&mut two, 0));
    click(&two.desk, 50., 150.);
    two.toplevels[0].set_fullscreen(None);
    two.first.sync();
    press(&two, A, 5);
    assert!(opens_in_front(&mut two, 0));
}

#[test]
fn a_dialog_is_in_front_of_its_window_and_of_another_app_only_when_that_is_in_use() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 5);
    let dialog = |app: &mut App, parent: &XdgToplevel| {
        let window = app.bare_window();
        window.toplevel.set_parent(Some(parent));
        app.paint(&window.surface, (50, 50), RED);
        window.surface.commit();
        app.sync();
    };
    dialog(&mut two.second, &two.toplevels[1]);
    assert_eq!(two.state(), (1, vec![]), "nobody has to be told of what is seen on its window");
    two.desk.advance(ms(500));
    two.desk.frame();
    assert_eq!(two.desk.capture(1).at(350, 150), rgba(RED));
    dialog(&mut two.first, &two.toplevels[0]);
    assert_eq!(two.state(), (4, vec![]));
}

/// The first app shows a film, and was used last.
fn film() -> Two {
    let two = two();
    two.toplevels[0].set_fullscreen(None);
    click(&two.desk, 50., 150.);
    two
}

#[test]
fn over_a_film_opens_only_what_the_user_started() {
    let mut two = film();
    two.first.sync();
    let by_itself = Nested::start(&two.desk);
    assert_eq!(two.state(), (1, vec![3]));
    drop(by_itself);
    two.desk.until("it is gone", |report| report.windows.len() == 2);
    assert!(!opens_in_front(&mut two, 1), "nor does the window of one that runs");
    // It knows nothing of tokens, and has one all the same.
    let token = token(&mut two.shell, None);
    let started = Nested::start_with(&two.desk, &[("XDG_ACTIVATION_TOKEN", &token)]);
    let (focus, _) = two.state();
    assert_eq!(two.desk.report().windows.last().map(|(id, app, _)| (*id, app.as_str())), Some((focus, "dwerg")));
    drop(started);
}

#[test]
fn a_film_is_not_left_for_another_display_by_an_app_with_a_fullscreen_window_there() {
    let mut two = two_on(&["640x480", "640x480"]);
    let beside = two.first.output(1);
    two.toplevels[0].set_fullscreen(Some(&beside));
    two.first.sync();
    two.toplevels[1].set_fullscreen(None);
    two.second.sync();
    click(&two.desk, 350., 150.);
    let window = two.first.bare_window();
    window.toplevel.set_fullscreen(Some(&beside));
    two.first.paint(&window.surface, (640, 480), RED);
    window.surface.commit();
    two.first.sync();
    assert_eq!(two.state(), (2, vec![3]));
}

#[test]
fn a_window_after_the_splash_screen_is_of_the_same_start_until_another_app_is_used() {
    let mut two = film();
    two.first.sync();
    let chosen = token(&mut two.shell, None);
    let mut started = app(&two.desk);
    opens(&mut two, &mut started, Some(&chosen));
    assert_eq!(two.state().0, 3);
    std::mem::swap(&mut started, &mut two.second);
    assert!(opens_in_front(&mut two, 1));
    // Back to the film.
    let own = token(&mut two.shell, None);
    let film = two.windows[0].clone();
    activate(&mut two.first, &own, &film);
    assert!(opens_in_front(&mut two, 1), "nothing was pressed");
    let own = token(&mut two.shell, None);
    activate(&mut two.first, &own, &film);
    press_key(&two);
    assert!(!opens_in_front(&mut two, 1));
}

#[test]
fn an_app_from_the_dash_that_takes_ten_seconds_is_in_front_unless_something_else_is_used_by_then() {
    for types in [false, true] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        let chosen = token(&mut two.shell, None);
        let mut slow = app(&two.desk);
        two.desk.advance(ms(5_000));
        // Looking at something is not using it.
        two.desk.control(&Command::Pointer { x: 60., y: 160. });
        two.desk.control(&Command::Wheel { x: 0, y: 120 });
        if types {
            press_key(&two);
        }
        two.desk.advance(ms(5_000));
        opens(&mut two, &mut slow, Some(&chosen));
        assert_eq!(two.state(), if types { (1, vec![3]) } else { (3, vec![]) });
    }
}

#[test]
fn a_window_opens_in_front_with_a_token_as_long_as_nothing_else_is_used() {
    let mut two = two();
    let mut idle = app(&two.desk);
    idle.sync();
    let open = |two: &mut Two, idle: &mut App, types: bool| {
        click(&two.desk, 50., 150.);
        two.first.sync();
        let serial = Two::press_serial(&two.first);
        let good = token(&mut two.first, Some(serial));
        if types {
            click(&two.desk, 350., 150.);
            press_key(two);
        }
        opens(two, idle, Some(&good));
        two.state().0
    };
    assert_eq!(open(&mut two, &mut idle, false), 3);
    let mut other = app(&two.desk);
    other.sync();
    assert_eq!(open(&mut two, &mut other, true), 2);
}

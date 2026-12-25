//! Which app gets to the front, and which one asks for attention.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use crate::guests::nested::Nested;
use crate::windows::{BLUE, GREEN, LEFT, app, click, client::App, ms, shell, window_at};

/// A press on the first of two apps, and the second one has the keyboard: the state in which somebody could steal it.
struct Two {
    desk: Desk,
    shell: App,
    model: DwergDesktopV1,
    first: App,
    second: App,
    /// Of the first and of the second.
    windows: [WlSurface; 2],
}

fn two() -> Two {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let (mut first, mut second) = (app(&desk), app(&desk));
    let one = window_at(&desk, &mut first, "first", (0., 100.), (100, 100), BLUE).surface;
    let two = window_at(&desk, &mut second, "second", (300., 100.), (100, 100), GREEN).surface;
    Two { desk, shell, model, first, second, windows: [one, two] }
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
        (focus, [1, 2].into_iter().filter(asks).collect())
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

fn press_key(two: &Two) {
    two.desk.control(&Command::Key { code: 30, pressed: true });
    two.desk.control(&Command::Key { code: 30, pressed: false });
}

#[test]
fn a_window_that_nobody_asked_for_opens_behind_the_one_in_use() {
    let mut two = two();
    let mut idle = app(&two.desk);
    idle.sync();
    click(&two.desk, 350., 150.);
    opens(&mut two, &mut idle, None);
    let urgent = two.shell.told(&two.model).into_iter().rfind(|event| event.starts_with("Window {")).unwrap();
    assert!(urgent.contains("window: 3") && urgent.contains("Urgent"), "{urgent}");
    assert_eq!(two.state(), (2, vec![]));
    let stacked = two.desk.report().windows.into_iter().map(|(id, ..)| id).collect::<Vec<_>>();
    assert_eq!(stacked.last(), Some(&2));
    // Another one of the app in use has the focus, and so has one of a program that was started with the last press.
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    opens(&mut two, &mut second, None);
    assert_eq!(two.state().0, 4);
    // One that ran before that press does not get it by connecting after it.
    press_key(&two);
    let mut running = app(&two.desk);
    opens(&mut two, &mut running, None);
    assert_eq!(two.state().0, 4);
    let _started = Nested::start(&two.desk);
    assert_eq!(two.state().0, 6);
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

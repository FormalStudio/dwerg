//! Which app gets to the front, and which one asks for attention.

use dwerg_comp::control::{Command, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::{
    activation::v1::client::xdg_activation_v1::XdgActivationV1,
    foreign::zv2::client::{
        zxdg_exporter_v2::ZxdgExporterV2, zxdg_imported_v2::ZxdgImportedV2, zxdg_importer_v2::ZxdgImporterV2,
    },
    shell::client::xdg_toplevel::XdgToplevel,
};

use crate::guests::nested::Nested;
use crate::input::{
    hotkeys::{F9, NONE, SYM_F9, wants},
    typed::{keyboard, types},
};
use crate::protocols::paste::Picker;
use crate::windows::{
    BLUE, GREEN, LEFT, RED, app, click,
    client::{App, Window},
    ms, rgba, shell, window_at,
};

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
    two_in(Desk::start(displays))
}

fn two_in(desk: Desk) -> Two {
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let (mut first, mut second) = (app(&desk), app(&desk));
    let one = window_at(&desk, &mut first, "first", (0., 100.), (100, 100), BLUE);
    let two = window_at(&desk, &mut second, "second", (300., 100.), (100, 100), GREEN);
    let (windows, toplevels) = ([one.surface, two.surface], [one.toplevel, two.toplevel]);
    Two { desk, shell, model, first, second, windows, toplevels }
}

pub fn token(app: &mut App, serial: Option<u32>) -> String {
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
    assert_eq!(two.state(), (1, vec![2]));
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
    click(&two.desk, 50., 150.);
    let theirs = token(&mut two.shell, None);
    let own: Vec<_> = (0..17).map(|_| token(&mut two.first, None)).collect();
    activate(&mut two.second, &own[0], &two.windows[1]);
    assert_eq!(two.state(), (1, vec![2]), "it is forgotten");
    activate(&mut two.second, &own[1], &two.windows[1]);
    assert_eq!(two.state(), (2, vec![]));
    activate(&mut two.first, &theirs, &two.windows[0]);
    assert_eq!(two.state(), (1, vec![]), "nobody else's goes for them");
}

fn opens(two: &mut Two, app: &mut App, token: Option<&str>) -> Window {
    let window = app.bare_window();
    if let Some(token) = token {
        activate(app, token, &window.surface);
    }
    app.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    app.sync();
    two.shell.sync();
    window
}

const A: u32 = 30;
const O: u32 = 24;
const ENTER: u32 = 28;
const DOWN: u32 = 108;
const BACKSPACE: u32 = 14;
const SHIFT: u32 = 42;
const SUPER: u32 = 125;
const TWO: u32 = 3;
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

/// The second app opens a window, which is the third, and it waits.
fn waits(two: &mut Two) -> Window {
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    let window = opens(two, &mut second, None);
    std::mem::swap(&mut second, &mut two.second);
    assert_eq!(two.state(), (1, vec![]), "it waits, and says nothing");
    window
}

/// Somebody types into the first app meanwhile.
fn held_back() -> Two {
    held_back_with_window().0
}

fn held_back_with_window() -> (Two, Window) {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 3);
    let window = waits(&mut two);
    (two, window)
}

#[test]
fn a_window_that_waits_says_nothing_when_the_user_goes_to_another_one_of_its_app() {
    let mut two = held_back();
    two.model.activate_window(2);
    two.shell.sync();
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (2, vec![]));
}

#[test]
fn whoever_corrects_what_they_typed_still_types() {
    let mut two = held_back();
    for key in [BACKSPACE, DOWN] {
        two.desk.advance(ms(1_500));
        press(&two, key, 1);
        assert_eq!(two.state(), (1, vec![]));
    }
    two.desk.advance(ms(1_990));
    assert_eq!(two.state(), (1, vec![]));
    two.desk.advance(ms(10));
    assert_eq!(two.state(), (3, vec![]));
}

#[test]
fn slow_letters_are_typing_as_well_and_so_are_those_with_shift() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 1);
    two.desk.advance(ms(1_900));
    two.desk.control(&Command::Key { code: SHIFT, pressed: true });
    press(&two, A, 1);
    two.desk.control(&Command::Key { code: SHIFT, pressed: false });
    two.desk.advance(ms(1_900));
    press(&two, A, 1);
    waits(&mut two);
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (3, vec![]));
    // After a pause the count begins anew.
    click(&two.desk, 50., 150.);
    press(&two, A, 2);
    two.desk.advance(ms(2_000));
    press(&two, A, 1);
    assert!(opens_in_front(&mut two, 1));
}

#[test]
fn a_window_waits_for_a_hand_that_holds_something_down() {
    let button = |pressed| Command::Button { code: LEFT, pressed };
    let finger =
        |down| Command::Touch(if down { Touch::Down { finger: 1, x: 50., y: 150. } } else { Touch::Up { finger: 1 } });
    for hand in [&button as &dyn Fn(bool) -> Command, &finger] {
        let mut two = two();
        two.desk.control(&Command::Pointer { x: 50., y: 150. });
        two.desk.control(&hand(true));
        waits(&mut two);
        two.desk.advance(ms(5_000));
        assert_eq!(two.state(), (1, vec![]));
        two.desk.control(&hand(false));
        assert_eq!(two.state(), (3, vec![]));
    }
}

#[test]
fn a_window_that_waits_is_forgotten_with_a_press_in_its_app_and_when_it_goes() {
    let mut two = held_back();
    click(&two.desk, 350., 150.);
    two.desk.advance(ms(3_000));
    assert_eq!(two.state(), (2, vec![]));

    let (mut two, window) = held_back_with_window();
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    two.second.sync();
    two.desk.advance(ms(1_000));
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    // The same one again, which the user has not asked for.
    window.surface.commit();
    second.sync();
    second.ack(&window.xdg);
    second.paint(&window.surface, (100, 100), BLUE);
    two.toplevels[0].set_fullscreen(None);
    two.first.sync();
    window.surface.commit();
    second.sync();
    let state = two.state();
    assert!(state.0 == 1 && state.1.len() == 1);
    two.toplevels[0].unset_fullscreen();
    two.first.sync();
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), state);
}

#[test]
fn a_window_that_was_minimized_while_it_waited_stays_so_and_says_that_it_is_ready() {
    let (mut two, window) = held_back_with_window();
    window.toplevel.set_minimized();
    two.second.sync();
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (1, vec![3]));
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
    Nested::start_apart(&two.desk, || press(&two, A, 3));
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
    two.desk.frame();
    dialog(&mut two.second, &two.toplevels[1]);
    assert_eq!(two.state(), (1, vec![]), "nobody has to be told of what is seen on its window");
    two.desk.advance(ms(500));
    two.desk.frame();
    assert_eq!(two.desk.capture(1).at(350, 150), rgba(RED));
    dialog(&mut two.first, &two.toplevels[0]);
    assert_eq!(two.state(), (4, vec![]));

    // On a window that is covered nobody sees it, unless the user has started it.
    let large = window_at(&two.desk, &mut two.first, "large", (200., 50.), (300, 300), BLUE);
    let region = two.first.compositor.create_region(&two.first.handle, ());
    region.add(0, 0, 300, 300);
    large.surface.set_opaque_region(Some(&region));
    two.first.paint(&large.surface, (300, 300), BLUE);
    large.surface.commit();
    two.first.sync();
    two.desk.frame();
    dialog(&mut two.second, &two.toplevels[1]);
    assert_eq!(two.state(), (5, vec![6]));
    let chosen = token(&mut two.shell, None);
    let window = two.second.bare_window();
    window.toplevel.set_parent(Some(&two.toplevels[1]));
    activate(&mut two.second, &chosen, &window.surface);
    two.second.paint(&window.surface, (50, 50), RED);
    window.surface.commit();
    two.second.sync();
    assert_eq!(two.state().0, 7);
}

#[test]
fn a_dialog_of_another_app_opens_over_the_window_that_it_was_given() {
    for given in [true, false] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        press(&two, A, 5);
        let exported = two.first.bind::<ZxdgExporterV2>().export_toplevel(&two.windows[0], &two.first.handle, ());
        two.first.sync();
        let handle = two.first.last(&exported, "Handle").unwrap().split('"').nth(1).unwrap().to_owned();
        let dialog = two.second.bare_window();
        if given {
            let imported = two.second.bind::<ZxdgImporterV2>().import_toplevel(handle, &two.second.handle, ());
            imported.set_parent_of(&dialog.surface);
        }
        two.second.paint(&dialog.surface, (50, 50), RED);
        dialog.surface.commit();
        two.second.sync();
        assert_eq!(two.state(), (if given { 3 } else { 1 }, vec![]));
        // It has its place there as well: the middle of the window is that of the dialog.
        let [x, y, ..] = two.desk.report().places.iter().find(|(id, _)| *id == 3).unwrap().1;
        assert_eq!((x, y) == (25., 125.), given);
    }
}

#[test]
fn all_dialogs_of_an_import_lose_their_window_with_it() {
    let mut two = two();
    let exported = two.first.bind::<ZxdgExporterV2>().export_toplevel(&two.windows[0], &two.first.handle, ());
    two.first.sync();
    let handle = two.first.last(&exported, "Handle").unwrap().split('"').nth(1).unwrap().to_owned();
    let importer = two.second.bind::<ZxdgImporterV2>();
    let imports = [(); 2].map(|()| importer.import_toplevel(handle.clone(), &two.second.handle, ()));
    let mut opens = |imported: &ZxdgImportedV2| {
        let dialog = two.second.bare_window();
        imported.set_parent_of(&dialog.surface);
        two.second.paint(&dialog.surface, (50, 50), RED);
        dialog.surface.commit();
        dialog
    };
    let _dialogs = [opens(&imports[0]), opens(&imports[0]), opens(&imports[1])];
    let parents = |two: &mut Two| {
        two.first.sync();
        two.second.sync();
        two.shell.sync();
        [3, 4, 5].map(|number| {
            let window = format!("Window {{ window: {number},");
            let told = two.shell.last(&two.model, &window).unwrap();
            told.split_once("parent: ").unwrap().1.split(',').next().unwrap().parse::<u32>().unwrap()
        })
    };
    assert_eq!(parents(&mut two), [1, 1, 1]);
    imports[0].destroy();
    assert_eq!(parents(&mut two), [0, 0, 1]);
    exported.destroy();
    assert_eq!(parents(&mut two), [0, 0, 0]);
}

#[test]
fn a_window_with_a_token_that_is_not_good_any_more_asks_for_attention() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    activate(&mut two.second, "nobody gave this", &two.windows[1]);
    assert_eq!(two.state(), (1, vec![2]));
    // The one in use has no need to, and one that opens is as good as one without.
    activate(&mut two.first, "nobody gave this", &two.windows[0]);
    assert_eq!(two.state(), (1, vec![2]));
    let mut second = app(&two.desk);
    std::mem::swap(&mut second, &mut two.second);
    opens(&mut two, &mut second, Some("nobody gave this"));
    assert_eq!(two.state(), (3, vec![2]));
}

/// The first app shows a film, and was used last.
fn film() -> Two {
    let two = two();
    two.toplevels[0].set_fullscreen(None);
    click(&two.desk, 50., 150.);
    two
}

#[test]
fn what_is_called_in_a_fullscreen_app_opens_over_it() {
    // A child of it, however it was called.
    let mut two = film();
    two.first.sync();
    let _child = Nested::start(&two.desk);
    assert_eq!(two.state(), (3, vec![]));

    // One of another program, as in tmux: right after Enter, and for whoever types on, when they rest.
    for (keys, waits) in [(&[ENTER][..], false), (&[ENTER, A, A, A], true)] {
        let mut two = film();
        two.first.sync();
        Nested::start_apart(&two.desk, || keys.iter().for_each(|key| press(&two, *key, 1)));
        assert_eq!(two.state(), (if waits { 1 } else { 3 }, vec![]));
        two.desk.advance(ms(2_000));
        assert_eq!(two.state(), (3, vec![]));
    }
    // Long after it, that says nothing.
    let mut two = film();
    two.first.sync();
    Nested::start_apart(&two.desk, || {
        press(&two, ENTER, 1);
        std::thread::sleep(ms(1_100));
    });
    assert_eq!(two.state(), (1, vec![3]));
}

#[test]
fn a_film_on_a_workspace_that_nobody_sees_keeps_nothing_back() {
    let mut two = film();
    two.first.sync();
    for (code, pressed) in [(SUPER, true), (3, true), (3, false), (SUPER, false)] {
        two.desk.control(&Command::Key { code, pressed });
    }
    let mut third = app(&two.desk);
    window_at(&two.desk, &mut third, "third", (0., 100.), (100, 100), GREEN);
    click(&two.desk, 50., 150.);
    assert!(opens_in_front(&mut two, 1));
}

#[test]
fn a_program_that_the_bus_starts_did_not_begin_for_the_user() {
    for (variables, state) in [(&[][..], (1, vec![3])), (&[("DBUS_STARTER_ADDRESS", "unix:")], (3, vec![]))] {
        let mut two = two();
        let mut slow = Nested::start_slowly(&two.desk, variables);
        click(&two.desk, 50., 150.);
        slow.goes_on(&two.desk);
        assert_eq!(two.state(), state);
    }
}

#[test]
fn of_two_apps_from_the_dash_the_older_one_does_not_cover_the_newer() {
    for older_first in [false, true] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        let older = token(&mut two.shell, None);
        two.desk.advance(ms(500));
        let newer = token(&mut two.shell, None);
        let (mut one, mut other) = (app(&two.desk), app(&two.desk));
        if older_first {
            opens(&mut two, &mut one, Some(&older));
            opens(&mut two, &mut other, Some(&newer));
            assert_eq!(two.state(), (4, vec![]));
        } else {
            opens(&mut two, &mut other, Some(&newer));
            opens(&mut two, &mut one, Some(&older));
            assert_eq!(two.state(), (3, vec![4]));
        }
        // Nor does its next window.
        opens(&mut two, &mut one, None);
        assert_eq!(two.state(), if older_first { (4, vec![5]) } else { (3, vec![4, 5]) });
    }
}

#[test]
fn a_press_in_an_app_settles_all_starts_before_it() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    let older = token(&mut two.shell, None);
    two.desk.advance(ms(500));
    let newer = token(&mut two.shell, None);
    activate(&mut two.first, &older, &two.windows[0]);
    activate(&mut two.second, &newer, &two.windows[1]);
    assert_eq!(two.state(), (2, vec![]));
    click(&two.desk, 50., 150.);
    assert!(opens_in_front(&mut two, 0));
    // The same with a token that it made itself.
    let press = Two::press_serial(&two.first);
    let own = token(&mut two.first, Some(press));
    let mut first = app(&two.desk);
    std::mem::swap(&mut first, &mut two.first);
    opens(&mut two, &mut first, Some(&own));
    assert_eq!(two.state(), (4, vec![]));
}

#[test]
fn over_a_film_opens_only_what_the_user_started() {
    let mut two = film();
    two.first.sync();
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

/// The second app has a key that it hears of wherever the keyboard is.
fn has_a_hotkey(two: &mut Two) {
    let manager = two.second.bind();
    assert_eq!(wants(&mut two.second, &manager, SYM_F9, NONE).1, "Bound");
}

#[test]
fn a_hotkey_is_no_use_of_its_app_nor_of_the_one_in_front() {
    let mut two = two();
    has_a_hotkey(&mut two);
    click(&two.desk, 50., 150.);
    let chosen = token(&mut two.shell, None);
    let mut slow = app(&two.desk);
    press(&two, F9, 1);
    opens(&mut two, &mut slow, Some(&chosen));
    assert_eq!(two.state(), (3, vec![]), "what the user started before it still comes in front");
}

#[test]
fn a_window_that_an_app_opens_on_its_hotkey_is_in_front_until_another_app_is_used() {
    let mut two = film();
    two.first.sync();
    has_a_hotkey(&mut two);
    assert!(!opens_in_front(&mut two, 1));
    press(&two, A, 3);
    press(&two, F9, 1);
    assert!(opens_in_front(&mut two, 1), "over a film, and right after somebody typed");
    let own = token(&mut two.shell, None);
    let film = two.windows[0].clone();
    activate(&mut two.first, &own, &film);
    press_key(&two);
    assert!(!opens_in_front(&mut two, 1));
}

/// Of a program that has a keyboard, in the way that one has for which the user allowed it.
fn program_types(two: &Two, keys: &[u32]) {
    let mut program = shell(&two.desk);
    let keyboard = keyboard(&mut program, None);
    keys.iter().for_each(|key| types(&mut program, &keyboard, *key));
}

#[test]
fn what_a_program_types_is_no_use_of_an_app_and_no_typing() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    let chosen = token(&mut two.shell, None);
    let mut slow = app(&two.desk);
    program_types(&two, &[A, A, A, ENTER]);
    opens(&mut two, &mut slow, Some(&chosen));
    assert_eq!(two.state(), (3, vec![]), "what the user started before it still comes in front");

    let mut two = self::two();
    program_types(&two, &[A, A, A]);
    assert!(opens_in_front(&mut two, 0), "nobody is typing");
}

#[test]
fn the_serial_of_a_key_that_a_program_typed_brings_nothing_to_the_front() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    let to_second = token(&mut two.shell, None);
    let [first, second] = two.windows.clone();
    activate(&mut two.second, &to_second, &second);
    program_types(&two, &[A]);
    two.second.sync();
    let typed = two.second.serial(&two.second.keyboard);
    let to_first = token(&mut two.shell, None);
    activate(&mut two.first, &to_first, &first);
    let own = token(&mut two.second, Some(typed));
    activate(&mut two.second, &own, &second);
    assert_eq!(two.state(), (1, vec![2]));
}

#[test]
fn a_button_of_the_focused_app_opens_the_picker_once_for_each_press() {
    let mut two = two();
    let mut picker = Picker::new(&two.desk);
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let tokens = [Some(serial), Some(serial), None].map(|serial| token(&mut two.first, serial));
    assert!(!picker.opens_with(&two.desk, &tokens[2]), "it is of no press");
    assert!(!picker.opens_with(&two.desk, "made-up"));
    assert!(picker.opens_with(&two.desk, &tokens[0]));
    assert_eq!(picker.commit("x"), "Committed { way: Value(Typed) }");
    picker.close();
    assert!(!picker.opens_with(&two.desk, &tokens[1]), "the press has had its popup");
    // A token of the next one does it again.
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let next = token(&mut two.first, Some(serial));
    assert!(picker.opens_with(&two.desk, &next));
}

#[test]
fn no_app_opens_the_picker_over_another_or_after_the_user_went_on() {
    let mut two = two();
    let mut picker = Picker::new(&two.desk);
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let old = token(&mut two.first, Some(serial));
    let kept = token(&mut two.first, Some(serial));
    for pressed in [true, false] {
        two.desk.control(&Command::Key { code: 30, pressed });
    }
    assert!(!picker.opens_with(&two.desk, &old), "the user has typed since");
    click(&two.desk, 350., 150.);
    assert!(!picker.opens_with(&two.desk, &kept), "another app has the focus");
}

#[test]
fn no_app_opens_the_picker_over_a_popup_that_the_user_asked_for() {
    let mut two = two();
    let mut picker = Picker::new(&two.desk);
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let [early, late] = [(); 2].map(|()| token(&mut two.first, Some(serial)));
    // The shell has yet to make this one.
    two.desk.control(&Command::Toggle { name: "calendar".into() });
    assert!(!picker.opens_with(&two.desk, &early));
    two.desk.advance(ms(1100));
    assert!(picker.opens_with(&two.desk, &late), "the press has had no popup");
}

/// Opens a window that a rule has on a workspace nobody sees, if its app id is `mail` or that of a game.
fn opens_out_of_sight(two: &mut Two, of: &mut App, app_id: &str, token: Option<&str>, more: &str) -> (u32, Vec<u32>) {
    window_out_of_sight(two, of, app_id, token, more);
    two.state()
}

fn window_out_of_sight(two: &Two, of: &mut App, app_id: &str, token: Option<&str>, more: &str) -> Window {
    let rule = |app: &str| format!("\n[[windows.rule]]\napp = '{app}'\nworkspace = 3");
    let toml = format!("{more}\nworkspaces.count = 3{}{}", rule("mail"), rule("steam_app_*"));
    two.desk.control(&Command::Settings { toml });
    let window = of.bare_window();
    window.toplevel.set_app_id(app_id.into());
    if let Some(token) = token {
        activate(of, token, &window.surface);
    }
    of.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    of.sync();
    window
}

#[test]
fn a_game_brings_its_workspace_into_view_whoever_started_it() {
    for (app_id, state) in [("steam_app_284160", (3, vec![])), ("mail", (1, vec![3]))] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        let mut own = app(&two.desk);
        assert_eq!(opens_out_of_sight(&mut two, &mut own, app_id, None, ""), state, "{app_id}");
    }
    let mut two = two();
    click(&two.desk, 50., 150.);
    let mut own = app(&two.desk);
    let state = opens_out_of_sight(&mut two, &mut own, "steam_app_284160", None, "windows.focus-new = 'never'");
    assert_eq!(state, (1, vec![3]), "the user wants no window to take the focus");
}

#[test]
fn what_an_app_was_asked_for_brings_its_workspace_into_view() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    two.first.sync();
    let serial = Two::press_serial(&two.first);
    let chosen = token(&mut two.first, Some(serial));
    let mut own = app(&two.desk);
    assert_eq!(opens_out_of_sight(&mut two, &mut own, "mail", Some(&chosen), ""), (3, vec![]), "a link in it");

    let mut two = self::two();
    click(&two.desk, 50., 150.);
    let mut first = std::mem::replace(&mut two.first, app(&two.desk));
    assert_eq!(opens_out_of_sight(&mut two, &mut first, "mail", None, ""), (3, vec![]), "its own next window");
}

#[test]
fn a_game_that_opens_while_somebody_types_brings_its_workspace_into_view_after_it() {
    let mut two = two();
    click(&two.desk, 50., 150.);
    press(&two, A, 3);
    let mut own = app(&two.desk);
    assert_eq!(opens_out_of_sight(&mut two, &mut own, "steam_app_284160", None, ""), (1, vec![]));
    two.desk.advance(ms(2_000));
    assert_eq!(two.state(), (3, vec![]));
}

#[test]
fn a_game_that_waits_takes_nobody_back_from_another_workspace() {
    // No rule is for the first, so it was in sight when it opened.
    for app_id in ["Celeste.exe", "steam_app_284160"] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        press(&two, A, 3);
        let mut own = app(&two.desk);
        assert_eq!(opens_out_of_sight(&mut two, &mut own, app_id, None, "").0, 1, "{app_id}");
        for (code, pressed) in [(SUPER, true), (TWO, true), (TWO, false), (SUPER, false)] {
            two.desk.control(&Command::Key { code, pressed });
        }
        assert_ne!(two.state().0, 1, "{app_id}: the next workspace is empty");
        two.desk.advance(ms(3_000));
        assert!(![1, 3].contains(&two.state().0), "{app_id}");
    }
}

#[test]
fn a_game_that_waits_out_of_sight_stays_where_the_user_puts_it() {
    for (change, state) in [("none", (3, vec![])), ("minimized", (1, vec![3])), ("moved", (1, vec![3]))] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        press(&two, A, 3);
        let mut own = app(&two.desk);
        let window = window_out_of_sight(&two, &mut own, "steam_app_284160", None, "");
        assert_eq!(two.state(), (1, vec![]), "{change}");
        if change == "minimized" {
            window.toplevel.set_minimized();
            own.sync();
        } else if change == "moved" {
            let is_second = |told: &&str| told.starts_with("Workspace {") && told.contains("number: 2,");
            let second = two.shell.told(&two.model).into_iter().rfind(is_second).unwrap();
            let second = second.split_once("workspace: ").unwrap().1.split(',').next().unwrap().parse().unwrap();
            two.model.move_window(3, second);
            two.shell.sync();
        }
        two.desk.advance(ms(2_000));
        assert_eq!(two.state(), state, "{change}");
    }
}

/// A token that an app makes for itself is worth nothing while another one is in use.
#[test]
fn a_game_that_waits_brings_nobody_back_with_a_token_of_its_own() {
    for goes in [true, false] {
        let mut two = two();
        click(&two.desk, 50., 150.);
        press(&two, A, 3);
        let mut own = app(&two.desk);
        let window = window_out_of_sight(&two, &mut own, "steam_app_284160", None, "");
        if goes {
            two.desk.control(&Command::Key { code: SUPER, pressed: true });
            press(&two, TWO, 1);
            two.desk.control(&Command::Key { code: SUPER, pressed: false });
        }
        let made = token(&mut own, None);
        activate(&mut own, &made, &window.surface);
        assert_ne!(two.state().0, 3);
        two.desk.advance(ms(3_000));
        assert_eq!(two.state().0 == 3, !goes);
    }
}

/// What starts at login can have several processes, and the first of them has the focus without a press.
#[test]
fn what_the_app_in_front_starts_brings_its_workspace_into_view_when_the_user_has_used_that() {
    for is_used in [true, false] {
        let mut two = two();
        let toml = "workspaces.count = 3\n[[windows.rule]]\napp = 'dwerg'\nworkspace = 3".into();
        two.desk.control(&Command::Settings { toml });
        if is_used {
            click(&two.desk, 350., 150.);
        }
        let _started = Nested::start(&two.desk);
        assert_eq!(two.state(), if is_used { (3, vec![]) } else { (2, vec![3]) });
    }
}

/// A login that waits for a window of `dwerg` on a workspace that nobody sees, with two apps.
fn login_again(more: &str) -> (tempfile::TempDir, Two) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("session.json");
    let rule = "workspaces.count = 3\n[[windows.rule]]\napp = 'dwerg'\nworkspace = 3\n";
    let login = |more: &str| Desk::with_session(&["640x480"], &format!("{rule}{more}"), &file);
    let desk = login("");
    let saved = Nested::start(&desk);
    desk.advance(ms(3_500));
    desk.until("it is written", |_| std::fs::read_to_string(&file).is_ok_and(|all| all.contains("dwerg")));
    drop(desk);
    drop(saved);
    (folder, two_in(login(more)))
}

/// The window of `dwerg`.
fn nested(two: &Two) -> u32 {
    two.desk.report().windows.iter().find(|(_, app, _)| app == "dwerg").unwrap().0
}

#[test]
fn a_game_that_the_user_starts_again_comes_into_view_while_the_login_waits_for_it() {
    for (is_used, is_called) in [(true, true), (true, false), (false, true)] {
        let (_folder, mut two) = login_again("[apps.dwerg]\ngame = true");
        if is_used {
            click(&two.desk, 50., 150.);
        }
        let used = two.state().0;
        // A child of the app in front, or what the login brings back. A launcher that nobody has used brings back its own.
        let _called = is_called.then(|| Nested::start(&two.desk));
        if !is_called {
            Nested::start_apart(&two.desk, || ());
        }
        let comes = is_used && is_called;
        assert_eq!(
            two.state(),
            (if comes { nested(&two) } else { used }, vec![]),
            "used: {is_used}, called: {is_called}"
        );
    }
}

/// A window of the last session has its turn on the workspace that it was on, unless it is what the user started.
#[test]
fn what_the_user_starts_comes_into_view_while_the_login_waits_for_it() {
    for is_started in [true, false] {
        let (_folder, mut two) = login_again("");
        click(&two.desk, 50., 150.);
        let used = two.state().0;
        // It leaves the token in its environment.
        let token = token(&mut two.shell, None);
        let variables = [("XDG_ACTIVATION_TOKEN", &*token)];
        let _started = Nested::start_with(&two.desk, if is_started { &variables } else { &[] });
        assert_eq!(two.state(), (if is_started { nested(&two) } else { used }, vec![]), "started: {is_started}");
    }
}

#[test]
fn a_fresh_shell_launch_follows_the_window_rule_but_an_outdated_one_does_not() {
    for stale in [false, true] {
        let mut two = two();
        two.desk.control(&Command::Settings {
            toml: "workspaces.count = 3\n[[windows.rule]]\napp = 'canarycode'\nworkspace = 3".into(),
        });
        let mut existing = app(&two.desk);
        let other = existing.bare_window();
        other.toplevel.set_app_id("canarycode".into());
        existing.paint(&other.surface, (100, 100), GREEN);
        other.surface.commit();
        existing.sync();
        assert_eq!(two.state().1, vec![3]);
        let mut app = app(&two.desk);
        let chosen = token(&mut two.shell, None);
        if stale {
            click(&two.desk, 50., 150.);
        }
        let window = app.bare_window();
        window.toplevel.set_app_id("canarycode".into());
        activate(&mut app, &chosen, &window.surface);
        app.paint(&window.surface, (100, 100), BLUE);
        window.surface.commit();
        app.sync();
        assert_eq!(two.state(), if stale { (1, vec![3, 4]) } else { (4, vec![3]) });
    }
}

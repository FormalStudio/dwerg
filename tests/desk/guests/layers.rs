//! Layer-shell for every app: where its surfaces are, who has the keyboard and who the pointer.

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Role};
use wayland_client::protocol::{wl_output::WlOutput, wl_surface::WlSurface};
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
    layer_shell::v1::client::{
        zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
        zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
    },
};

use super::{BLUE, GREEN, RED, window_at};
use crate::windows::{
    app,
    client::{App, Window},
    ms, rgba, shell,
};

/// From `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const KEY_A: u32 = 30;

pub struct Overlay {
    pub surface: WlSurface,
    pub layer: ZwlrLayerSurfaceV1,
}

/// A layer surface before its first commit.
pub fn bare(app: &App, output: Option<&WlOutput>, layer: Layer) -> Overlay {
    let surface = app.surface();
    let shell = app.bind::<ZwlrLayerShellV1>();
    let layer = shell.get_layer_surface(&surface, output, layer, "test".into(), &app.handle, ());
    Overlay { surface, layer }
}

/// Asks for a size, and shows a picture of that.
pub fn show(app: &mut App, overlay: &Overlay, size: (i32, i32), color: u32) {
    overlay.layer.set_size(size.0 as u32, size.1 as u32);
    overlay.surface.commit();
    app.sync();
    overlay.layer.ack_configure(app.serial(&overlay.layer));
    app.paint(&overlay.surface, size, color);
    overlay.surface.commit();
    app.sync();
}

pub fn overlay(app: &mut App, layer: Layer, size: (i32, i32), color: u32) -> Overlay {
    let overlay = bare(app, None, layer);
    show(app, &overlay, size, color);
    overlay
}

fn configured(app: &App, overlay: &Overlay) -> (u32, u32) {
    let told = app.last(&overlay.layer, "Configure").unwrap();
    let number = |name: &str| {
        let from = told.split_once(name).unwrap().1.trim_start_matches(": ");
        from.split([',', ' ']).next().unwrap().parse().unwrap()
    };
    (number("width"), number("height"))
}

/// A window that fills its output and has the keyboard, with no event on record.
fn game(desk: &Desk, app: &mut App, size: (i32, i32)) -> Window {
    let window = window_at(desk, app, (0., 0.), size, BLUE);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, size, BLUE);
    window.surface.commit();
    app.sync();
    desk.frame();
    app.sync();
    app.forget();
    window
}

fn press(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: LEFT, pressed });
    }
}

fn tap(desk: &Desk, app: &mut App) -> bool {
    app.forget();
    for pressed in [true, false] {
        desk.control(&Command::Key { code: KEY_A, pressed });
    }
    app.sync();
    app.last(&app.keyboard, "Key").is_some()
}

#[test]
fn an_overlay_is_over_a_game_and_under_an_authentication_dialog() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut discord, mut shell) = (app(&desk), app(&desk), shell(&desk));
    let window = game(&desk, &mut playing, (640, 480));
    let top = overlay(&mut discord, Layer::Top, (400, 300), RED);
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(BLUE), "a bar is under a fullscreen window");
    let over = overlay(&mut discord, Layer::Overlay, (400, 300), GREEN);
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(GREEN));

    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), 0xffff_ffff);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    desk.advance(ms(1000));
    let picture = desk.capture(1);
    assert_eq!(picture.at(320, 240), [255; 4]);
    assert_ne!(picture.at(130, 100), rgba(GREEN), "the dialog darkens the overlay like all the rest");

    // It cannot take the keyboard from there, and gets no press.
    over.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    over.surface.commit();
    discord.sync();
    assert!(!tap(&desk, &mut discord) && tap(&desk, &mut shell));
    press(&desk, 130., 100.);
    discord.sync();
    assert_eq!(discord.last(&discord.pointer, "Button"), None);
    dialog.role.close();
    dialog.surface.commit();
    shell.sync();
    desk.advance(ms(1000));
    assert!(tap(&desk, &mut discord));

    // The game never heard of any size or state.
    top.layer.destroy();
    over.layer.destroy();
    discord.sync();
    playing.sync();
    assert_eq!((playing.told(&window.toplevel).len(), playing.told(&window.xdg).len()), (0, 0));
    assert!(tap(&desk, &mut playing));
}

#[test]
fn the_keyboard_goes_to_an_overlay_and_comes_back_in_the_same_step() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    let window = game(&desk, &mut playing, (640, 480));
    let ways: [fn(&Overlay); 3] = [
        |over| over.layer.set_keyboard_interactivity(KeyboardInteractivity::None),
        |over| over.surface.attach(None, 0, 0),
        |over| over.layer.destroy(),
    ];
    for give_up in ways {
        let over = overlay(&mut discord, Layer::Overlay, (100, 100), GREEN);
        assert!(tap(&desk, &mut playing), "one that does not ask gets nothing");
        over.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        over.surface.commit();
        discord.sync();
        assert!(tap(&desk, &mut discord) && !tap(&desk, &mut playing));
        playing.forget();
        give_up(&over);
        over.surface.commit();
        discord.sync();
        playing.sync();
        assert!(playing.last(&playing.keyboard, "Enter").is_some());
        assert!(tap(&desk, &mut playing));
        assert!(playing.told(&window.toplevel).is_empty(), "it was active all the time");
    }
}

#[test]
fn a_surface_that_takes_keys_on_demand_has_them_from_a_press_on_it_to_one_beside_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut writing, mut notes) = (app(&desk), app(&desk));
    window_at(&desk, &mut writing, (300., 100.), (200, 200), BLUE);
    let note = bare(&notes, None, Layer::Bottom);
    note.layer.set_anchor(Anchor::Top | Anchor::Left);
    note.layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    show(&mut notes, &note, (100, 100), GREEN);
    assert!(tap(&desk, &mut writing));
    press(&desk, 50., 50.);
    assert!(tap(&desk, &mut notes) && !tap(&desk, &mut writing));
    press(&desk, 400., 200.);
    assert!(tap(&desk, &mut writing));
    press(&desk, 50., 50.);
    assert!((0..3).all(|_| tap(&desk, &mut notes)));
    window_at(&desk, &mut writing, (300., 100.), (200, 200), RED);
    assert!(tap(&desk, &mut notes), "a window that nobody asked for, while somebody is typing");
    window_at(&desk, &mut notes, (300., 100.), (200, 200), RED);
    assert!(notes.last(&notes.keyboard, "Leave").is_some() && !tap(&desk, &mut writing), "one of the app in use");
}

/// A surface that takes keys on demand, as a launcher is.
fn launcher(app: &mut App, layer: Layer) -> Overlay {
    let launcher = bare(app, None, layer);
    launcher.layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    show(app, &launcher, (100, 100), GREEN);
    launcher
}

#[test]
fn a_launcher_has_the_keyboard_when_it_appears_and_gives_it_back() {
    let desk = Desk::start(&["640x480"]);
    let (mut writing, mut runs) = (app(&desk), app(&desk));
    window_at(&desk, &mut writing, (300., 100.), (200, 200), BLUE);
    for (layer, has) in [(Layer::Background, false), (Layer::Bottom, false), (Layer::Top, true), (Layer::Overlay, true)]
    {
        let launcher = launcher(&mut runs, layer);
        assert_eq!((tap(&desk, &mut runs), tap(&desk, &mut writing)), (has, !has), "{layer:?}");
        press(&desk, 400., 200.);
        runs.paint(&launcher.surface, (100, 100), RED);
        launcher.surface.commit();
        runs.sync();
        assert!(tap(&desk, &mut writing) && !tap(&desk, &mut runs), "another picture is no new surface");
        press(&desk, 280., 240.);
        assert!(tap(&desk, &mut runs));
        launcher.layer.destroy();
        runs.sync();
        assert!(tap(&desk, &mut writing), "{layer:?}");
    }
    let launcher = launcher(&mut runs, Layer::Top);
    assert!(tap(&desk, &mut runs));
    launcher.surface.attach(None, 0, 0);
    launcher.surface.commit();
    runs.sync();
    assert!(tap(&desk, &mut writing), "it was taken down");
}

#[test]
fn a_launcher_does_not_take_the_keyboard_from_the_lock_the_shell_a_menu_or_a_game() {
    let desk = Desk::start(&["640x480"]);
    let (mut writing, mut runs) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut writing, (300., 100.), (200, 200), BLUE);
    for role in [Role::Dialog, Role::Lock] {
        let client = if role == Role::Lock { Client::Lock } else { Client::Shell };
        desk.control(&Command::Lock(role == Role::Lock));
        let mut other = App::new(desk.connect_as(client).connection.clone());
        let part = other.part(role, "", (role == Role::Lock).then_some(0), (640, 480));
        other.fill(&part, (640, 480), GREEN);
        if role == Role::Dialog {
            part.role.open();
            part.surface.commit();
            other.sync();
        }
        launcher(&mut runs, Layer::Overlay);
        assert!(tap(&desk, &mut other) && !tap(&desk, &mut runs), "{role:?}");
        if role == Role::Dialog {
            // One that only goes is still being written in.
            part.role.close();
        }
        part.role.destroy();
        part.surface.destroy();
        other.sync();
        desk.control(&Command::Lock(false));
        assert!(tap(&desk, &mut writing) && !tap(&desk, &mut runs), "{role:?}: nor afterwards");
    }

    press(&desk, 400., 200.);
    writing.sync();
    let menu = writing.bare_popup(Some(&window.xdg), &writing.below((50, 50), (0, 0, 100, 100)));
    menu.popup.grab(&writing.seat, writing.serial(&writing.pointer));
    writing.show_popup(&menu, (50, 50), RED);
    launcher(&mut runs, Layer::Overlay);
    assert!(tap(&desk, &mut writing) && !tap(&desk, &mut runs));
    assert!(writing.last(&menu.popup, "PopupDone").is_none(), "the menu stays open");

    let mut playing = app(&desk);
    game(&desk, &mut playing, (640, 480));
    // The first one closes the menu.
    for _ in 0..2 {
        press(&desk, 50., 400.);
    }
    launcher(&mut runs, Layer::Top);
    assert!(tap(&desk, &mut playing) && !tap(&desk, &mut runs), "nobody sees it");
}

#[test]
fn a_launcher_that_a_fullscreen_window_covers_has_no_keys_any_more() {
    let desk = Desk::start(&["640x480"]);
    for keys in [KeyboardInteractivity::OnDemand, KeyboardInteractivity::Exclusive] {
        let (mut writing, mut runs) = (app(&desk), app(&desk));
        let window = window_at(&desk, &mut writing, (300., 100.), (200, 200), BLUE);
        let launcher = launcher(&mut runs, Layer::Top);
        launcher.layer.set_keyboard_interactivity(keys);
        launcher.surface.commit();
        runs.sync();
        press(&desk, 280., 240.);
        assert!(tap(&desk, &mut runs));
        window.toplevel.set_fullscreen(None);
        writing.sync();
        assert!(tap(&desk, &mut writing) && !tap(&desk, &mut runs), "{keys:?}");
        window.toplevel.unset_fullscreen();
        writing.sync();
        let asks_always = keys == KeyboardInteractivity::Exclusive;
        assert_eq!((tap(&desk, &mut runs), tap(&desk, &mut writing)), (asks_always, !asks_always));
    }
}

#[test]
fn the_window_in_use_has_the_keys_again_when_it_is_picked_from_a_list() {
    let desk = Desk::start(&["640x480"]);
    let (mut writing, mut runs, mut shell) = (app(&desk), app(&desk), shell(&desk));
    window_at(&desk, &mut writing, (300., 100.), (200, 200), BLUE);
    shell.bind::<ZwlrForeignToplevelManagerV1>();
    shell.sync();
    launcher(&mut runs, Layer::Top);
    assert!(tap(&desk, &mut runs));
    shell.heard.listed[0].activate(&shell.seat);
    shell.sync();
    assert!(tap(&desk, &mut writing) && !tap(&desk, &mut runs));
}

#[test]
fn a_press_outside_the_input_region_is_the_games() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    game(&desk, &mut playing, (640, 480));
    let over = bare(&discord, None, Layer::Overlay);
    let region = discord.compositor.create_region(&discord.handle, ());
    region.add(0, 0, 100, 480);
    over.surface.set_input_region(Some(&region));
    over.layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    desk.control(&Command::Pointer { x: 200., y: 200. });
    show(&mut discord, &over, (640, 480), GREEN);
    assert!(tap(&desk, &mut discord), "it appeared");
    discord.forget();
    press(&desk, 320., 240.);
    desk.frame();
    playing.sync();
    discord.sync();
    assert!(playing.last(&playing.pointer, "Button").is_some());
    assert!(discord.told(&discord.pointer).is_empty());
    assert!(tap(&desk, &mut playing) && !tap(&desk, &mut discord));
    press(&desk, 50., 240.);
    discord.sync();
    assert!(discord.last(&discord.pointer, "Button").is_some());
}

#[test]
fn a_bar_keeps_windows_away_while_it_is_shown_and_begins_below_the_panel() {
    let desk = Desk::start(&["640x480"]);
    let (mut working, mut bars, mut shell) = (app(&desk), app(&desk), shell(&desk));
    let window = working.bare_window();
    window.toplevel.set_maximized();
    let height = |working: &mut App| {
        working.sync();
        let told = working.last(&window.toplevel, "Configure").unwrap();
        told.split_once("height: ").unwrap().1.split(',').next().unwrap().parse::<u32>().unwrap()
    };
    working.sync();
    working.ack(&window.xdg);
    working.paint(&window.surface, (640, 480), BLUE);
    window.surface.commit();
    assert_eq!(height(&mut working), 480);

    let bar = bare(&bars, None, Layer::Top);
    bar.layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
    bar.layer.set_exclusive_zone(40);
    bar.layer.set_size(0, 40);
    bar.surface.commit();
    bars.sync();
    assert_eq!((configured(&bars, &bar), height(&mut working)), ((640, 40), 480), "nothing to see yet");
    show(&mut bars, &bar, (640, 40), GREEN);
    assert_eq!(height(&mut working), 440);

    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), RED);
    assert_eq!(height(&mut working), 408);
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!([picture.at(320, 10), picture.at(320, 34), picture.at(320, 70)], [RED, GREEN, GREEN].map(rgba));

    bar.surface.attach(None, 0, 0);
    bar.surface.commit();
    bars.sync();
    assert_eq!(height(&mut working), 448);
    // Everything it asked for is forgotten, so it says it again.
    bar.layer.set_anchor(Anchor::Bottom | Anchor::Left | Anchor::Right);
    bar.layer.set_exclusive_zone(20);
    show(&mut bars, &bar, (640, 20), GREEN);
    assert_eq!(height(&mut working), 428);
    drop(bars);
    desk.until("the bar is gone", |_| height(&mut working) == 448);
}

#[test]
fn without_an_output_it_is_beside_the_focused_window_and_it_closes_with_its_output() {
    let desk = Desk::start(&["640x480", "800x600"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    desk.control(&Command::Pointer { x: 700., y: 100. });
    game(&desk, &mut playing, (800, 600));
    desk.control(&Command::Pointer { x: 10., y: 10. });
    let first = overlay(&mut discord, Layer::Overlay, (100, 100), GREEN);
    first.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    first.surface.commit();
    let named = bare(&discord, Some(&discord.outputs[0]), Layer::Overlay);
    show(&mut discord, &named, (100, 100), RED);
    desk.frame();
    let middles = [desk.capture(1).at(320, 240), desk.capture(2).at(400, 300)];
    assert_eq!(middles, [RED, GREEN].map(rgba));

    desk.control(&Command::Disconnect { output: 2 });
    discord.sync();
    assert_eq!(discord.last(&first.layer, "Closed"), Some("Closed"));
    assert_eq!(discord.last(&named.layer, "Closed"), None);
    assert!(tap(&desk, &mut playing), "nobody else has the keyboard");
    // It has not read that yet, and goes on for a while.
    discord.paint(&first.surface, (100, 100), GREEN);
    first.surface.commit();
    first.layer.destroy();
    let again = overlay(&mut discord, Layer::Overlay, (100, 100), GREEN);
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(GREEN));

    desk.control(&Command::Connect { output: "800x600".into() });
    discord.sync();
    assert_eq!(discord.last(&again.layer, "Closed"), None);
}

#[test]
fn a_menu_of_a_bar_is_at_the_bar_and_goes_with_it() {
    let desk = Desk::start(&["640x480"]);
    let mut bars = app(&desk);
    let bar = bare(&bars, None, Layer::Top);
    bar.layer.set_anchor(Anchor::Bottom);
    show(&mut bars, &bar, (200, 40), GREEN);
    let positioner = bars.below((100, 60), (0, 0, 50, 40));
    positioner
        .set_constraint_adjustment(wayland_protocols::xdg::shell::client::xdg_positioner::ConstraintAdjustment::FlipY);
    let menu = bars.bare_popup(None, &positioner);
    bar.layer.get_popup(&menu.popup);
    bars.show_popup(&menu, (100, 60), RED);
    desk.frame();
    // The bar is at 220, 440, and there is no room below it.
    assert_eq!(desk.capture(1).at(225, 390), rgba(RED));
    bar.surface.attach(None, 0, 0);
    bar.surface.commit();
    bars.sync();
    desk.frame();
    assert_eq!(bars.last(&menu.popup, "PopupDone"), Some("PopupDone"));
    assert_ne!(desk.capture(1).at(225, 390), rgba(RED));
}

#[test]
fn a_surface_cannot_be_a_layer_surface_twice_or_with_a_picture() {
    let mut desk = Desk::start(&["640x480"]);
    let mut twice = app(&desk);
    let first = bare(&twice, None, Layer::Top);
    let shell = twice.bind::<ZwlrLayerShellV1>();
    shell.get_layer_surface(&first.surface, None, Layer::Top, String::new(), &twice.handle, ());
    assert_eq!(twice.error(), ("zwlr_layer_shell_v1".into(), 0));

    let mut early = app(&desk);
    let surface = early.surface();
    early.paint(&surface, (10, 10), RED);
    surface.commit();
    let shell = early.bind::<ZwlrLayerShellV1>();
    shell.get_layer_surface(&surface, None, Layer::Top, String::new(), &early.handle, ());
    assert_eq!(early.error(), ("zwlr_layer_shell_v1".into(), 2));

    let mut parent = app(&desk);
    let window = parent.window((100, 100), BLUE);
    let bar = overlay(&mut parent, Layer::Top, (10, 10), RED);
    let menu = parent.bare_popup(Some(&window.xdg), &parent.below((10, 10), (0, 0, 1, 1)));
    bar.layer.get_popup(&menu.popup);
    assert_eq!(parent.error(), ("xdg_wm_base".into(), 3));
    assert!(desk.is_alive());
}

#[test]
fn numbers_out_of_all_bounds_do_no_harm() {
    let mut desk = Desk::start(&["640x480"]);
    let mut bad = app(&desk);
    let edges = [Anchor::Top, Anchor::Bottom, Anchor::Left, Anchor::Right];
    for (edge, margin) in edges.into_iter().zip([i32::MIN, i32::MAX, -1, i32::MAX]) {
        let over = bare(&bad, None, Layer::Overlay);
        over.layer.set_anchor(edge);
        over.layer.set_exclusive_zone(i32::MAX);
        over.layer.set_margin(margin, margin, margin, margin);
        show(&mut bad, &over, (50, 50), RED);
        over.layer.set_size(u32::MAX, u32::MAX);
        over.surface.commit();
        bad.sync();
    }
    desk.frame();
    let mut good = app(&desk);
    let window = good.bare_window();
    window.toplevel.set_maximized();
    good.sync();
    let told = good.last(&window.toplevel, "Configure").unwrap().to_owned();
    assert!(told.contains("width: 320, height: 240"), "{told}");
    drop(bad);
    desk.advance(ms(100));
    assert!(desk.is_alive());
}

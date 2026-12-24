//! Windows, their popups and subsurfaces, and who gets the input.

pub mod client;
mod cost;
mod input;

use std::{
    os::{fd::AsFd, unix::net::UnixStream},
    time::Duration,
};

use client::{App, Popup, Window};
use dwerg_comp::control::{Command, Level};
use dwerg_protocol::client::dwerg_surface_v1::Placement;
use dwerg_test::{Client, Desk, Role};
use wayland_client::{Connection, Proxy, backend::ObjectId, protocol::wl_shm};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        viewporter::client::wp_viewporter::WpViewporter,
    },
    xdg::{
        decoration::zv1::client::{
            zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, zxdg_toplevel_decoration_v1::Mode,
        },
        shell::client::{xdg_positioner::ConstraintAdjustment, xdg_toplevel::XdgToplevel},
    },
};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
const RED: u32 = 0xffe0_1b24;
/// From `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;

/// A colour as a picture has it.
pub fn rgba(color: u32) -> [u8; 4] {
    let [a, r, g, b] = color.to_be_bytes();
    [r, g, b, a]
}

/// An ordinary app.
pub fn app(desk: &Desk) -> App {
    App::new(Connection::from_socket(UnixStream::connect(desk.socket()).unwrap()).unwrap())
}

/// The shell.
pub fn shell(desk: &Desk) -> App {
    App::new(desk.connect_as(Client::Shell).connection.clone())
}

pub fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

#[test]
fn a_surface_hidden_before_its_frame_still_gets_its_callback() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    shell.fill(&popup, (100, 100), BLUE);
    // Such a one closes without a motion.
    popup.role.set_placement(Placement::Caret);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.frame();

    let callback = popup.surface.frame(&shell.handle, ());
    shell.fill(&popup, (100, 100), BLUE);
    popup.role.close();
    shell.sync();
    desk.frame();
    desk.advance(ms(60));
    shell.sync();
    assert!(shell.told(&callback).is_empty(), "not more often than ten times a second");
    desk.advance(ms(60));
    shell.sync();
    assert_eq!(shell.told(&callback).len(), 1);
}

#[test]
fn a_hidden_surface_that_commits_all_the_time_gets_one_callback_for_each_wait() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    let mut answers = Vec::new();
    let mut callbacks = Vec::new();
    for _ in 0..30 {
        callbacks.push(popup.surface.frame(&shell.handle, ()));
        shell.fill(&popup, (100, 100), BLUE);
        desk.advance(ms(10));
        shell.sync();
        answers.push(callbacks.iter().filter(|callback| !shell.told(*callback).is_empty()).count());
    }
    answers.dedup();
    assert_eq!(answers, [0, 10, 20, 30], "all that wait are answered at once, every 100 ms");
}

#[test]
fn a_callback_that_is_due_while_there_is_no_output_waits_for_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), BLUE);
    desk.frame();
    let callback = window.surface.frame(&app.handle, ());
    window.surface.commit();
    app.sync();
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(2000));
    app.sync();
    assert!(app.told(&callback).is_empty());
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.advance(ms(2000));
    app.sync();
    assert_eq!(app.told(&callback).len(), 1);
}

/// Opens a window whose place on the desktop is known.
fn window_at(desk: &Desk, app: &mut App, name: &str, place: (f64, f64), size: (i32, i32), color: u32) -> Window {
    desk.control(&Command::Wish {
        app: name.into(),
        place: Some(place),
        level: Level::Normal,
        listed: true,
        focus: true,
    });
    let window = app.bare_window();
    window.toplevel.set_app_id(name.into());
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
    window
}

/// It is on the workspace that is seen, but no pixel of it is.
#[test]
fn a_window_beside_its_output_draws_once_a_second_until_it_comes_in() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (-100., 100.), (100, 50), GREEN);
    desk.advance(ms(500));
    let mut answers_in = |width: i32, time: u64| {
        let mut answers = 0;
        let mut callback = window.surface.frame(&app.handle, ());
        app.paint(&window.surface, (width, 50), GREEN);
        window.surface.commit();
        for _ in 0..time / 10 {
            desk.advance(ms(10));
            app.sync();
            if !app.told(&callback).is_empty() {
                answers += 1;
                callback = window.surface.frame(&app.handle, ());
                app.paint(&window.surface, (width, 50), GREEN);
                window.surface.commit();
            }
        }
        answers
    };
    assert_eq!(answers_in(100, 3_050), 3);
    assert!(answers_in(150, 1_000) > 25, "one that is seen draws in each frame");
}

fn click(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
}

#[test]
fn bad_arguments_end_the_client_that_sent_them_and_nobody_else() {
    type Attack = fn(&mut App);
    let attacks: [(&str, Attack); 15] = [
        ("wl_subcompositor", |app| {
            let surface = app.surface();
            app.subcompositor.get_subsurface(&surface, &surface, &app.handle, ());
        }),
        ("wl_subcompositor", |app| {
            let mut parent = app.surface();
            for _ in 0..110 {
                let child = app.surface();
                app.subcompositor.get_subsurface(&child, &parent, &app.handle, ());
                parent = child;
            }
        }),
        ("wl_subcompositor", |app| {
            // The same from the leaf up.
            let mut child = app.surface();
            for _ in 0..110 {
                let parent = app.surface();
                app.subcompositor.get_subsurface(&child, &parent, &app.handle, ());
                child = parent;
            }
        }),
        ("wl_surface", |app| {
            let surface = app.surface();
            surface.set_buffer_scale(0);
            surface.commit();
        }),
        ("wl_surface", |app| {
            let window = app.bare_window();
            app.paint(&window.surface, (100_000, 1), BLUE);
            window.surface.commit();
        }),
        ("wp_viewport", |app| {
            let window = app.window((200, 100), BLUE);
            let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
            view.set_source(0.0, 0.0, 23.5, 100.0);
            window.surface.commit();
        }),
        ("wp_viewport", |app| {
            // Inside the buffer until its scale is 2.
            let window = app.window((200, 100), BLUE);
            let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
            view.set_source(50.0, 0.0, 51.0, 50.0);
            window.surface.set_buffer_scale(2);
            window.surface.commit();
        }),
        ("xdg_wm_base", |app| {
            let window = app.bare_window();
            window.xdg.ack_configure(app.serial(&window.xdg).wrapping_add(1000));
        }),
        ("xdg_surface", |app| {
            let surface = app.surface();
            let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
            xdg.get_toplevel(&app.handle, ());
            app.paint(&surface, (10, 10), BLUE);
            surface.commit();
        }),
        ("xdg_surface", |app| app.bare_window().xdg.set_window_geometry(0, 0, 0, 10)),
        ("xdg_toplevel", |app| app.bare_window().toplevel.set_min_size(-1, 0)),
        ("xdg_toplevel", |app| {
            let window = app.bare_window();
            window.toplevel.set_min_size(200, 200);
            window.toplevel.set_max_size(100, 100);
            window.surface.commit();
        }),
        ("xdg_positioner", |app| app.wm.create_positioner(&app.handle, ()).set_size(0, 5)),
        ("xdg_wm_base", |app| {
            // A popup of a popup of itself.
            let window = app.window((100, 100), BLUE);
            let place = app.below((10, 10), (0, 0, 10, 10));
            let first = app.bare_popup(Some(&window.xdg), &place);
            let second = app.bare_popup(Some(&first.xdg), &place);
            first.popup.destroy();
            first.xdg.destroy();
            let again = app.wm.get_xdg_surface(&first.surface, &app.handle, ());
            again.get_popup(Some(&second.xdg), &place, &app.handle, ());
            app.sync();
            second.popup.destroy();
            second.xdg.destroy();
            let last = app.wm.get_xdg_surface(&second.surface, &app.handle, ());
            last.get_popup(Some(&again), &place, &app.handle, ());
            again.ack_configure(12345);
        }),
        ("xdg_wm_base", |app| {
            let window = app.window((100, 100), BLUE);
            let place = app.below((10, 10), (0, 0, 10, 10));
            let mut parent = window.xdg;
            for _ in 0..110 {
                parent = app.bare_popup(Some(&parent), &place).xdg;
            }
        }),
    ];
    let mut desk = Desk::start(&["640x480"]);
    let mut witness = app(&desk);
    witness.window((640, 480), GREEN);
    for (i, (interface, attack)) in attacks.into_iter().enumerate() {
        let mut attacker = app(&desk);
        attack(&mut attacker);
        assert_eq!(attacker.error().0, interface, "attack {i}");
        assert!(desk.is_alive(), "attack {i}");
        desk.frame();
        witness.sync();
    }
    assert_eq!(desk.capture(1).at(10, 10), rgba(GREEN));
}

#[test]
fn a_pool_that_is_shorter_than_it_says_ends_its_client_only() {
    let mut desk = Desk::start(&["640x480"]);
    let mut witness = app(&desk);
    witness.window((640, 480), GREEN);
    let mut attacker = app(&desk);
    let window = attacker.bare_window();
    let file = std::fs::File::from(rustix::fs::memfd_create("short", rustix::fs::MemfdFlags::CLOEXEC).unwrap());
    file.set_len(64).unwrap();
    let pool = attacker.shm.create_pool(file.as_fd(), 100 * 100 * 4, &attacker.handle, ());
    let buffer = pool.create_buffer(0, 100, 100, 400, wl_shm::Format::Argb8888, &attacker.handle, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.surface.commit();
    assert!(attacker.is_dead());
    desk.frame();
    witness.sync();
    assert!(desk.is_alive());
    assert_eq!(desk.capture(1).at(320, 240), rgba(GREEN));
}

#[test]
fn a_window_says_what_it_wants_to_be_before_its_first_picture() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    toplevel.set_fullscreen(None);
    surface.commit();
    app.sync();
    assert_eq!(app.told(&xdg).len(), 1, "one configure");
    let configure = app.last(&toplevel, "Configure ").unwrap();
    assert!(configure.starts_with("Configure { width: 640, height: 480"), "{configure}");
    toplevel.unset_fullscreen();
    app.sync();
    let configure = app.last(&toplevel, "Configure ").unwrap();
    assert!(configure.starts_with("Configure { width: 0, height: 0"), "{configure}");
}

#[test]
fn every_wish_is_answered_with_a_configure() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((200, 100), BLUE);
    app.sync();
    for wish in [XdgToplevel::set_maximized, XdgToplevel::set_maximized, XdgToplevel::unset_maximized] {
        app.forget();
        wish(&window.toplevel);
        app.sync();
        assert_eq!(app.told(&window.xdg).len(), 1);
        app.ack(&window.xdg);
    }
}

#[test]
fn a_window_that_was_hidden_can_be_shown_again() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((200, 100), BLUE);
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().windows.len(), 0);
    app.forget();
    window.surface.commit();
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (200, 100), GREEN);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.report().windows.len(), 1);
    assert_eq!(desk.capture(1).at(320, 240), rgba(GREEN));
}

#[test]
fn a_shadow_is_not_part_of_the_window() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "behind", (0., 0.), (640, 480), GREEN);
    desk.control(&Command::Wish {
        app: "shadow".into(),
        place: Some((100., 100.)),
        level: Level::Normal,
        listed: true,
        focus: true,
    });
    let window = app.bare_window();
    window.toplevel.set_app_id("shadow".into());
    window.xdg.set_window_geometry(20, 20, 60, 60);
    app.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(79, 100), picture.at(80, 80)), (rgba(GREEN), rgba(BLUE)));
    assert_eq!((picture.at(179, 179), picture.at(180, 100)), (rgba(BLUE), rgba(GREEN)));
}

#[test]
fn a_window_lies_as_before_when_the_last_output_comes_back() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "shadow", (100., 100.), (100, 100), BLUE);
    window.xdg.set_window_geometry(20, 20, 60, 60);
    window.surface.commit();
    let popup = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (0, 0, 10, 10)));
    app.show_popup(&popup, (50, 50), GREEN);
    let edges = |output| {
        desk.frame();
        let picture = desk.capture(output);
        [(79, 80), (80, 80), (179, 179), (180, 179)].map(|(x, y)| picture.at(x, y) == rgba(BLUE))
    };
    assert_eq!(edges(1), [false, true, true, false]);
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(100));
    desk.control(&Command::Connect { output: "640x480".into() });
    assert_eq!(edges(2), [false, true, true, false]);
    app.sync();
    assert!(app.last(&popup.popup, "PopupDone").is_some(), "what hung from it is gone");
}

#[test]
fn a_window_that_draws_itself_wider_stays_on_its_output() {
    let desk = Desk::start(&["1920x1080", "1920x1080"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "wide", (1450., 100.), (800, 100), BLUE);
    app.paint(&window.surface, (1000, 100), GREEN);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(app.order(&[window.surface.id()]), ["Enter"]);
    assert_eq!(app.last(&window.surface, "Enter"), Some(format!("Enter {{ output: {:?} }}", app.outputs[0]).as_str()));
    assert_eq!(desk.capture(1).at(1500, 150), rgba(GREEN));
}

#[test]
fn input_goes_through_what_is_not_in_the_input_region() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let behind = window_at(&desk, &mut app, "behind", (100., 100.), (200, 200), GREEN);
    let front = window_at(&desk, &mut app, "front", (100., 100.), (200, 200), BLUE);
    let region = app.compositor.create_region(&app.handle, ());
    region.add(0, 0, 100, 200);
    front.surface.set_input_region(Some(&region));
    front.surface.commit();
    app.sync();
    desk.frame();
    let mut entered = |x: f64| {
        app.forget();
        desk.control(&Command::Pointer { x, y: 150. });
        app.sync();
        app.last(&app.pointer, "Enter").map(ToOwned::to_owned).unwrap_or_default()
    };
    let (left, right) = (entered(150.), entered(250.));
    assert!(left.contains(&format!("{:?}", front.surface)) && left.contains("surface_x: 50.0"), "{left}");
    assert!(right.contains(&format!("{:?}", behind.surface)) && right.contains("surface_x: 150.0"), "{right}");
}

#[test]
fn a_subsurface_is_drawn_and_pointed_at_where_it_is() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let child = app.surface();
    let place = app.subcompositor.get_subsurface(&child, &window.surface, &app.handle, ());
    place.set_position(80, 10);
    app.paint(&child, (40, 40), BLUE);
    child.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(190, 120), rgba(GREEN), "a synchronised one waits for its parent");
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(190, 120), picture.at(210, 120)), (rgba(BLUE), rgba(BLUE)));
    desk.control(&Command::Pointer { x: 210., y: 120. });
    app.sync();
    let enter = app.last(&app.pointer, "Enter").unwrap();
    assert!(enter.contains(&format!("{child:?}")) && enter.contains("surface_x: 30.0"), "{enter}");

    place.place_below(&window.surface);
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(190, 120), picture.at(210, 120)), (rgba(GREEN), rgba(BLUE)));

    child.destroy();
    app.sync();
    desk.frame();
    assert_ne!(desk.capture(1).at(210, 120), rgba(BLUE));
    place.destroy();
    window.surface.commit();
    app.sync();
}

#[test]
fn a_surface_that_stops_being_a_subsurface_is_gone_at_once() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let (video, controls) = (app.surface(), app.surface());
    let in_window = app.subcompositor.get_subsurface(&video, &window.surface, &app.handle, ());
    let in_video = app.subcompositor.get_subsurface(&controls, &video, &app.handle, ());
    in_window.set_position(10, 10);
    in_window.set_desync();
    in_video.set_position(20, 0);
    app.paint(&controls, (20, 40), RED);
    controls.commit();
    app.paint(&video, (40, 40), BLUE);
    video.commit();
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(115, 120), picture.at(140, 120)), (rgba(BLUE), rgba(RED)));
    desk.control(&Command::Pointer { x: 140., y: 120. });
    app.sync();
    assert!(app.last(&app.pointer, "Enter").unwrap().contains(&format!("{controls:?}")));

    in_window.destroy();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(115, 120), picture.at(140, 120)), (rgba(GREEN), rgba(GREEN)), "with what is in it");
    app.sync();
    assert!(app.last(&app.pointer, "Enter").unwrap().contains(&format!("{:?}", window.surface)));

    // Given to another window while the first one still has it in its picture, it is drawn in the new one alone.
    let other = window_at(&desk, &mut app, "other", (300., 100.), (100, 100), GREEN);
    let again = app.subcompositor.get_subsurface(&video, &window.surface, &app.handle, ());
    again.set_position(10, 10);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(115, 120), rgba(BLUE));
    again.destroy();
    let moved = app.subcompositor.get_subsurface(&video, &other.surface, &app.handle, ());
    moved.set_position(10, 10);
    other.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(115, 120), picture.at(315, 120)), (rgba(GREEN), rgba(BLUE)));
}

#[test]
fn a_popup_is_put_where_there_is_room() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 300.), (200, 180), GREEN);
    let place = app.below((100, 60), (10, 100, 50, 10));
    let popup = app.bare_popup(Some(&window.xdg), &place);
    app.show_popup(&popup, (100, 60), BLUE);
    assert_eq!(app.last(&popup.popup, "Configure"), Some("Configure { x: 10, y: 110, width: 100, height: 60 }"));
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(110, 410), picture.at(110, 409)), (rgba(BLUE), rgba(GREEN)));

    // Under this one there is no room, and it may go to the other side.
    let place = app.below((100, 60), (10, 150, 50, 10));
    place.set_constraint_adjustment(ConstraintAdjustment::FlipY);
    popup.popup.reposition(&place, 7);
    app.sync();
    assert_eq!(app.last(&popup.popup, "Repositioned"), Some("Repositioned { token: 7 }"));
    assert_eq!(app.last(&popup.popup, "Configure"), Some("Configure { x: 10, y: 90, width: 100, height: 60 }"));
    app.ack(&popup.xdg);
    popup.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(110, 390), picture.at(110, 450)), (rgba(BLUE), rgba(GREEN)));
}

#[test]
fn a_menu_has_the_keyboard_until_a_press_beside_it() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    window_at(&desk, &mut other, "other", (400., 100.), (100, 100), BLUE);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    click(&desk, 110., 110.);
    app.sync();
    let place = app.below((50, 50), (0, 0, 10, 10));
    let mut menus: Vec<Popup> = Vec::new();
    for _ in 0..2 {
        let parent = menus.last().map_or(&window.xdg, |menu| &menu.xdg);
        let menu = app.bare_popup(Some(parent), &place);
        menu.popup.grab(&app.seat, app.serial(&app.pointer));
        app.show_popup(&menu, (50, 50), BLUE);
        let enter = app.last(&app.keyboard, "Enter").unwrap();
        assert!(enter.contains(&format!("{:?}", menu.surface)), "{enter}");
        menus.push(menu);
    }
    other.sync();
    other.forget();
    app.forget();
    click(&desk, 450., 150.);
    app.sync();
    other.sync();
    assert!(menus.iter().all(|menu| app.told(&menu.popup) == ["PopupDone"]));
    assert!(other.last(&other.pointer, "Button").is_none(), "the press closed the menus and went no further");
    let enter = app.last(&app.keyboard, "Enter").unwrap();
    assert!(enter.contains(&format!("{:?}", window.surface)), "{enter}");
    click(&desk, 450., 150.);
    other.sync();
    assert!(other.last(&other.pointer, "Button").is_some(), "the next one arrives");
}

#[test]
fn a_menu_of_an_app_nobody_uses_is_closed_at_once() {
    let desk = Desk::start(&["640x480"]);
    let mut idle = app(&desk);
    let window = window_at(&desk, &mut idle, "idle", (400., 100.), (100, 100), BLUE);
    let mut used = app(&desk);
    window_at(&desk, &mut used, "used", (100., 100.), (100, 100), GREEN);
    let menu = idle.bare_popup(Some(&window.xdg), &idle.below((50, 50), (0, 0, 10, 10)));
    menu.popup.grab(&idle.seat, 1);
    menu.surface.commit();
    idle.sync();
    assert_eq!(idle.last(&menu.popup, "PopupDone"), Some("PopupDone"));
}

#[test]
fn a_menu_does_not_take_the_keyboard_from_a_dialog() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    click(&desk, 110., 110.);
    let mut shell = shell(&desk);
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), BLUE);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    app.sync();
    app.forget();
    let menu = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (0, 0, 10, 10)));
    menu.popup.grab(&app.seat, app.serial(&app.pointer));
    app.show_popup(&menu, (50, 50), BLUE);
    assert_eq!(app.last(&menu.popup, "PopupDone"), Some("PopupDone"));
    desk.control(&Command::Key { code: 30, pressed: true });
    app.sync();
    shell.sync();
    assert_eq!(app.told(&app.keyboard), [""; 0]);
    assert!(shell.last(&shell.keyboard, "Key ").is_some());
}

#[test]
fn a_press_counts_until_the_keyboard_is_somebody_elses() {
    let desk = Desk::start(&["640x480"]);
    let mut first = app(&desk);
    let window = window_at(&desk, &mut first, "first", (400., 100.), (100, 100), BLUE);
    click(&desk, 410., 110.);
    first.sync();
    let mut second = app(&desk);
    window_at(&desk, &mut second, "second", (100., 100.), (100, 100), GREEN);
    let menu = first.bare_popup(Some(&window.xdg), &first.below((50, 50), (0, 0, 10, 10)));
    menu.popup.grab(&first.seat, first.serial(&first.pointer));
    menu.surface.commit();
    first.sync();
    assert_eq!(first.last(&menu.popup, "PopupDone"), Some("PopupDone"));
}

#[test]
fn a_popup_goes_before_the_one_it_hangs_from() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    let place = app.below((50, 50), (0, 0, 10, 10));
    let lower = app.bare_popup(Some(&window.xdg), &place);
    app.show_popup(&lower, (50, 50), BLUE);
    let upper = app.bare_popup(Some(&lower.xdg), &place);
    app.show_popup(&upper, (50, 50), BLUE);
    lower.popup.destroy();
    let not_the_topmost_popup = 2;
    assert_eq!(app.error(), ("xdg_wm_base".into(), not_the_topmost_popup));
}

#[test]
fn a_window_and_its_popup_have_the_scale_of_their_output_and_not_of_the_pointers() {
    let desk = Desk::start(&["640x480", "960x720*1.5"]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 700., y: 100. });
    let window = app.window((100, 100), GREEN);
    desk.control(&Command::Pointer { x: 10., y: 10. });
    let scales: WpFractionalScaleManagerV1 = app.bind();
    let popup = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (0, 0, 10, 10)));
    let (of_window, of_popup) = (
        scales.get_fractional_scale(&window.surface, &app.handle, ()),
        scales.get_fractional_scale(&popup.surface, &app.handle, ()),
    );
    app.show_popup(&popup, (50, 50), BLUE);
    let second = format!("Enter {{ output: {:?} }}", app.outputs[1]);
    for (surface, scale) in [(&window.surface, &of_window), (&popup.surface, &of_popup)] {
        assert_eq!(app.last(scale, "PreferredScale"), Some("PreferredScale { scale: 180 }"));
        assert_eq!(app.last(surface, "Enter"), Some(second.as_str()));
    }
}

/// What a window and its popup are on two outputs of different scales, with an app that has heard all of it.
fn on_the_second_of_two() -> (Desk, App, Window, Popup, [ObjectId; 3]) {
    let desk = Desk::start(&["800x600", "960x720*1.5"]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 900., y: 100. });
    let window = app.window((100, 100), GREEN);
    window.toplevel.set_maximized();
    let popup = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (0, 0, 10, 10)));
    let scale = app.bind::<WpFractionalScaleManagerV1>().get_fractional_scale(&window.surface, &app.handle, ());
    app.show_popup(&popup, (50, 50), BLUE);
    app.forget();
    let of_window = [window.surface.id(), scale.id(), window.toplevel.id()];
    (desk, app, window, popup, of_window)
}

#[test]
fn a_window_is_never_on_no_output_while_it_goes_to_another() {
    let (desk, mut app, window, popup, of_window) = on_the_second_of_two();
    desk.control(&Command::Disconnect { output: 2 });
    app.sync();
    let order = ["Enter", "PreferredBufferScale", "PreferredScale", "ConfigureBounds", "Configure", "Leave"];
    assert_eq!(app.order(&of_window), order);
    let (first, second) = (format!("Enter {{ output: {:?} }}", app.outputs[0]), &app.outputs[1]);
    for surface in [&window.surface, &popup.surface] {
        assert_eq!(app.last(surface, "Enter"), Some(first.as_str()));
        assert_eq!(app.last(surface, "Leave"), Some(format!("Leave {{ output: {second:?} }}").as_str()));
    }
}

#[test]
fn an_output_can_be_bound_for_a_while_after_it_is_gone() {
    let (desk, mut app, ..) = on_the_second_of_two();
    let mut late = self::app(&desk);
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(9_900));
    app.output(1);
    app.sync();
    assert_eq!(app.heard.removed.len(), 1);
    desk.advance(ms(200));
    late.output(1);
    assert!(late.is_dead());
    app.sync();
}

#[test]
fn clients_keep_the_last_output_until_there_is_another() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    app.forget();
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(20_000));
    app.sync();
    assert_eq!((app.last(&window.surface, "Leave"), app.heard.removed.len()), (None, 0));
    desk.control(&Command::Connect { output: "800x600".into() });
    app.sync();
    app.output(1);
    app.sync();
    desk.advance(ms(1_000));
    app.sync();
    assert_eq!((app.order(&[window.surface.id()]), app.heard.removed.len()), (vec!["Enter", "Leave"], 1));
}

#[test]
fn a_window_on_a_display_that_is_swapped_for_another_moves_once() {
    let (desk, mut app, window, _, of_window) = on_the_second_of_two();
    desk.control(&Command::Swap { output: 2, by: "1920x1080@60*2".into() });
    app.sync();
    assert_eq!(app.order(&of_window).iter().filter(|event| **event == "Configure").count(), 1);
    assert_eq!(app.told(&window.surface).iter().filter(|event| event.starts_with("Enter")).count(), 1);
}

#[test]
fn the_only_display_swapped_for_another_leaves_no_window_on_none() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    app.forget();
    desk.control(&Command::Swap { output: 1, by: "800x600".into() });
    app.sync();
    app.output(1);
    app.sync();
    desk.advance(ms(1_000));
    app.sync();
    assert_eq!((app.order(&[window.surface.id()]), app.heard.removed.len()), (vec!["Enter", "Leave"], 1));
    assert_eq!(desk.capture(2).at(320, 240), rgba(GREEN));
}

#[test]
fn title_bars_are_drawn_by_the_client() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let manager: ZxdgDecorationManagerV1 = app.bind();
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    let decoration = manager.get_toplevel_decoration(&toplevel, &app.handle, ());
    decoration.set_mode(Mode::ServerSide);
    surface.commit();
    app.sync();
    assert_eq!(app.told(&decoration), ["Configure { mode: Value(ClientSide) }"]);
    assert_eq!(app.told(&xdg).len(), 1);
}

#[test]
fn a_window_with_a_place_is_there_on_its_first_frame() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (17., 33.), (50, 40), BLUE);
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!((picture.at(17, 33), picture.at(66, 72)), (rgba(BLUE), rgba(BLUE)));
    assert_ne!(picture.at(16, 33), rgba(BLUE));
}

#[test]
fn a_window_in_no_list_is_in_no_message_to_the_shell() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "listed", (0., 0.), (50, 40), BLUE);
    shell.sync();
    shell.forget();
    desk.control(&Command::Wish {
        app: "tooltip".into(),
        place: Some((100., 100.)),
        level: Level::Above,
        listed: false,
        focus: false,
    });
    let window = app.bare_window();
    window.toplevel.set_app_id("tooltip".into());
    app.paint(&window.surface, (50, 40), GREEN);
    window.surface.commit();
    window.toplevel.set_title("Other".into());
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(110, 110), rgba(GREEN), "it is in the picture");
    window.toplevel.destroy();
    window.xdg.destroy();
    app.sync();
    let late = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let about_it = |told: &&str| told.starts_with("Window") && !told.contains("listed");
    assert_eq!(shell.told(&model).into_iter().filter(about_it).collect::<Vec<_>>(), [""; 0]);
    assert_eq!(shell.told(&late).into_iter().filter(about_it).collect::<Vec<_>>(), [""; 0]);
}

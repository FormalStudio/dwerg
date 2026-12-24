//! Which buffers apps are told to share, with GPUs that are only spoken of.

use dwerg_comp::control::{Command, Gpu};
use dwerg_test::Desk;
use wayland_client::Proxy;
use wayland_protocols::wp::{
    content_type::v1::client::{wp_content_type_manager_v1::WpContentTypeManagerV1, wp_content_type_v1::Type},
    linux_dmabuf::zv1::client::{
        zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    },
};

use crate::windows::{
    BLUE, app,
    client::{App, Offer},
    window_at,
};

/// The numbers of two GPUs, and of the card that the displays hang on.
const APPS: u64 = 226 << 8 | 128;
const STRONG: u64 = 226 << 8 | 129;
const CARD: u64 = 226 << 8;
const LINEAR: u64 = 0;
/// The version of the protocol that Mesa speaks.
const MESAS: u32 = 5;
/// Two layouts of Intel's, and one of NVIDIA's.
const X: u64 = 1 << 56 | 1;
const Y: u64 = 1 << 56 | 2;
const BLOCKS: u64 = 3 << 56 | 0x60_6010;

fn apps() -> Gpu {
    Gpu { node: APPS, integrated: true, modifiers: vec![X, Y, LINEAR] }
}

fn strong() -> Gpu {
    Gpu { node: STRONG, integrated: false, modifiers: vec![BLOCKS, LINEAR] }
}

/// All that an object was told.
fn told(app: &App, feedback: &ZwpLinuxDmabufFeedbackV1) -> Vec<Offer> {
    let id = feedback.id();
    app.heard.offers.iter().filter(|(of, _)| *of == id).map(|(_, offer)| offer.clone()).collect()
}

fn plain(node: u64, modifiers: &[u64]) -> Offer {
    Offer { main: node, tranches: vec![(node, false, modifiers.to_vec())] }
}

#[test]
fn a_fullscreen_window_is_told_what_its_display_takes() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![apps(), strong()], plane: Some((CARD, vec![X, BLOCKS])) });
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let buffers: ZwpLinuxDmabufV1 = app.bind_as(MESAS);
    let all = buffers.get_default_feedback(&app.handle, ());
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    app.sync();
    let anywhere = plain(APPS, &[X, Y, LINEAR]);
    assert_eq!(told(&app, &all), std::slice::from_ref(&anywhere));
    assert_eq!(told(&app, &own), std::slice::from_ref(&anywhere));
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), BLUE);
    window.surface.commit();
    app.sync();
    let full = Offer { main: APPS, tranches: vec![(CARD, true, vec![X]), (APPS, false, vec![X, Y, LINEAR])] };
    assert_eq!(told(&app, &own), [anywhere.clone(), full.clone()], "once, whatever else changes");
    window.toplevel.set_title("Something else".into());
    window.surface.commit();
    app.sync();
    desk.frame();
    app.sync();
    assert_eq!(told(&app, &own).len(), 2);
    window.toplevel.unset_fullscreen();
    app.sync();
    assert_eq!(told(&app, &own), [anywhere.clone(), full, anywhere]);
    assert_eq!(told(&app, &all).len(), 1);
    let newest = app.bind::<ZwpLinuxDmabufV1>().get_default_feedback(&app.handle, ());
    app.sync();
    assert_eq!(told(&app, &newest)[0].tranches, told(&app, &all)[0].tranches);
}

#[test]
fn a_game_is_offered_the_strong_gpu_and_an_app_the_one_that_saves_power() {
    let desk = Desk::start(&["640x480"]);
    // The display hangs on the strong one.
    desk.control(&Command::Gpus { gpus: vec![strong(), apps()], plane: Some((CARD, vec![BLOCKS])) });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind_as(MESAS);
    let all = buffers.get_default_feedback(&app.handle, ());
    let mut windows = Vec::new();
    for name in ["app", "steam_app_620"] {
        let window = window_at(&desk, &mut app, name, (0., 0.), (100, 100), BLUE);
        windows.push(buffers.get_surface_feedback(&window.surface, &app.handle, ()));
    }
    app.sync();
    assert_eq!(told(&app, &all), [plain(APPS, &[X, Y, LINEAR])]);
    assert_eq!(told(&app, &windows[0]), [plain(APPS, &[LINEAR])], "the only layout that both read");
    assert_eq!(told(&app, &windows[1]), [plain(STRONG, &[BLOCKS, LINEAR])]);
}

#[test]
fn a_window_that_becomes_a_game_is_told_so() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![strong(), apps()], plane: Some((CARD, vec![BLOCKS])) });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind_as(MESAS);
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    let content = app.bind::<WpContentTypeManagerV1>().get_surface_content_type(&window.surface, &app.handle, ());
    content.set_content_type(Type::Game);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), BLUE);
    window.surface.commit();
    app.sync();
    let full =
        Offer { main: STRONG, tranches: vec![(CARD, true, vec![BLOCKS]), (STRONG, false, vec![BLOCKS, LINEAR])] };
    assert_eq!(told(&app, &own).last(), Some(&full));
}

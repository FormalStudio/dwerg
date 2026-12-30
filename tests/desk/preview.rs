//! A caller and a viewer on different connections. Neither draws a frame of the motion.

use dwerg_comp::control::Command;
use dwerg_protocol::origin::client::{
    dwerg_open_origin_manager_v1::DwergOpenOriginManagerV1, dwerg_open_origin_v1::DwergOpenOriginV1,
};
use dwerg_test::{Desk, Motion, budget, golden};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use crate::windows::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    ms, plain, rgba, window_at, wish,
};

const SPACE: u32 = 57;
const SIZE: (i32, i32) = (400, 260);

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

fn token(desk: &Desk, caller: &mut App, surface: &WlSurface) -> String {
    key(desk, SPACE, true);
    caller.sync();
    let token = caller.bind::<XdgActivationV1>().get_activation_token(&caller.handle, ());
    token.set_serial(caller.serial(&caller.keyboard), &caller.seat);
    token.set_surface(surface);
    token.commit();
    caller.sync();
    key(desk, SPACE, false);
    caller.last(&token, "Done").unwrap().split('"').nth(1).unwrap().to_owned()
}

fn origin(app: &mut App, surface: &WlSurface, token: &str) -> DwergOpenOriginV1 {
    let manager = app.bind::<DwergOpenOriginManagerV1>();
    let object = manager.get_origin(surface, token.to_owned(), &app.handle, ());
    object.set_rectangle(30., 50., 40., 40., 6.);
    manager.destroy();
    app.sync();
    object
}

fn scene(outputs: &[&str]) -> (Desk, App, WlSurface) {
    let desk = Desk::start(outputs);
    plain(&desk);
    let mut caller = app(&desk);
    let window = window_at(&desk, &mut caller, "Files", (0., 0.), SIZE, BLUE);
    caller.paint_with(&window.surface, SIZE, |x, y| {
        if (30..70).contains(&x) && ((50..90).contains(&y) || (150..190).contains(&y)) { GREEN } else { BLUE }
    });
    window.surface.commit();
    caller.sync();
    desk.advance(ms(500));
    (desk, caller, window.surface)
}

fn show(desk: &Desk, token: String) -> (App, Window) {
    show_at(desk, token, 100.)
}

fn show_at(desk: &Desk, token: String, x: f64) -> (App, Window) {
    let mut viewer = app(desk);
    wish(desk, "Viewer", (x, 40.));
    let window = viewer.bare_window();
    window.toplevel.set_app_id("Viewer".into());
    viewer.bind::<XdgActivationV1>().activate(token, &window.surface);
    viewer.paint(&window.surface, (260, 180), RED);
    window.surface.commit();
    viewer.sync();
    (viewer, window)
}

fn close(viewer: &mut App, window: &Window) {
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    viewer.sync();
}

#[test]
fn the_next_frame_lifts_the_icon_and_only_the_compositor_moves_it() {
    let (desk, mut caller, surface) = scene(&["400x260@120"]);
    let before = desk.capture(1);
    let mut asked = None;
    let frames = desk.latency(
        1,
        || {
            let token = token(&desk, &mut caller, &surface);
            let source = origin(&mut caller, &surface, &token);
            asked = Some((token, source));
        },
        |image| image.at(50, 93) != before.at(50, 93),
    );
    budget!("3L", "lift", frames);
    let (token, source) = asked.unwrap();
    let lifted = desk.capture(1);
    desk.advance(ms(400));
    assert!(desk.capture(1) == lifted);
    let (mut viewer, window) = show(&desk, token);
    desk.advance(ms(9));
    assert!(desk.capture(1) == lifted, "the viewer begins exactly at the icon");
    let cost = desk.cost(|| {
        golden!("preview", "open", desk.strip(1, None, &[0, 25, 60, 130, 450]));
    });
    budget!("3L", "growth", cost.missed(1, Motion::Compositor, ms(1)..ms(130)));
    budget!("3L", "commits", cost.commits());
    assert_eq!(desk.capture(1).bounds(rgba(RED)), Some([100., 40., 260., 180.]));
    source.set_rectangle(30., 150., 40., 40., 6.);
    caller.sync();
    close(&mut viewer, &window);
    let cost = desk.cost(|| {
        golden!("preview", "scrolled", desk.strip(1, None, &[0, 33, 66, 120, 500]));
    });
    budget!("3L", "return", cost.missed(1, Motion::Compositor, ms(10)..ms(130)));
    assert!(desk.capture(1) == before);
    caller.sync();
    assert!(caller.last(&source, "Done").is_some());
}

#[test]
fn space_during_growth_turns_the_same_picture_around() {
    let (desk, mut caller, surface) = scene(&["400x260@120"]);
    let token = token(&desk, &mut caller, &surface);
    let _source = origin(&mut caller, &surface, &token);
    desk.advance(ms(50));
    let (mut viewer, window) = show(&desk, token);
    desk.advance(ms(100));
    let before = desk.capture(1).bounds(rgba(RED)).unwrap();
    assert!(before[2] > 160. && before[2] < 260.);
    key(&desk, SPACE, true);
    viewer.sync();
    assert!(viewer.last(&viewer.keyboard, "Key").unwrap().contains("key: 57"));
    close(&mut viewer, &window);
    key(&desk, SPACE, false);
    desk.advance(ms(9));
    let after = desk.capture(1).bounds(rgba(RED)).unwrap();
    assert!((before[2] - after[2]).abs() < 15., "{before:?} -> {after:?}");
    golden!("preview", "turn", desk.strip(1, None, &[0, 33, 66, 120, 500]));
    assert_eq!(desk.capture(1).bounds(rgba(RED)), None);
}

#[test]
fn an_unseen_icon_and_reduced_motion_fade_without_travel() {
    for still in [true, false] {
        let (desk, mut caller, surface) = scene(&["400x260"]);
        if still {
            desk.control(&Command::Settings { toml: "motion.reduced = true\nwindows.round-corners = false".into() });
        }
        let token = token(&desk, &mut caller, &surface);
        let source = origin(&mut caller, &surface, &token);
        let (mut viewer, window) = show(&desk, token);
        desk.advance(ms(500));
        if !still {
            source.unset();
            caller.sync();
        }
        close(&mut viewer, &window);
        if !still {
            golden!("preview", "unseen", desk.strip(1, None, &[0, 25, 50]));
        } else {
            desk.advance(ms(50));
        }
        let image = desk.capture(1);
        assert_ne!(image.at(340, 200), rgba(BLUE));
        assert_eq!(image.at(340, 200), image.at(120, 60));
        desk.advance(ms(500));
        assert_eq!(desk.capture(1).at(340, 200), rgba(BLUE));
    }
}

#[test]
fn a_foreign_used_or_expired_token_lifts_nothing() {
    let (desk, mut caller, surface) = scene(&["400x260"]);
    let before = desk.capture(1);
    let token = token(&desk, &mut caller, &surface);
    let other = caller.surface();
    let foreign = origin(&mut caller, &other, &token);
    assert!(caller.last(&foreign, "Done").is_some());
    let first = origin(&mut caller, &surface, &token);
    first.set_rectangle(-50., 0., 30., 30., 0.);
    caller.sync();
    desk.frame();
    assert!(desk.capture(1) == before);
    first.set_rectangle(30., 50., 40., 40., 6.);
    let second = origin(&mut caller, &surface, &token);
    assert!(caller.last(&second, "Done").is_some());
    desk.advance(ms(1500));
    assert!(desk.capture(1) == before);
    caller.sync();
    assert!(caller.last(&first, "Done").is_some());
    desk.advance(ms(500));
    let (_viewer, _window) = show(&desk, token);
    desk.frame();
    assert_eq!(desk.capture(1).at(50, 93), before.at(50, 93));
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).bounds(rgba(RED)), Some([100., 40., 260., 180.]));
}

#[test]
fn the_icon_waits_only_a_second_and_a_half() {
    let (desk, mut caller, surface) = scene(&["400x260@120"]);
    let before = desk.capture(1);
    let token = token(&desk, &mut caller, &surface);
    let source = origin(&mut caller, &surface, &token);
    let part = Some((0, 0, 128, 128));
    desk.frame();
    let lifted = desk.capture(1);
    assert!(lifted != before);
    golden!("preview", "waiting", desk.strip(1, part, &[0, 50, 400, 1450, 1510, 2000]));
    assert!(desk.capture(1) == before);
    caller.sync();
    assert!(caller.last(&source, "Done").is_some());
    let (_viewer, _window) = show(&desk, token);
    golden!("preview", "late", desk.strip(1, None, &[0, 33, 66, 120, 500]));
    assert_eq!(desk.capture(1).bounds(rgba(RED)), Some([100., 40., 260., 180.]));
}

#[test]
fn the_viewer_can_disappear_during_the_spring_and_the_caller_can_go_first() {
    for caller_first in [true, false] {
        let (desk, mut caller, surface) = scene(&["400x260@120"]);
        let before = desk.capture(1);
        let token = token(&desk, &mut caller, &surface);
        let source = origin(&mut caller, &surface, &token);
        let (mut viewer, window) = show(&desk, token);
        desk.advance(ms(90));
        if caller_first {
            drop((source, caller, surface));
            desk.until("the folder went away", |r| r.windows.len() == 1);
            viewer.sync();
            assert!(viewer.last(&window.toplevel, "Close").is_some());
            close(&mut viewer, &window);
            desk.advance(ms(500));
            assert!(desk.report().windows.is_empty());
        } else {
            drop((window, viewer));
            desk.until("the viewer went away", |r| r.windows.len() == 1);
            desk.advance(ms(500));
            caller.sync();
            assert!(caller.last(&source, "Done").is_some());
            assert!(desk.capture(1) == before);
        }
    }
}

#[test]
fn one_window_grows_across_two_scales() {
    let (desk, mut caller, surface) = scene(&["400x260", "800x520*2"]);
    let token = token(&desk, &mut caller, &surface);
    let _source = origin(&mut caller, &surface, &token);
    let (mut viewer, window) = show_at(&desk, token, 270.);
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).bounds(rgba(RED)), Some([270., 40., 130., 180.]));
    assert_eq!(desk.capture(2).bounds(rgba(RED)), Some([0., 80., 260., 360.]));
    close(&mut viewer, &window);
    desk.advance(ms(17));
    for output in [1, 2] {
        assert!(desk.capture(output).bounds(rgba(RED)).is_some());
    }
    desk.advance(ms(500));
    for output in [1, 2] {
        assert_eq!(desk.capture(output).bounds(rgba(RED)), None);
    }
}

struct Call {
    caller: String,
    files: Vec<String>,
    index: u32,
    token: String,
}

struct Service(std::sync::mpsc::Sender<Call>);

#[zbus::interface(name = "org.dwerg.FilePreview1")]
impl Service {
    fn show(
        &self,
        files: Vec<String>,
        index: u32,
        _parent: String,
        mut options: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) {
        let caller = header.sender().unwrap().to_string();
        let token = String::try_from(options.remove("activation-token").unwrap()).unwrap();
        self.0.send(Call { caller, files, index, token }).unwrap();
    }
    fn close(&self) {}
}

#[test]
fn the_search_entry_keeps_spaces_and_the_selection_follows_the_viewer() {
    use crate::{
        notices::Bus,
        stage::{DOWN, ESCAPE, RIGHT, Scene},
    };
    use async_io::block_on;
    let bus = Bus::start();
    let (send, receive) = std::sync::mpsc::channel();
    let path = "/org/dwerg/FilePreview";
    let conn = block_on(
        zbus::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .serve_at(path, Service(send))
            .unwrap()
            .name("org.dwerg.FilePreview")
            .unwrap()
            .build(),
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    for file in ["Lake One.png", "Lake Two.png"] {
        std::fs::write(home.path().join(file), "").unwrap();
    }
    let address = format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address);
    let home_env = format!("HOME={}", home.path().display());
    let stage = Scene {
        outputs: &["1080x720@120"],
        windows: &[],
        environment: &[&address, &home_env, "XDG_DATA_DIRS=/nonexistent"],
        ..Scene::default()
    }
    .open();
    let desktop = stage.desk.capture(1);
    stage.overview(1);
    stage.desk.control(&Command::Compose { done: Some("~/Lake".into()), open: None });
    stage.rest(|_| true);
    stage.key(SPACE);
    assert!(receive.try_recv().is_err());
    stage.key(DOWN);
    let selected = stage.desk.capture(1);
    golden!("preview", "search", selected);
    let frames = stage.desk.latency(1, || stage.press(SPACE), |image| *image != selected);
    assert_eq!(frames, 1);
    let call = receive.recv_timeout(ms(5000)).unwrap();
    assert_eq!(call.index, 1);
    assert_eq!(call.files.len(), 2);
    assert!(call.files[1].ends_with("/Lake%20Two.png"));
    let (mut viewer, window) = show_at(&stage.desk, call.token, 651.);
    stage.rest(|_| true);
    stage.desk.advance(ms(450));
    golden!("preview", "viewer", stage.desk.capture(1));
    assert!(
        stage.desk.capture(1).bounds(rgba(RED)).is_some(),
        "viewer visible, windows {:?}, keyboard {:?}",
        stage.desk.report().windows,
        viewer.last(&viewer.keyboard, "Enter")
    );
    stage.press(RIGHT);
    viewer.sync();
    assert!(viewer.last(&viewer.keyboard, "Key").unwrap().contains("key: 106"));
    block_on(conn.emit_signal(Some(call.caller.as_str()), path, "org.dwerg.FilePreview1", "Moved", &0u32)).unwrap();
    stage.rest(|_| true);
    assert!(receive.try_recv().is_err());
    stage.press(ESCAPE);
    viewer.sync();
    assert!(viewer.last(&viewer.keyboard, "Key").unwrap().contains("key: 1"));
    close(&mut viewer, &window);
    block_on(conn.emit_signal(Some(call.caller.as_str()), path, "org.dwerg.FilePreview1", "Closed", &"user")).unwrap();
    stage.rest(|_| true);
    let moved = stage.desk.capture(1);
    golden!("preview", "moved", moved);
    assert!(moved != selected);
    let frames = stage.desk.latency(1, || stage.press(SPACE), |image| *image != moved);
    assert_eq!(frames, 1);
    let again = receive.recv_timeout(ms(5000)).unwrap();
    assert_eq!(again.index, 0);
    let (mut viewer, window) = show(&stage.desk, again.token);
    stage.desk.advance(ms(500));
    stage.press(crate::stage::ENTER);
    viewer.sync();
    assert!(viewer.last(&viewer.keyboard, "Key").unwrap().contains("key: 28"));
    close(&mut viewer, &window);
    stage.rest(|_| true);
    assert!(stage.desk.capture(1) == desktop);
}

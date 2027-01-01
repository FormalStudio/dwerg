//! Timing comes from flips. The game keeps focus and the keyboard shortcut belongs to the desktop.
use crate::stage::{DOWN, ESCAPE, RIGHT, Scene};
use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::Event;
use dwerg_test::{Client, Desk, Role, budget, golden};
use std::time::Duration;
use wayland_client::protocol::wl_keyboard;

fn toggle(desk: &Desk) {
    for (code, pressed) in [(125, true), (34, true), (34, false), (125, false)] {
        desk.control(&Command::Key { code, pressed });
    }
}
#[test]
fn the_game_hears_no_shortcut_and_the_graph_counts_only_new_pictures() {
    let desk = Desk::start(&["640x480@100"]);
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    let _method = popup.role.get_input_method(&shell.handle, ());
    shell.fill(&popup, 0xff303030);
    let mut game = desk.connect();
    let w = game.window("steam_app_123", (640, 480), 0xff000000);
    w.toplevel.set_fullscreen(None);
    game.acknowledge(&w);
    game.commit(&w.surface, (640, 480), 0xff001122);
    desk.advance(Duration::from_secs(31));
    game.sync();
    game.heard.keyboard.clear();
    let new_picture = |e: &Event| matches!(e, Event::GameFrames { .. });
    shell.sync();
    assert!(!shell.heard.desktop.iter().any(new_picture));
    for n in 0..=100 {
        if n == 96 {
            desk.control(&Command::Key { code: 17, pressed: true });
        }
        game.commit(&w.surface, (640, 480), 0xff000001 + n * 7919);
        desk.advance(Duration::from_millis(if n == 99 { 60 } else { 10 }));
    }
    toggle(&desk);
    desk.frame();
    shell.sync();
    let sample = shell.heard.desktop.iter().find(|e| new_picture(e)).expect("no game frames");
    let Event::GameFrames { fps, average, p99, worst, hitches, click, .. } = sample else { unreachable!() };
    assert_eq!((*fps, *average, *p99, *worst, *hitches), (95, 10500, 10000, 60000, 1), "{sample:?}");
    assert!(*click > 0 && *click <= 10000);
    shell.heard.desktop.clear();
    desk.advance(Duration::from_secs(1));
    shell.sync();
    let updates = shell.heard.desktop.iter().filter(|e| new_picture(e)).count() as u32;
    budget!("3M", "messages", updates);
    assert_eq!(updates, 10);
    toggle(&desk);
    desk.control(&Command::Key { code: 17, pressed: false });
    for _ in 1..100 {
        toggle(&desk);
        toggle(&desk);
    }
    game.sync();
    let events = &game.heard.keyboard;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, wl_keyboard::Event::Leave { .. } | wl_keyboard::Event::Key { key: 34 | 125, .. })),
        "{events:?}"
    );
    assert_eq!(events.iter().filter(|e| matches!(e, wl_keyboard::Event::Key { key: 17, .. })).count(), 2);
    shell.sync();
    shell.heard.desktop.clear();
    desk.advance(Duration::from_secs(1));
    shell.sync();
    budget!("3M", "closed", shell.heard.desktop.iter().filter(|e| new_picture(e)).count() as u32);
}

/// The last that the panel was told of the game.
fn told(shell: &dwerg_test::ScriptedClient) -> &Event {
    shell.heard.desktop.iter().rfind(|e| matches!(e, Event::GameFrames { .. })).expect("no game frames")
}

#[test]
fn a_steady_rate_has_no_hitches_whatever_the_display_has() {
    let desk = Desk::start(&["640x480@100"]);
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    shell.fill(&popup, 0xff303030);
    let mut game = desk.connect();
    let w = game.window("steam_app_123", (640, 480), 0xff000000);
    w.toplevel.set_fullscreen(None);
    game.acknowledge(&w);
    let mut pictures = |times: &[u64]| {
        for (n, ms) in (0..).zip(times) {
            game.commit(&w.surface, (640, 480), 0xff000001 + n * 7919);
            desk.advance(Duration::from_millis(*ms));
        }
    };
    // Each stays for three refreshes, and then every second one for two.
    pictures(&[30; 100]);
    pictures(&[10, 20].repeat(50));
    toggle(&desk);
    desk.frame();
    shell.sync();
    let sample = told(&shell);
    let Event::GameFrames { worst, hitches, .. } = sample else { unreachable!() };
    assert_eq!((*worst, *hitches), (30_000, 0), "{sample:?}");
}

/// What the game shows while the panel is open, of a display whose pictures tear.
fn torn(mut picture: impl FnMut(&Desk, &mut dwerg_test::ScriptedClient, &dwerg_test::RoleSurface, u32) -> u64) -> u32 {
    let desk = Desk::start(&["640x480@100"]);
    desk.control(&Command::Tears(true));
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    shell.fill(&popup, 0xff303030);
    let mut game = desk.connect();
    let w = game.window("steam_app_123", (640, 480), 0xff000000);
    w.toplevel.set_fullscreen(None);
    game.acknowledge(&w);
    toggle(&desk);
    desk.frame();
    for n in 0..100 {
        let stays = picture(&desk, &mut shell, &popup, n);
        game.commit(&w.surface, (640, 480), 0xff000001 + n * 7919);
        desk.advance(Duration::from_millis(stays));
    }
    desk.advance(Duration::from_millis(200));
    shell.sync();
    let Event::GameFrames { hitches, .. } = told(&shell) else { unreachable!() };
    *hitches
}

/// It commits for other reasons as well, and a commit without a picture holds up nothing.
#[test]
fn only_a_new_picture_of_the_panel_holds_up_a_frame_of_the_game() {
    for (is_new, hitches) in [(false, 1), (true, 0)] {
        let found = torn(|_, shell, popup, n| {
            if n == 50 && is_new {
                shell.fill(popup, 0xff405060);
            } else if n == 50 {
                popup.surface.commit();
                shell.sync();
            }
            if n == 50 { 20 } else { 10 }
        });
        assert_eq!(found, hitches, "a new picture: {is_new}");
    }
}

#[test]
fn a_game_that_tears_has_no_beat_of_the_display() {
    assert_eq!(torn(|_, _, _, n| if n % 20 == 7 { 20 } else { 10 }), 5);
}

#[test]
fn a_frame_counts_as_it_was_seen_when_the_game_goes_on_otherwise() {
    for tears_first in [true, false] {
        let found = torn(|desk, _, _, n| {
            if n % 50 == 0 {
                desk.control(&Command::Tears((n == 0) == tears_first));
            }
            if n % 10 == 7 { 20 } else { 10 }
        });
        assert_eq!(found, 5, "those that tore, which were the first ones: {tears_first}");
    }
}

/// What a game draws on one GPU can be seen on the display of another one.
#[test]
fn the_panel_names_the_gpu_that_draws_the_game() {
    let desk = Desk::start(&["640x480"]);
    let gpu = |node: u64, integrated| dwerg_comp::control::Gpu {
        node: 226 << 8 | node,
        integrated,
        codes: vec![u32::from_le_bytes(*b"AR24")],
        modifiers: vec![0],
        drawn: vec![0],
    };
    // The one that games are to draw on comes first here, as the only one that the desk really has.
    desk.control(&Command::Gpus { gpus: vec![gpu(129, false), gpu(128, true)], plane: None });
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    shell.fill(&popup, 0xff303030);
    let mut game = desk.connect();
    let w = game.window("steam_app_123", (640, 480), 0xff000000);
    w.toplevel.set_fullscreen(None);
    game.acknowledge(&w);
    game.commit(&w.surface, (640, 480), 0xff001122);
    toggle(&desk);
    desk.frame();
    shell.sync();
    let card = |shell: &dwerg_test::ScriptedClient| match told(shell) {
        Event::GameFrames { card, .. } => card.clone(),
        _ => unreachable!(),
    };
    assert_eq!(card(&shell), "", "nobody knows who has drawn into ordinary memory");
    let memory = rustix::fs::memfd_create("dwerg-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&memory, 640 * 480 * 4).unwrap();
    let buffer = game.gpu_buffer(std::os::fd::AsFd::as_fd(&memory), (640, 480), 640 * 4, *b"AR24");
    w.surface.attach(Some(&buffer), 0, 0);
    w.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    w.surface.commit();
    game.sync();
    desk.advance(Duration::from_millis(200));
    shell.sync();
    assert_eq!(card(&shell), "software0");
}

#[test]
fn profile_and_picture() {
    for scheme in ["dark", "light"] {
        let settings = format!("appearance.style = \"{scheme}\"\nmotion.reduced = true");
        let stage = Scene {
            outputs: &[if scheme == "dark" { "800x720@100+vrr+planes" } else { "800x720@100" }, "800x720@100"],
            windows: &["Mountain.exe: Mountain Trail"],
            settings: &settings,
            ..Scene::default()
        }
        .open();
        let desk = &stage.desk;
        let w = &stage.windows[0];
        w.toplevel.set_fullscreen(None);
        let mut game = stage.app.borrow_mut();
        game.acknowledge(w);
        game.scale(&w.surface, (800, 720));
        game.commit(&w.surface, (40, 32), 0xff24435a);
        desk.advance(Duration::from_secs(31));
        stage.after_a_refresh();
        for n in 0..=1500 {
            if n == 965 {
                stage.press(17);
            }
            game.commit(&w.surface, (40, 32), 0xff24435a + n % 17);
            desk.advance(Duration::from_millis(match n {
                315 => 60,
                1093 => 200,
                746 => 40,
                _ if (n / 45) % 4 == 2 => 10,
                _ => 20,
            }));
        }
        drop(game);
        let memory = || desk.report().memory.iter().map(|(_, [pictures, _])| *pictures).sum::<u64>();
        let before = memory();
        let pressed = desk.report().now;
        toggle(desk);
        stage.frame_by_frame_until("the game panel", |r| r.surfaces.iter().any(|s| s.name == "game" && s.open));
        desk.advance(Duration::from_millis(100));
        desk.settle();
        stage.app.borrow_mut().commit(&w.surface, (40, 32), 0xff24435a);
        desk.frame();
        let first = desk
            .report()
            .frames
            .into_iter()
            .find(|frame| {
                frame.output == 1 && frame.seen_at > pressed && frame.commits.iter().any(|(_, name)| name == "game")
            })
            .expect("a flip with the panel");
        budget!("3M", "open", (first.seen_at - pressed) as f64 / 1e6);
        budget!("3M", "memory", memory().saturating_sub(before) as f64);
        golden!("game_panel", scheme, desk.capture(1));
        let costs = || {
            desk.control(&Command::Reset);
            desk.advance(Duration::from_secs(1));
            let report = desk.report();
            let parent = report.commits.iter().filter(|(_, name, _)| name == "game").count() as u32;
            (parent, report.game_graph_commits, report.game_wakeups)
        };
        if scheme == "light" {
            desk.advance(Duration::from_millis(250));
            let (parent, graph, timers) = costs();
            assert_eq!(parent, 0);
            assert_eq!(timers, 10);
            assert!(graph > 0);
            budget!("3M", "updates", graph);
        }
        if scheme == "dark" {
            stage.press(RIGHT);
            desk.until("the VRR profile saved", |_| stage.settings().contains("vrr"));
            stage.press(DOWN);
        }
        stage.press(RIGHT);
        desk.until("the profile saved", |_| stage.settings().contains("always"));
        let saved = dwerg_settings::read_settings(&stage.folder().join("settings.toml"), None).0;
        assert_eq!(saved.apps["org.example.Mountain.exe"].tearing, Some(dwerg_settings::Tearing::Always));
        stage.press(DOWN);
        for _ in 0..2 {
            stage.press(RIGHT);
            desk.until("screen selection saved", |_| stage.settings().contains("HEADLESS-"));
            if stage.settings().contains("HEADLESS-2") {
                break;
            }
        }
        desk.until("the second screen saved", |_| stage.settings().contains("HEADLESS-2"));
        stage.press(ESCAPE);
        desk.until("the popup is gone", |r| !r.surfaces.iter().any(|s| s.name == "game"));
        let (parent, graph, timers) = costs();
        budget!("3M", "closed-commits", parent + graph);
        budget!("3M", "closed-wakeups", timers);
        budget!("3M", "closed-buffers", memory().saturating_sub(before) as f64);
        desk.control(&Command::Settings { toml: stage.settings() });
        let mut game = stage.app.borrow_mut();
        w.surface.attach(None, 0, 0);
        w.surface.commit();
        game.sync();
        desk.advance(Duration::from_millis(500));
        let _again = game.window("org.example.Mountain.exe", (400, 300), 0xff24435a);
        game.sync();
        drop(game);
        stage.settle();
        let places = desk.report().places;
        assert!(places.last().unwrap().1[0] >= 800., "{places:?}");
    }
}

#[test]
fn the_panel_borrows_a_locked_pointer_and_swallows_the_outside_click() {
    use crate::windows::{GREEN, app, window_at};
    use wayland_protocols::wp::{
        pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
        relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    };
    let desk = Desk::start(&["640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    let _method = popup.role.get_input_method(&shell.handle, ());
    shell.fill(&popup, 0xff303030);
    shell.sync();
    let mut game = app(&desk);
    let window = window_at(&desk, &mut game, "game.exe", (100., 100.), (200, 200), GREEN);
    let relative = game.bind::<ZwpRelativePointerManagerV1>().get_relative_pointer(&game.pointer, &game.handle, ());
    desk.control(&Command::Pointer { x: 150., y: 160. });
    let constraints: ZwpPointerConstraintsV1 = game.bind();
    let lock = constraints.lock_pointer(&window.surface, &game.pointer, None, Lifetime::Persistent, &game.handle, ());
    game.sync();
    assert!(game.told(&lock).iter().any(|e| e.starts_with("Locked")));
    game.forget();
    toggle(&desk);
    desk.frame();
    desk.control(&Command::PointerBy { x: 12., y: -3. });
    game.sync();
    assert!(game.told(&relative).is_empty());
    desk.control(&Command::Pointer { x: 630., y: 470. });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: 0x110, pressed });
    }
    desk.frame();
    desk.control(&Command::PointerBy { x: 5., y: 0. });
    game.sync();
    for _ in 1..100 {
        toggle(&desk);
        toggle(&desk);
    }
    game.sync();
    assert!(game.told(&window.xdg).iter().all(|e| !e.starts_with("Configure")));
    assert!(game.told(&window.toplevel).iter().all(|e| !e.starts_with("Configure")));
    assert!(game.told(&game.keyboard).iter().all(|e| !e.starts_with("Leave")));
    assert!(game.told(&lock).is_empty());
    assert!(game.told(&game.pointer).iter().all(|e| !e.starts_with("Button")));
    let heard = game.told(&relative);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("dx: 5.0"), "{heard:?}");
}

#[test]
fn the_game_chord_is_reserved_only_while_assigned_to_the_panel() {
    use crate::input::inhibit::{ask, follower, has_all, open, typed, wants_all};
    use dwerg_protocol::client::dwerg_desktop_v1::Answer;
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = crate::windows::app(&desk);
    let window = open(&desk, &mut app, "org.example.Game.exe");
    let inhibitor = wants_all(&mut app, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.Game.exe"));
    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));
    assert_eq!(typed(&desk, &mut app, &[125, 45]), [125, 45]);
    assert_eq!(typed(&desk, &mut app, &[125]), [125]);
    assert!(typed(&desk, &mut app, &[125, 34]).is_empty());
    desk.control(&Command::Settings { toml: "keys.game-panel = ['Ctrl+F10']".into() });
    assert_eq!(typed(&desk, &mut app, &[125, 34]), [125, 34]);
}

/// What is asked of it, and who asked for the last hold.
struct Profiles(std::sync::mpsc::Sender<String>, std::sync::Arc<std::sync::Mutex<String>>);

#[zbus::interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Profiles {
    fn hold_profile(
        &self,
        profile: &str,
        _reason: &str,
        _app: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> u32 {
        *self.1.lock().unwrap() = header.sender().unwrap().to_string();
        self.0.send(profile.to_owned()).unwrap();
        42
    }

    fn release_profile(&self, cookie: u32) {
        self.0.send(format!("release {cookie}")).unwrap();
    }
}

#[test]
fn the_power_hold_follows_the_game_even_with_the_panel_closed() {
    use async_io::block_on;
    let bus = crate::notices::Bus::start();
    let (send, receive) = std::sync::mpsc::channel();
    let holder = std::sync::Arc::<std::sync::Mutex<String>>::default();
    let profiles = zbus::connection::Builder::address(&*bus.address)
        .unwrap()
        .serve_at("/org/freedesktop/UPower/PowerProfiles", Profiles(send, holder.clone()))
        .unwrap()
        .name("org.freedesktop.UPower.PowerProfiles")
        .unwrap();
    let daemon = block_on(profiles.build()).unwrap();
    let stage = Scene {
        outputs: &["800x640"],
        windows: &["Climb.exe"],
        settings: "apps.\"org.example.Climb.exe\".power-profile = 'performance'",
        environment: &[&format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address)],
        ..Scene::default()
    }
    .open();
    let hears = |expected| {
        assert_eq!(receive.recv_timeout(Duration::from_secs(8)).unwrap(), expected);
    };
    hears("performance");
    let released = |cookie: u32| {
        block_on(daemon.emit_signal(
            None::<&str>,
            "/org/freedesktop/UPower/PowerProfiles",
            "org.freedesktop.UPower.PowerProfiles",
            "ProfileReleased",
            &(cookie,),
        ))
        .unwrap();
    };
    released(41);
    // Any program can say this to the shell alone.
    let stranger = block_on(zbus::connection::Builder::address(&*bus.address).unwrap().build()).unwrap();
    let (to, name) = (holder.lock().unwrap().clone(), "org.freedesktop.UPower.PowerProfiles");
    let path = "/org/freedesktop/UPower/PowerProfiles";
    block_on(stranger.emit_signal(Some(&*to), path, name, "ProfileReleased", &(42_u32,))).unwrap();
    stage.settle();
    let other = stage.app.borrow_mut().window("org.example.Other", (200, 200), 0xff000000);
    stage.settle();
    hears("release 42");
    other.toplevel.set_minimized();
    stage.app.borrow_mut().sync();
    stage.settle();
    hears("performance");
    released(42);
    stage.settle();
    let another = stage.app.borrow_mut().window("org.example.Other", (200, 200), 0xff000000);
    stage.settle();
    another.toplevel.set_minimized();
    stage.app.borrow_mut().sync();
    stage.settle();
    assert_eq!(receive.recv_timeout(Duration::from_millis(300)), Err(std::sync::mpsc::RecvTimeoutError::Timeout));
    stage.windows[0].surface.attach(None, 0, 0);
    stage.windows[0].surface.commit();
    stage.app.borrow_mut().sync();
    stage.settle();
    let again = stage.app.borrow_mut().window("org.example.Climb.exe", (200, 200), 0xff000000);
    stage.settle();
    hears("performance");
    again.surface.attach(None, 0, 0);
    again.surface.commit();
    stage.app.borrow_mut().sync();
    stage.settle();
    hears("release 42");
}

#[test]
fn the_overlay_plane_and_the_first_flip_after_close() {
    use dwerg_comp::scanout::Scanout;
    let desk = Desk::start(&["640x480@100+planes"]);
    let mut shell = desk.connect_as(Client::Shell);
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.surface(Role::Popup, "game", None, (300, 200));
    let _method = popup.role.get_input_method(&shell.handle, ());
    shell.fill(&popup, 0xff303030);
    shell.sync();
    let mut game = desk.connect();
    let w = game.window("steam_app_123", (640, 480), 0xff000000);
    w.toplevel.set_fullscreen(None);
    game.acknowledge(&w);
    game.commit(&w.surface, (640, 480), 0xff001122);
    desk.advance(Duration::from_secs(1));
    let last = || desk.report().frames.last().unwrap().scanout;
    assert_eq!(last(), Scanout::Shown);
    let mut fresh = desk.report().timings[0].1.fresh;
    for (n, expected) in [(0, Scanout::Shown), (1, Scanout::Overlay)] {
        if n == 1 {
            desk.control(&Command::Settings { toml: "apps.steam_app_123.overlay-plane = 'off'".into() });
        }
        toggle(&desk);
        game.commit(&w.surface, (640, 480), 0xff001124 + n);
        desk.advance(Duration::from_millis(10));
        assert_eq!(last(), expected);
        let after = desk.report().timings[0].1.fresh;
        budget!("3M", "missed", u32::from(after == fresh));
        let closed = desk.report().now;
        toggle(&desk);
        game.commit(&w.surface, (640, 480), 0xff002244 + n);
        desk.advance(Duration::from_millis(10));
        assert_eq!(last(), Scanout::Shown);
        let shown = desk.report();
        let restored =
            shown.frames.iter().find(|frame| frame.seen_at > closed && frame.scanout == Scanout::Shown).unwrap();
        budget!("3M", "scanout", (restored.seen_at - closed).div_ceil(shown.outputs[0].period) as u32);
        fresh = shown.timings[0].1.fresh;
    }
}

#[test]
fn the_keyboard_can_open_what_waited_during_the_game() {
    use crate::{
        notices::{Bus, send},
        stage::{ENTER, UP},
    };
    let bus = Bus::start();
    let stage = Scene {
        outputs: &["960x720"],
        windows: &["Climb.exe"],
        environment: &[&format!("STAGE_SESSION_BUS={}", bus.address)],
        ..Scene::default()
    }
    .open();
    let desk = &stage.desk;
    let app = bus.app();
    let w = &stage.windows[0];
    w.toplevel.set_fullscreen(None);
    stage.app.borrow_mut().acknowledge(w);
    stage.app.borrow_mut().commit(&w.surface, (960, 720), 0xff002244);
    stage.settle();
    for title in ["First", "Second", "Third", "Fourth"] {
        send(&app, "Mail", title, "", &[], Default::default());
    }
    stage.settle();
    toggle(desk);
    desk.until("the game panel", |r| r.surfaces.iter().any(|s| s.name == "game" && s.open));
    for key in [UP, UP, ENTER] {
        stage.press(key);
    }
    desk.until("the waiting notifications", |r| r.surfaces.iter().any(|s| s.name == "calendar" && s.open));
}

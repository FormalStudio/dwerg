//! Devices of the kernel's, through libinput: `dev/vm/desk input::devices`. They need a machine whose devices are the test's own,
//! and are left out where `DWERG_DEVICE` does not say that there is one.

use std::time::Duration;

use wayland_protocols::wp::{
    pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
    relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
};

use super::{
    pen::{tablets, told, tool},
    uinput::{ABS, Device, FINE, KEY, PEN, PRESSURE, REL, STEP, STYLUS, TOUCH},
    *,
};
use crate::windows::{
    GREEN, app,
    client::{App, Made},
    window_at,
};

const PAD: &str = "Dwerg Test Touchpad";
const NO_GESTURES: &str = "gestures.three-vertical = \"none\"\ngestures.three-horizontal = \"none\"\n";

fn has_devices() -> bool {
    std::env::var_os("DWERG_DEVICE").is_some()
}

/// Asks until something is so.
fn until<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let begin = std::time::Instant::now();
    loop {
        if let Some(there) = ask() {
            return there;
        }
        assert!(begin.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(ms(20));
    }
}

/// udev and libinput know of a device when its first motion or key arrives.
fn listen(desk: &Desk, devices: usize) {
    until("the devices", || {
        let text = std::fs::read_dir("/run/udev/data").ok()?.flatten().filter(|file| {
            std::fs::read_to_string(file.path()).is_ok_and(|text| text.contains("ID_INPUT="))
                && file.file_name().to_string_lossy().starts_with("c13:")
        });
        (text.count() >= devices).then_some(())
    });
    desk.control(&Command::Devices);
}

fn numbers(events: &[&str], names: [&str; 2]) -> Vec<(f64, f64)> {
    let of = |event: &str, name: &str| -> f64 {
        let after = event.split(&format!(" {name}: ")).nth(1).unwrap();
        after.split([',', ' ', '}']).next().unwrap().parse().unwrap()
    };
    events.iter().map(|event| (of(event, names[0]), of(event, names[1]))).collect()
}

/// Three fingers go 30 mm to the right, and are lifted.
fn swipe(pad: &mut Device) {
    pad.begin();
    pad.fingers(3, (15., 30.), (30., 0.), 40);
    pad.lift(3);
}

#[test]
fn a_swipe_is_the_same_each_time_and_at_each_speed_of_a_flat_pointer() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::touchpad(PAD);
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    desk.control(&Command::Pointer { x: 300., y: 200. });
    let gestures = app.bind::<ZwpPointerGesturesV1>().get_swipe_gesture(&app.pointer, &app.handle, ());
    settings(&desk, NO_GESTURES);
    app.sync();
    listen(&desk, 1);
    let mut run = |toml: &str| {
        settings(&desk, &format!("{NO_GESTURES}{toml}"));
        app.forget();
        swipe(&mut pad);
        until("the swipe", || {
            app.sync();
            app.told(&gestures).iter().any(|event| event.starts_with("End")).then_some(())
        });
        let events = app.told(&gestures);
        let updates: Vec<_> = events.into_iter().filter(|event| event.starts_with("Update")).collect();
        numbers(&updates, ["dx", "dy"])
    };
    let way = |swipe: &[(f64, f64)]| swipe.iter().map(|by| by.0).sum::<f64>();
    let flat = |speed: f64| format!("touchpad.acceleration = \"flat\"\ntouchpad.speed = {speed}");
    let first = run("");
    assert!(first.len() > 20 && way(&first) > 100., "{first:?}");
    assert_eq!(run(""), first);
    let still = run(&flat(0.));
    let near = |swipe: &[(f64, f64)]| {
        swipe.len() == still.len() && swipe.iter().zip(&still).all(|(a, b)| (a.0 - b.0).abs() < 0.02)
    };
    for speed in [-0.6, 0.5, 1.] {
        let other = run(&flat(speed));
        assert!(near(&other), "{} for {speed}, not {}", way(&other), way(&still));
    }
}

#[test]
fn three_fingers_drag_with_the_button_when_the_settings_say_so() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::touchpad(PAD);
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    let gestures = app.bind::<ZwpPointerGesturesV1>().get_swipe_gesture(&app.pointer, &app.handle, ());
    listen(&desk, 1);
    // Upwards, which opens the overview when three fingers do not drag. libinput takes the fast one for a swipe.
    let mut run = |app: &mut App, toml: &str, steps: u32| {
        settings(&desk, toml);
        desk.control(&Command::Pointer { x: 200., y: 400. });
        app.sync();
        app.forget();
        pad.begin();
        pad.fingers(3, (15., 50.), (0., -30.), steps);
        pad.lift(3);
        until("the fingers are done", || {
            app.sync();
            let up = app.told(&app.pointer).iter().any(|event| event.contains("(Released)"));
            let ended =
                app.told(&gestures).iter().any(|event| event.starts_with("End") && event.contains("cancelled: 0"));
            (up || ended).then_some(up)
        })
    };
    let drags = "touchpad.three-finger-drag = true";
    assert!(run(&mut app, drags, 150), "slowly it is a drag");
    let events = app.told(&app.pointer);
    let of = |kind: &str| events.iter().position(|event| event.starts_with("Button") && event.contains(kind)).unwrap();
    let (down, up) = (of("(Pressed)"), of("(Released)"));
    assert!(events[down].contains("button: 272"), "{}", events[down]);
    let moves = events[down..up].iter().filter(|event| event.starts_with("Motion")).count();
    assert!(moves > 20, "{events:?}");
    let at = desk.report().pointer;
    assert!(at.1 < 350., "{at:?}");
    assert!(!run(&mut app, drags, 20), "fast it is the app's, and not the overview's");
    assert!(!run(&mut app, NO_GESTURES, 150), "and always when they do not drag");
}

#[test]
fn the_overview_follows_a_swipe_to_the_same_place_each_time() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::touchpad(PAD);
    let desk = Desk::start(&["640x480"]);
    listen(&desk, 1);
    let rest = desk.capture(1);
    let mut run = |toml: &str| {
        settings(&desk, toml);
        pad.begin();
        pad.fingers(3, (15., 45.), (0., -20.), 40);
        // The picture on the way, once the last event has come through.
        let mut last = rest.clone();
        let there = until("the overview", || {
            std::thread::sleep(ms(300));
            desk.frame();
            let now = desk.capture(1);
            let stays = now == last && now != rest;
            last = now;
            stays.then(|| last.clone())
        });
        pad.lift(3);
        std::thread::sleep(ms(300));
        close_overview(&desk);
        there
    };
    let first = run("");
    assert!(run("") == first, "the second time");
    let flat = |speed: f64| format!("touchpad.acceleration = \"flat\"\ntouchpad.speed = {speed}");
    let still = run(&flat(0.));
    assert!(run(&flat(0.8)) == still, "at another speed");
}

#[test]
fn two_fingers_scroll_as_far_at_each_speed_of_a_flat_pointer_and_one_pad_has_its_own_speed() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::touchpad(PAD);
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    desk.control(&Command::Pointer { x: 300., y: 200. });
    listen(&desk, 1);
    let mut run = |toml: &str| {
        settings(&desk, toml);
        app.forget();
        pad.begin();
        pad.fingers(2, (30., 15.), (0., 25.), 40);
        pad.lift(2);
        until("the end", || {
            app.sync();
            app.told(&app.pointer).iter().any(|event| event.starts_with("AxisStop")).then_some(())
        });
        let axis = app.told(&app.pointer).into_iter().filter(|event| event.starts_with("Axis {"));
        axis.map(|event| event.split(" value: ").nth(1).unwrap().trim_end_matches(" }").parse::<f64>().unwrap()).sum()
    };
    let flat = |speed: f64| format!("touchpad.acceleration = \"flat\"\ntouchpad.speed = {speed}");
    let still: f64 = run(&flat(0.));
    assert!(still.abs() > 50., "{still}");
    assert!(still < 0., "the content goes with the fingers");
    for speed in [-0.6, 1.] {
        let other = run(&flat(speed));
        assert!((other - still).abs() < still.abs() / 100., "{other} at {speed}, not {still}");
    }
    let own = format!("{}\n[[input.device]]\nname = \"{PAD}\"\nscroll-speed = 0.5\nnatural-scroll = false", flat(0.));
    let other = run(&own);
    assert!((other + still / 2.).abs() < still.abs() / 100., "{other}, not half of {still} the other way");
}

#[test]
fn a_mouse_moves_the_pointer_and_scrolls_and_is_flat_when_it_should_be() {
    if !has_devices() {
        return;
    }
    let mut mouse = Device::mouse("Dwerg Test Mouse");
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    let relative = app.bind::<ZwpRelativePointerManagerV1>().get_relative_pointer(&app.pointer, &app.handle, ());
    settings(&desk, "mouse.acceleration = \"flat\"\nmouse.scroll-speed = 2");
    listen(&desk, 1);
    desk.control(&Command::Pointer { x: 100., y: 100. });
    app.sync();
    app.forget();
    mouse.begin();
    for _ in 0..10 {
        mouse.say(&[(REL, 0, 9), (REL, 1, 4)], STEP);
    }
    mouse.say(&[(KEY, 0x110, 1)], STEP);
    mouse.say(&[(KEY, 0x110, 0)], STEP);
    mouse.say(&[(REL, 8, -1), (REL, 11, -120)], STEP);
    until("the wheel", || {
        app.sync();
        app.told(&app.pointer).iter().any(|event| event.starts_with("Axis {")).then_some(())
    });
    assert_eq!(desk.report().pointer, (190., 140.));
    assert_eq!(numbers(&app.told(&relative), ["dx_unaccel", "dy_unaccel"]), [(9., 4.); 10]);
    let events = app.told(&app.pointer);
    assert_eq!(events.iter().filter(|event| event.starts_with("Button")).count(), 2);
    assert!(events.iter().any(|event| event.starts_with("Axis {") && event.contains("value: 20.0")), "{events:?}");
}

#[test]
fn a_finger_on_a_screen_is_where_it_is_put_down() {
    if !has_devices() {
        return;
    }
    let mut screen = Device::screen("Dwerg Test Screen");
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    listen(&desk, 1);
    app.sync();
    app.forget();
    screen.begin();
    screen.fingers(1, (25., 30.), (50., 0.), 5);
    screen.lift(1);
    until("the finger is up", || {
        app.sync();
        app.told(&app.touch).iter().any(|event| event.starts_with("Up")).then_some(())
    });
    let events = app.told(&app.touch);
    let of = |kind: &str| events.iter().copied().filter(|event| event.starts_with(kind)).collect::<Vec<_>>();
    // libinput counts a coordinate as the middle of what the hardware tells apart.
    let near = |(x, y): (f64, f64), at: (f64, f64)| (x - at.0).abs() < 0.2 && (y - at.1).abs() < 0.2;
    assert!(near(numbers(&of("Down"), ["x", "y"])[0], (160., 240.)), "{events:?}");
    let moves = numbers(&of("Motion"), ["x", "y"]);
    assert!(moves.len() == 5 && near(moves[4], (480., 240.)), "{events:?}");
}

#[test]
fn a_pen_is_where_its_tablet_says_and_presses_as_hard() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::tablet("Dwerg Test Tablet");
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let seat = tablets(&mut app);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    listen(&desk, 1);
    let at = |x: i32, y: i32, hard: i32| [(ABS, 0, x * FINE), (ABS, 1, y * FINE), (ABS, PRESSURE, hard)];
    pad.begin();
    pad.say(&[&at(25, 30, 0)[..], &[(KEY, PEN, 1)]].concat(), STEP);
    pad.say(&[&at(25, 30, 500)[..], &[(KEY, TOUCH, 1)]].concat(), STEP);
    (26..=75).for_each(|x| pad.say(&at(x, 30, 1000), STEP));
    pad.say(&[(KEY, STYLUS, 1)], STEP);
    pad.say(&[(KEY, STYLUS, 0)], STEP);
    pad.say(&[&at(75, 30, 0)[..], &[(KEY, TOUCH, 0)]].concat(), STEP);
    pad.say(&[(KEY, PEN, 0)], STEP);
    let tool = until("the pen", || {
        app.sync();
        (!app.made(&seat).iter().all(|made| matches!(made, Made::Tablet(_)))).then(|| tool(&mut app, &seat))
    });
    until("the pen is away", || {
        app.sync();
        app.last(&tool, "ProximityOut").map(|_| ())
    });
    let events: Vec<String> = app.told(&tool).into_iter().map(str::to_owned).collect();
    let events: Vec<&str> = events.iter().map(String::as_str).collect();
    let names = told(&mut app, &tool);
    let moves =
        numbers(&events.iter().copied().filter(|event| event.starts_with("Motion")).collect::<Vec<_>>(), ["x", "y"]);
    // libinput takes the middle of the last few places.
    let near = |(x, y): (f64, f64), at: (f64, f64)| (x - at.0).abs() < 1. && (y - at.1).abs() < 1.;
    assert!(near(moves[0], (160., 240.)) && near(*moves.last().unwrap(), (480., 240.)), "{names:?}");
    let count = |what: &str| names.iter().filter(|name| *name == what).count();
    assert_eq!(["Down", "Button 331 down", "Button 331 up", "Up"].map(count), [1; 4], "{names:?}");
    let hardest = names.iter().filter_map(|name| name.strip_prefix("Pressure ")?.parse::<u32>().ok()).max();
    assert!(hardest.is_some_and(|hard| hard > 60_000), "{names:?}");
}

#[test]
fn a_pen_that_is_lifted_while_there_is_no_display_is_up() {
    if !has_devices() {
        return;
    }
    let mut pad = Device::pen_display("Dwerg Test Pen Display");
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    listen(&desk, 1);
    let at = |hard: i32| [(ABS, 0, 50 * FINE), (ABS, 1, 30 * FINE), (ABS, PRESSURE, hard)];
    let buttons = |app: &mut App, count: usize| {
        until("the pen", || {
            app.sync();
            let told = app.told(&app.pointer).into_iter().filter(|event| event.starts_with("Button"));
            let down: Vec<_> = told.map(|event| event.contains("Pressed")).collect();
            (down.len() >= count).then_some(down)
        })
    };
    pad.begin();
    pad.say(&[&at(0)[..], &[(KEY, PEN, 1)]].concat(), STEP);
    pad.say(&[&at(500)[..], &[(KEY, TOUCH, 1)]].concat(), STEP);
    assert_eq!(buttons(&mut app, 1), [true]);
    desk.control(&Command::Disconnect { output: 1 });
    pad.begin();
    pad.say(&[&at(0)[..], &[(KEY, TOUCH, 0)]].concat(), STEP);
    assert_eq!(buttons(&mut app, 2), [true, false]);
}

#[test]
fn a_keyboard_that_is_pulled_out_lets_go_of_its_keys() {
    if !has_devices() {
        return;
    }
    let mut keyboard = Device::keyboard("Dwerg Test Keyboard");
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
    listen(&desk, 1);
    let heard = |app: &mut App, count: usize| {
        until("the keys", || {
            app.sync();
            let keys = app.told(&app.keyboard).into_iter().filter(|event| event.starts_with("Key {"));
            let keys: Vec<_> = keys.map(|event| (event.contains("key: 30"), event.contains("Pressed"))).collect();
            (keys.len() >= count).then_some(keys)
        })
    };
    app.forget();
    keyboard.begin();
    keyboard.say(&[(KEY, A as u16, 1)], STEP);
    assert_eq!(heard(&mut app, 1), [(true, true)]);
    drop(keyboard);
    assert_eq!(heard(&mut app, 2), [(true, true), (true, false)]);
}

#[test]
fn num_lock_is_as_the_settings_say_or_as_it_was_the_last_time() {
    if !has_devices() {
        return;
    }
    const NUM_LOCK: u16 = 69;
    let mut keyboard = Device::keyboard("Dwerg Test Keyboard");
    let start = |num_lock: &str| {
        let desk = Desk::start(&["640x480"]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "app", (0., 0.), (640, 480), GREEN);
        settings(&desk, &format!("keyboard.num-lock = \"{num_lock}\""));
        listen(&desk, 1);
        (desk, app)
    };
    let is_on = |app: &mut App| {
        app.sync();
        !app.last(&app.keyboard, "Modifiers").unwrap().contains("mods_locked: 0,")
    };
    let (desk, mut app) = start("on");
    assert!(is_on(&mut app));
    drop((app, desk));
    let (desk, mut app) = start("off");
    assert!(!is_on(&mut app));
    drop((app, desk));
    // Nobody has ever pressed it.
    let (desk, mut app) = start("remember");
    assert!(!is_on(&mut app));
    keyboard.begin();
    keyboard.say(&[(KEY, NUM_LOCK, 1)], STEP);
    keyboard.say(&[(KEY, NUM_LOCK, 0)], STEP);
    until("Num Lock", || is_on(&mut app).then_some(()));
    drop((app, desk));
    let (_desk, mut app) = start("remember");
    assert!(is_on(&mut app));
}

//! The icons of old programs, which dock a window in the tray of X11.

use std::{collections::HashMap, time::Duration};

use async_io::block_on;
use dwerg_test::{Desk, Report};
use futures_lite::StreamExt;
use rustix::process::Signal;
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xinput::{self, ConnectionExt as _, XIEventMask},
        xproto::{
            AtomEnum, ButtonPressEvent, ChangeWindowAttributesAux, ClientMessageEvent, ColormapAlloc,
            ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, GrabMode, Rectangle,
            WindowClass,
        },
    },
};
use zbus::{
    Connection, MatchRule, MessageStream,
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use crate::{
    notices::Bus,
    panel::tray::{RED, discs},
    stage::{ESCAPE, LEFT, MIDDLE, RIGHT_BUTTON, Scene, Stage},
    windows::{self, BLUE, rgba},
    x11::{
        client::{X11App, x11_app, x11_app_of_nobody},
        faults::{signal, xwayland},
        stall::Drawn,
    },
};

const GREEN: u32 = 0xff33_d17a;
const DARK: &str = "appearance.style = \"dark\"\nappearance.wallpaper = \"#203040\"\n";
const BAR: i16 = 32;
const MENU: [f64; 2] = [120., 200.];
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const NOTICES: &str = "org.freedesktop.Notifications";

/// How a program has its icon drawn.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// In a window with an alpha channel.
    Alpha,
    /// In one that shows what is behind it, as Wine, GTK 2 and Qt 4 without such a visual do.
    Through,
}

struct Bar {
    stage: Stage,
    bus: Bus,
}

fn open(settings: &str) -> Bar {
    on(settings, "1280x720")
}

fn on(settings: &str, output: &str) -> Bar {
    let bus = Bus::start();
    let session = [
        format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address),
        format!("STAGE_SESSION_BUS={}", bus.address),
        "STAGE_BANNER=60000".into(),
    ];
    let environment = session.each_ref().map(|is| &**is);
    let machine = &["tray=goes"];
    let stage = Scene { outputs: &[output], settings, environment: &environment, machine, ..Scene::default() }.open();
    Bar { stage, bus }
}

impl Bar {
    /// Where the icon is in the bar, once there is one.
    fn icon(&self) -> f64 {
        self.icon_at_scale(1)
    }

    fn icon_at_scale(&self, scale: u32) -> f64 {
        let mut at = Vec::new();
        self.stage.desk.until("the bar has the icon", |_| {
            at = discs(&self.stage.bar(1, BAR as u32 * scale), scale, RED);
            !at.is_empty()
        });
        self.stage.settle();
        let at = discs(&self.stage.bar(1, BAR as u32 * scale), scale, RED);
        assert_eq!(at.len(), 1);
        at[0]
    }

    fn click(&self, x: f64, code: u32) {
        self.stage.point(x, 0.);
        self.stage.click(code);
    }

    /// Has a program open its menu at its icon, and take the pointer to hear of a press outside, as every toolkit does it.
    fn menu(&self, old: &Old) -> u32 {
        self.click(self.icon(), RIGHT_BUTTON);
        let press = old.press(&self.stage.desk);
        let menu = old.app.menu("menu", (press.root_x - 100, press.root_y, 120, 200), 0x33_d17a);
        self.place(MENU);
        let (how, none) = (GrabMode::ASYNC, x11rb::NONE);
        let hears = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
        let held = old.app.connection.grab_pointer(true, menu, hears, how, how, none, none, x11rb::CURRENT_TIME);
        assert_eq!(u8::from(held.unwrap().reply().unwrap().status), 0);
        old.app.events();
        menu
    }

    /// Where the one window of this size is, once it is there and has come to rest. The layout tells no title of a menu.
    fn place(&self, size: [f64; 2]) -> [f64; 2] {
        let of = |report: &Report| -> Vec<_> {
            let all = report.places.iter().filter(|(_, place)| place[2..] == size);
            all.map(|(_, [left, top, ..])| [*left, *top]).collect()
        };
        self.stage.desk.until("the window is there", |report| of(report).len() == 1);
        self.stage.settle();
        let there = of(&self.stage.desk.report());
        assert_eq!(there.len(), 1);
        there[0]
    }
}

struct Old {
    app: X11App,
    icon: u32,
}

fn owner(app: &X11App) -> u32 {
    let tray = app.atom("_NET_SYSTEM_TRAY_S0");
    app.connection.get_selection_owner(tray).unwrap().reply().unwrap().owner
}

fn tell(app: &X11App, window: u32, words: [u32; 5]) {
    let word = ClientMessageEvent::new(32, window, app.atom("_NET_SYSTEM_TRAY_OPCODE"), words);
    app.connection.send_event(false, owner(app), EventMask::NO_EVENT, word).unwrap();
    app.sync();
}

impl Old {
    fn dock(desk: &Desk, look: Look) -> Self {
        Self::with(desk, look, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::ENTER_WINDOW)
    }

    fn with(desk: &Desk, look: Look, hears: EventMask) -> Self {
        let app = x11_app(desk);
        desk.until("X11 has a tray", |_| owner(&app) != x11rb::NONE);
        let connection = &app.connection;
        let setup = connection.setup();
        let depth = if look == Look::Alpha { 32 } else { 24 };
        let visual = match look {
            Look::Alpha => app.property(owner(&app), "_NET_SYSTEM_TRAY_VISUAL")[0],
            Look::Through => setup.roots[0].root_visual,
        };
        let [icon, colours] = [(); 2].map(|()| connection.generate_id().unwrap());
        connection.create_colormap(ColormapAlloc::NONE, colours, app.root, visual).unwrap();
        let more = CreateWindowAux::new()
            .border_pixel(0)
            .background_pixel(0)
            .colormap(colours)
            .event_mask(hears | EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY);
        let kind = WindowClass::INPUT_OUTPUT;
        connection.create_window(depth, icon, app.root, 0, 0, 1, 1, 0, kind, visual, &more).unwrap().check().unwrap();
        app.text(icon, AtomEnum::WM_CLASS.into(), "old\0Old\0");
        app.text(icon, AtomEnum::WM_NAME.into(), "Old program");
        tell(&app, owner(&app), [0, 0, icon, 0, 0]);
        let own = |event: &Event| matches!(event, Event::ReparentNotify(told) if told.window == icon);
        desk.until("the tray takes the icon", |_| app.events().iter().any(own));
        if look == Look::Through {
            // Now it has the parent that it shows.
            let through = ChangeWindowAttributesAux::new().background_pixmap(1_u32);
            connection.change_window_attributes(icon, &through).unwrap().check().unwrap();
        }
        desk.until("the icon is seen", |_| {
            let is = connection.get_window_attributes(icon).unwrap().reply().unwrap();
            u8::from(is.map_state) == 2
        });
        let old = Self { app, icon };
        old.draw(0xffe0_1b24);
        old
    }

    fn draw(&self, color: u32) {
        let connection = &self.app.connection;
        let (gc, (.., width, height)) = (connection.generate_id().unwrap(), self.app.place(self.icon));
        assert_eq!(width, height);
        connection.clear_area(false, self.icon, 0, 0, 0, 0).unwrap();
        connection.create_gc(gc, self.icon, &CreateGCAux::new().foreground(color)).unwrap();
        let inside = Rectangle { x: 1, y: 1, width: width - 2, height: height - 2 };
        connection.poly_fill_rectangle(self.icon, gc, &[inside]).unwrap().check().unwrap();
        connection.free_gc(gc).unwrap();
        self.app.sync();
    }

    /// Closes its menu once it hears of a press outside.
    fn closes(&self, desk: &Desk, menu: u32) {
        let press = self.press(desk);
        assert_eq!((press.event, press.detail), (menu, 1));
        let inside = |at: i16, length: i16| (0..length).contains(&at);
        assert!(!(inside(press.event_x, 120) && inside(press.event_y, 200)), "it is a press in the menu");
        self.app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
        self.app.connection.destroy_window(menu).unwrap();
        self.app.sync();
        desk.until("the menu is gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    }

    /// The next press that it hears of.
    fn press(&self, desk: &Desk) -> ButtonPressEvent {
        let mut heard = None;
        desk.until("the program hears of the press", |_| {
            let press = |event| if let Event::ButtonPress(press) = event { Some(press) } else { None };
            heard = heard.or(self.app.events().into_iter().find_map(press));
            heard.is_some()
        });
        heard.unwrap()
    }
}

type Pictures = Vec<(i32, i32, Vec<u8>)>;

/// The only item on the bus: its name, title and pictures.
fn item(bus: &Connection) -> (String, String, Pictures) {
    let get = |of: &str, path: &str, interface: &str, name: &str| -> OwnedValue {
        let properties = Some("org.freedesktop.DBus.Properties");
        let said = block_on(bus.call_method(Some(of), path, properties, "Get", &(interface, name))).unwrap();
        said.body().deserialize().unwrap()
    };
    let items = get(WATCHER, "/StatusNotifierWatcher", WATCHER, "RegisteredStatusNotifierItems");
    let items = Vec::<String>::try_from(items).unwrap();
    let [item] = &items[..] else { panic!("{items:?}") };
    let (of, path) = item.split_at(item.find('/').unwrap());
    let path = OwnedObjectPath::try_from(path).unwrap();
    let of = |name: &str| get(of, &path, ITEM, name);
    let pictures = of("IconPixmap").try_into().unwrap();
    (of("Id").try_into().unwrap(), of("Title").try_into().unwrap(), pictures)
}

#[test]
fn a_window_that_a_program_docks_is_an_icon_in_the_bar() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    for look in [Look::Alpha, Look::Through] {
        let old = Old::dock(desk, look);
        bar.icon();
        let (id, title, pictures) = item(&bar.bus.app());
        assert_eq!((&*id, &*title), ("Old", "Old program"));
        let [(16, 16, bytes)] = &pictures[..] else { panic!("{pictures:?}") };
        assert_eq!((&bytes[..4], &bytes[(8 * 16 + 8) * 4..][..4]), (&[0; 4][..], &RED[..]), "it has no ground");
        assert!(desk.report().windows.iter().all(|(.., title)| title != "Old program"), "it is no window");
        // Another picture is seen without being asked for.
        old.draw(0xff35_84e4);
        desk.until("the icon is blue", |_| discs(&bar.stage.bar(1, 32), 1, [255, 0x35, 0x84, 0xe4]).len() == 1);
        drop(old);
        desk.until("the icon is gone", |_| discs(&bar.stage.bar(1, 32), 1, [255, 0x35, 0x84, 0xe4]).is_empty());
        bar.stage.settle();
    }
}

#[test]
fn a_click_reaches_the_program_and_its_menu_opens_at_the_icon() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    check_clicks(&bar, &old);
}

fn check_clicks(bar: &Bar, old: &Old) {
    let desk = &bar.stage.desk;
    let x = bar.icon();
    let click = |code, button| {
        bar.click(x, code);
        let mut heard = Vec::new();
        desk.until("the icon hears both halves of a click", |_| {
            for event in old.app.events() {
                let (down, to, detail, local, root) = match event {
                    Event::ButtonPress(e) | Event::ButtonRelease(e) => (
                        matches!(event, Event::ButtonPress(_)),
                        e.event,
                        u32::from(e.detail),
                        (e.event_x, e.event_y),
                        (e.root_x, e.root_y),
                    ),
                    Event::XinputButtonPress(ref e) | Event::XinputButtonRelease(ref e) => {
                        let pixel = |v: i32| (v >> 16) as i16;
                        (
                            matches!(event, Event::XinputButtonPress(_)),
                            e.event,
                            e.detail,
                            (pixel(e.event_x), pixel(e.event_y)),
                            (pixel(e.root_x), pixel(e.root_y)),
                        )
                    }
                    _ => continue,
                };
                assert_eq!((to, detail, local), (old.icon, button, (8, 8)));
                heard.push((down, root));
            }
            heard.len() >= 2
        });
        let point = heard[0].1;
        assert_eq!(heard, [(true, point), (false, point)]);
        assert!((f64::from(point.0) - x).abs() <= 1., "{} is not at {x}", point.0);
        let pointer = old.app.connection.query_pointer(old.app.root).unwrap().reply().unwrap();
        assert_eq!((pointer.root_x, pointer.root_y), point);
        let (left, top, width, height) = old.app.place(old.icon);
        assert_eq!((width, height), (16, 16));
        assert_eq!((left + 8, top + 8), point);
        assert_eq!(top + 16, BAR);
        point
    };
    for (code, button) in [(LEFT, 1), (MIDDLE, 2), (RIGHT_BUTTON, 3)] {
        click(code, button);
    }
    for at_edge in [false, true] {
        let (x, y) = click(RIGHT_BUTTON, 3);
        let y = if at_edge { old.app.place(old.icon).1 + 16 } else { y };
        let menu = old.app.menu("menu", (x - 100, y, 120, 200), 0x33_d17a);
        assert_eq!(bar.place(MENU), [f64::from(x - 100), f64::from(BAR)]);
        assert_eq!(old.app.place(menu), (x - 100, BAR, 120, 200));
        old.app.connection.destroy_window(menu).unwrap();
        old.app.sync();
        desk.until("the menu is gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    }
    click(RIGHT_BUTTON, 3);
    let menu = old.app.menu("astray", (0, 300, 120, 200), 0x33_d17a);
    let [left, top] = bar.place(MENU);
    assert_eq!(top, f64::from(BAR));
    assert!(left <= x + 1. && x <= left + MENU[0], "{left} is not at {x}");
    assert_eq!(old.app.place(menu), (left as i16, top as i16, 120, 200));
    // Another menu, without a click before, is where it wants to be.
    old.app.menu("other", (10, 300, 50, 50), 0x33_d17a);
    assert_eq!(bar.place([50., 50.]), [10., 300.]);
}

#[test]
fn a_press_beside_x11_closes_the_menu_of_an_icon() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    let menu = bar.menu(&old);
    bar.stage.point(300., 500.);
    bar.stage.click(LEFT);
    old.closes(desk, menu);
}

#[test]
fn escape_closes_the_menu_of_an_icon_whose_program_has_no_keyboard() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    let escapes = |app: &X11App| {
        bar.stage.key(ESCAPE);
        let pressed = |event: Event| if let Event::KeyPress(key) = event { Some(key.detail) } else { None };
        app.events().into_iter().filter_map(pressed).collect::<Vec<_>>()
    };
    // The keyboard is with an app of Wayland, and then with another one of X11.
    let menu = bar.menu(&old);
    bar.stage.key(ESCAPE);
    old.closes(desk, menu);
    let other = x11_app(desk);
    other.show(other.window("other", (0, 0, 100, 100), 0x33_d17a));
    bar.place([100., 100.]);
    let code = ESCAPE as u8 + 8;
    assert_eq!(escapes(&other), [code], "without a menu it is the app's");
    let menu = bar.menu(&old);
    assert_eq!(escapes(&other), [0; 0], "it is for the menu alone");
    old.closes(desk, menu);
    // A program that has the keyboard closes the innermost of its menus by itself.
    old.app.show(old.app.window("own", (0, 0, 90, 90), 0x33_d17a));
    bar.place([90., 90.]);
    bar.menu(&old);
    assert_eq!(escapes(&old.app), [code]);
}

#[test]
fn a_menu_is_told_to_close_without_a_wait_for_xwayland() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    let mut drawn = Drawn::open(desk);
    let server = xwayland(desk).unwrap();
    let press = || {
        bar.stage.point(300., 600.);
        bar.stage.click(LEFT);
    };
    let ways: [&dyn Fn(); 2] = [&|| bar.stage.key(ESCAPE), &press];
    for closes in ways {
        let menu = bar.menu(&old);
        signal(server, Signal::STOP);
        drawn.goes_on(desk, server, "a menu closes", closes);
        signal(server, Signal::CONT);
        old.closes(desk, menu);
    }
}

/// The desktop hears of an icon before it hears of the tray and its frame, and the icon has its mark by then.
#[test]
fn an_icon_is_for_the_bar_when_its_mark_is_known_before_the_tray() {
    let desk = Desk::start(&["800x600"]);
    let (app, tray) = (x11_app(&desk), x11_app(&desk));
    let name = app.atom("_NET_STARTUP_ID");
    desk.settle();
    signal(desk.pid(), Signal::STOP);
    let icon = app.bare("icon", (20, 20, 16, 16), BLUE);
    app.sync();
    let [owner, frame] = ["tray", "frame"].map(|title| tray.bare(title, (0, 0, 1, 1), BLUE));
    let mark = format!("_DWERG_TRAY_ICON {frame}");
    tray.text(icon, name, &mark);
    tray.text(frame, name, &mark);
    tray.text(owner, name, "_DWERG_TRAY");
    tray.sync();
    signal(desk.pid(), Signal::CONT);
    desk.settle();
    // One that opens after it is seen, so the icon would be as well.
    let plain = app.menu("plain", (60, 20, 16, 16), GREEN);
    app.show(icon);
    let last = app.menu("last", (100, 20, 16, 16), windows::RED);
    for (window, color, left) in [(plain, GREEN, 60.), (last, windows::RED, 100.)] {
        desk.until(&window.to_string(), |_| desk.capture(1).bounds(rgba(color)) == Some([left, 20., 16., 16.]));
    }
    desk.settle();
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), None, "it is for the bar");
}

#[test]
fn a_window_with_an_icon_is_known_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let icon = app.bare("icon", (20, 20, 16, 16), BLUE);
    app.sync();
    let tray = x11_app(&desk);
    let [owner, frame] = ["tray", "frame"].map(|title| tray.bare(title, (0, 0, 1, 1), BLUE));
    let (name, mark) = (app.atom("_NET_STARTUP_ID"), format!("_DWERG_TRAY_ICON {frame}"));
    tray.text(owner, name, "_DWERG_TRAY");
    tray.text(frame, name, &mark);
    tray.text(icon, name, &mark);
    tray.sync();
    let mut drawn = Drawn::open(&desk);
    desk.settle();
    let server = xwayland(&desk).unwrap();
    // The desktop hears that the window has opened when Xwayland gives no answers any more.
    signal(desk.pid(), Signal::STOP);
    app.show(icon);
    desk.settle();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "an icon opens", || signal(desk.pid(), Signal::CONT));
    signal(server, Signal::CONT);
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), None, "it is for the bar");
    // The same window is seen without the mark, and with one that the tray has no frame for.
    for mark in [String::new(), "_DWERG_TRAY_ICON".into(), format!("_DWERG_TRAY_ICON {icon}")] {
        app.connection.unmap_window(icon).unwrap();
        app.sync();
        desk.until("it is gone", |_| desk.capture(1).bounds(rgba(BLUE)).is_none());
        app.text(icon, name, &mark);
        app.show(icon);
        desk.until(&mark, |_| desk.capture(1).bounds(rgba(BLUE)) == Some([20., 20., 16., 16.]));
    }
}

#[test]
fn a_window_with_the_number_of_an_icon_that_has_gone_is_left_alone() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let app = x11_app(desk);
    desk.until("X11 has a tray", |_| owner(&app) != x11rb::NONE);
    let window = app.bare("icon", (0, 0, 16, 16), 0x33_d17a);
    let (tray, opcode) = (owner(&app), app.atom("_NET_SYSTEM_TRAY_OPCODE"));
    // All of it goes out at once, so the tray hears of nothing before it is done.
    let word = ClientMessageEvent::new(32, tray, opcode, [0, 0, window, 0, 0]);
    app.connection.send_event(false, tray, EventMask::NO_EVENT, word).unwrap();
    app.replace(window, "next", (0, 0, 100, 100), 0x33_d17a);
    app.decorated(window, false);
    // By then it has done with the first one.
    let _old = Old::dock(desk, Look::Alpha);
    app.show(window);
    bar.place([100., 100.]);
    bar.icon();
    assert_eq!(app.property_text(window, "_NET_STARTUP_ID"), "");
}

#[test]
fn a_click_on_an_icon_is_for_its_own_program_alone() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    let x = bar.icon();
    let other = x11_app_of_nobody(desk);
    // None of them takes the keyboard from the app of Wayland.
    let silent = |app: &X11App, size: u16| {
        let window = app.window("silent", (0, 0, size, size), 0x33_d17a);
        app.numbers(window, app.atom("_NET_WM_USER_TIME"), AtomEnum::CARDINAL, &[0]);
        app.show(window);
        bar.place([size.into(); 2]);
        window
    };
    let (its, others) = (silent(&old.app, 90), silent(&other, 80));
    let active = || other.property(other.root, "_NET_ACTIVE_WINDOW");
    bar.click(x, LEFT);
    old.press(desk);
    other.ask(others, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    bar.stage.settle();
    assert_ne!(active(), [others], "it is no app that was clicked on");
    other.menu("other", (10, 300, 50, 50), 0x33_d17a);
    assert_eq!(bar.place([50., 50.]), [10., 300.]);
    bar.click(x, LEFT);
    old.press(desk);
    old.app.ask(its, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    desk.until("its own window has the keyboard", |_| active() == [its]);
    old.app.menu("later", (10, 400, 60, 60), 0x33_d17a);
    assert_eq!(bar.place([60., 60.]), [10., 400.], "the click was for the window");
}

#[test]
fn an_icon_that_its_program_takes_back_is_a_window() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    bar.icon();
    let (connection, icon) = (&old.app.connection, old.icon);
    old.app.decorated(icon, false);
    connection.reparent_window(icon, old.app.root, 300, 300).unwrap();
    old.app.configure(icon, &ConfigureWindowAux::new().width(100).height(100));
    old.app.show(icon);
    bar.place([100., 100.]);
    assert_eq!(old.app.property_text(icon, "_NET_STARTUP_ID"), "");
    desk.until("the bar has no icon", |_| discs(&bar.stage.bar(1, 32), 1, RED).is_empty());
}

#[test]
fn the_tray_waits_for_the_end_of_another_one() {
    let bar = open(&format!("{DARK}bar.tray = \"off\"\n"));
    let desk = &bar.stage.desk;
    let app = x11_app(desk);
    let (its, tray) = (app.bare("tray", (0, 0, 1, 1), BLUE), app.atom("_NET_SYSTEM_TRAY_S0"));
    app.connection.set_selection_owner(its, tray, x11rb::CURRENT_TIME).unwrap();
    app.sync();
    bar.stage.follow(DARK);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(owner(&app), its);
    app.connection.destroy_window(its).unwrap();
    app.sync();
    let _old = Old::dock(desk, Look::Alpha);
    bar.icon();
}

#[test]
fn a_program_that_hears_of_buttons_through_xinput_gets_the_click() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::with(desk, Look::Alpha, EventMask::NO_EVENT);
    let connection = &old.app.connection;
    connection.xinput_xi_query_version(2, 2).unwrap().reply().unwrap();
    let mask = vec![XIEventMask::BUTTON_PRESS | XIEventMask::BUTTON_RELEASE];
    let all = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask };
    connection.xinput_xi_select_events(old.icon, &[all]).unwrap().check().unwrap();
    bar.click(bar.icon(), RIGHT_BUTTON);
    let mut heard = Vec::new();
    desk.until("the program hears of the click", |_| {
        heard.extend(old.app.events().into_iter().filter_map(|event| match event {
            Event::XinputButtonPress(press) => Some((true, press.detail)),
            Event::XinputButtonRelease(press) => Some((false, press.detail)),
            _ => None,
        }));
        heard.len() >= 2
    });
    assert_eq!(heard, [(true, 3), (false, 3)]);
}

#[test]
fn a_balloon_is_a_notification() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    bar.icon();
    let spy = bar.bus.app();
    let rule = MatchRule::builder().msg_type(Type::MethodCall).interface(NOTICES).unwrap().build();
    let rules = (vec![rule.to_string()], 0_u32);
    let mut said = MessageStream::from(&spy);
    let (name, path) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
    block_on(spy.call_method(Some(name), path, Some("org.freedesktop.DBus.Monitoring"), "BecomeMonitor", &rules))
        .unwrap();
    let mut next = |member: &str| loop {
        let message = block_on(said.next()).unwrap().unwrap();
        if message.header().member().is_some_and(|is| is == member) {
            return message;
        }
    };
    let text = "Backup is done\n3 files < 1 MB & none failed";
    tell(&old.app, old.icon, [0, 1, 5000, text.len() as u32, 7]);
    for piece in text.as_bytes().chunks(20) {
        let mut bytes = [0; 20];
        bytes[..piece.len()].copy_from_slice(piece);
        let word = ClientMessageEvent::new(8, old.icon, old.app.atom("_NET_SYSTEM_TRAY_MESSAGE_DATA"), bytes);
        old.app.connection.send_event(false, owner(&old.app), EventMask::NO_EVENT, word).unwrap();
    }
    old.app.sync();
    type Notice = (String, u32, String, String, String, Vec<String>, HashMap<String, OwnedValue>, i32);
    let message = next("Notify");
    let (app, _, _, title, body, _, hints, timeout): Notice = message.body().deserialize().unwrap();
    assert_eq!((&*app, &*title, timeout), ("Old program", "Backup is done", 5000));
    assert_eq!(body, "3 files &lt; 1 MB &amp; none failed");
    assert!(hints.contains_key("image-data"), "it has the icon of its program");
    let is_open = |report: &Report| {
        let banner = u32::from(dwerg_protocol::client::dwerg_shell_v1::Role::Banner);
        report.surfaces.iter().any(|surface| surface.role == banner && surface.open)
    };
    desk.until("the banner opens", is_open);
    tell(&old.app, old.icon, [0, 2, 7, 0, 0]);
    next("CloseNotification");
    desk.until("the banner closes", |report| !is_open(report));
}

#[test]
fn the_tray_is_there_again_with_the_next_xwayland_and_keeps_none_alive() {
    let bar = open(DARK);
    let desk = &bar.stage.desk;
    assert_eq!(xwayland(desk), None, "the tray alone starts none");
    let old = Old::dock(desk, Look::Alpha);
    bar.icon();
    let first = xwayland(desk).unwrap();
    signal(first, Signal::KILL);
    drop(old);
    desk.until("the icon is gone", |_| discs(&bar.stage.bar(1, 32), 1, RED).is_empty());
    let old = Old::dock(desk, Look::Alpha);
    bar.click(bar.icon(), LEFT);
    assert_eq!(old.press(desk).detail, 1);
    assert_ne!(xwayland(desk), Some(first));
    // More than the time for which it stays without a client.
    std::thread::sleep(Duration::from_millis(3000));
    old.app.sync();
    drop(old);
    desk.until("Xwayland has ended", |_| xwayland(desk).is_none());
}

#[test]
fn a_bar_without_a_tray_has_none_for_old_programs() {
    let bar = open(&format!("{DARK}bar.tray = \"off\"\n"));
    let app = x11_app(&bar.stage.desk);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(owner(&app), x11rb::NONE);
    bar.stage.follow(DARK);
    bar.stage.desk.until("X11 has a tray", |_| owner(&app) != x11rb::NONE);
    let window = app.window("window", (0, 0, 100, 100), 0x33_d17a);
    app.configure(window, &ConfigureWindowAux::new().x(200).y(200));
    app.show(window);
    bar.place([100., 100.]);
}

#[test]
fn xinput_clicks_and_menus_use_the_same_points_as_core_buttons() {
    let bar = open(DARK);
    let old = Old::with(&bar.stage.desk, Look::Through, EventMask::NO_EVENT);
    let connection = &old.app.connection;
    connection.xinput_xi_query_version(2, 2).unwrap().reply().unwrap();
    let mask = vec![XIEventMask::BUTTON_PRESS | XIEventMask::BUTTON_RELEASE];
    let all = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask };
    connection.xinput_xi_select_events(old.icon, &[all]).unwrap().check().unwrap();
    check_clicks(&bar, &old);
}

#[test]
fn the_tray_frame_marked_before_the_manager_sees_it_stays_off_the_bar() {
    let desk = Desk::start(&["800x600"]);
    let tray = x11_app(&desk);
    let name = tray.atom("_NET_STARTUP_ID");
    let owner = tray.bare("tray", (0, 0, 1, 1), BLUE);
    tray.text(owner, name, "_DWERG_TRAY");
    tray.sync();
    desk.settle();
    signal(desk.pid(), Signal::STOP);
    let frame = tray.bare("frame", (0, 0, 16, 16), BLUE);
    tray.text(frame, name, &format!("_DWERG_TRAY_ICON {frame}"));
    tray.show(frame);
    tray.configure(frame, &ConfigureWindowAux::new().x(400).y(16));
    let visible = tray.bare("visible", (40, 100, 50, 50), 0x33_d17a);
    tray.show(visible);
    signal(desk.pid(), Signal::CONT);
    desk.until("the next window is visible", |_| desk.capture(1).bounds(rgba(0xff33_d17a)).is_some());
    desk.settle();
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), None);
}

#[test]
fn the_tray_frame_marked_while_open_leaves_the_desktop() {
    let desk = Desk::start(&["800x600"]);
    let tray = x11_app(&desk);
    let name = tray.atom("_NET_STARTUP_ID");
    let owner = tray.bare("tray", (0, 0, 1, 1), BLUE);
    tray.text(owner, name, "_DWERG_TRAY");
    let frame = tray.bare("frame", (400, 16, 16, 16), BLUE);
    tray.show(frame);
    desk.until("the frame has opened", |_| desk.capture(1).bounds(rgba(BLUE)).is_some());
    tray.text(frame, name, &format!("_DWERG_TRAY_ICON {frame}"));
    tray.sync();
    desk.until("the frame has left", |_| desk.capture(1).bounds(rgba(BLUE)).is_none());
}

#[test]
fn a_tray_click_at_scale_two_reaches_the_icon_center() {
    let bar = on(DARK, "1920x1080*2");
    let desk = &bar.stage.desk;
    let old = Old::dock(desk, Look::Alpha);
    let x = bar.icon_at_scale(2);
    bar.click(x, LEFT);
    let press = old.press(desk);
    let (left, top, width, height) = old.app.place(old.icon);
    assert_eq!((width, height), (32, 32));
    assert_eq!((press.event, press.event_x, press.event_y), (old.icon, 16, 16));
    assert_eq!((press.root_x, press.root_y), (left + 16, top + 16));
    assert!((f64::from(press.root_x) - x * 2.).abs() <= 1.);
    assert_eq!(top + 32, BAR * 2);
}

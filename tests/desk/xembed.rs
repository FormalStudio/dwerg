//! The icons of old programs, which dock a window in the tray of X11.

use std::{
    collections::HashMap,
    io::Read as _,
    os::fd::{AsRawFd as _, OwnedFd},
    process::{Child, Command as Process, Stdio},
    ptr::null_mut,
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control::Command;
use dwerg_test::{Desk, Report};
use futures_lite::StreamExt;
use rustix::{
    fs::{MemfdFlags, ftruncate, memfd_create},
    mm::{MapFlags, ProtFlags, mmap},
    process::Signal,
};
use wayland_client::protocol::wl_keyboard;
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
    panel::tray::{App, RED, discs},
    stage::{DOWN, ENTER, ESCAPE, LEFT, MIDDLE, RIGHT_BUTTON, Scene, Stage},
    windows::{self, BLUE, rgba},
    x11::{
        client::{X11App, x11_app, x11_app_of, x11_app_of_nobody},
        faults::{signal, xwayland},
        stall::Drawn,
    },
};

const GREEN: u32 = 0xff33_d17a;
const DARK: &str = "appearance.style = \"dark\"\nappearance.wallpaper = \"#203040\"\n";
const BAR: i16 = 32;
const KEY_A: u32 = 30;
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
    on(settings, &["1280x720"])
}

fn on(settings: &str, outputs: &[&str]) -> Bar {
    let bus = Bus::start();
    let session = [
        format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address),
        format!("STAGE_SESSION_BUS={}", bus.address),
        "STAGE_BANNER=60000".into(),
    ];
    let environment = session.each_ref().map(|is| &**is);
    let machine = &["tray=goes"];
    let stage = Scene { outputs, settings, environment: &environment, machine, ..Scene::default() }.open();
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
        holds(&old.app, menu);
        menu
    }

    /// The same, until the menu has the keyboard.
    fn menu_with_keys(&self, old: &Old) -> u32 {
        let menu = self.menu(old);
        gets_focus(&old.app, &self.stage.desk, menu);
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

fn holds(app: &X11App, menu: u32) {
    let (how, none) = (GrabMode::ASYNC, x11rb::NONE);
    let hears = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
    let held = app.connection.grab_pointer(true, menu, hears, how, how, none, none, x11rb::CURRENT_TIME);
    assert_eq!(u8::from(held.unwrap().reply().unwrap().status), 0);
    app.events();
}

/// Opens a menu that says by its type what it is, and holds nothing.
fn typed(app: &X11App, kind: &str, place: (i16, i16, u16, u16)) -> u32 {
    let menu = app.bare("menu", place, 0x33_d17a);
    app.atoms(menu, "_NET_WM_WINDOW_TYPE", &[&format!("_NET_WM_WINDOW_TYPE_{kind}")]);
    app.show(menu);
    menu
}

/// A client that is told when the tray has done a click.
struct Watcher(X11App);

impl Watcher {
    fn start(desk: &Desk) -> Self {
        let app = x11_app(desk);
        desk.until("X11 has a tray", |_| owner(&app) != x11rb::NONE);
        let hears = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        app.connection.change_window_attributes(owner(&app), &hears).unwrap().check().unwrap();
        Self(app)
    }

    /// Clicks on an icon and waits until the tray has done that.
    fn clicks(&self, bar: &Bar, x: f64) {
        self.0.events();
        bar.click(x, LEFT);
        let mark = self.0.atom("_NET_STARTUP_ID");
        let is_done = |event: &Event| matches!(event, Event::PropertyNotify(told) if told.atom == mark);
        bar.stage.desk.until("the tray has done the click", |_| self.0.events().iter().any(is_done));
    }

    /// Where X's pointer is, and the window of the root that it is on.
    fn pointer(&self) -> ((i16, i16), u32) {
        let there = self.0.connection.query_pointer(self.0.root).unwrap().reply().unwrap();
        ((there.root_x, there.root_y), there.child)
    }
}

/// More than the time for which X's pointer stays on an icon after a click, whatever the user does.
fn rests() {
    std::thread::sleep(Duration::from_millis(700));
}

/// A process that a server runs, which hands the same memory to all of them.
struct Served(Child);

impl Served {
    const PROGRAM: &str = "
import mmap, signal, sys

memory = mmap.mmap(int(sys.argv[1]), 4096, mmap.MAP_SHARED, mmap.PROT_READ)
sys.stdout.write('.')
sys.stdout.flush()
signal.pause()
";

    fn start(desk: &Desk, memory: &OwnedFd) -> (X11App, Self) {
        let mut program = Process::new("python3");
        program.args(["-c", Self::PROGRAM, &memory.as_raw_fd().to_string()]).stdout(Stdio::piped());
        let (app, process) = x11_app_of(desk, &mut program);
        let mut served = Self(process);
        served.0.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        (app, served)
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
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
        Self::of(desk, x11_app(desk), look, hears)
    }

    fn of(desk: &Desk, app: X11App, look: Look, hears: EventMask) -> Self {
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
        self.ends(desk, menu);
    }

    fn ends(&self, desk: &Desk, menu: u32) {
        self.app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
        self.app.connection.destroy_window(menu).unwrap();
        self.app.sync();
        desk.until("the menu is gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    }

    /// Whether X's pointer is on its icon.
    fn has_pointer(&self) -> bool {
        let at = self.app.connection.query_pointer(self.icon).unwrap().reply().unwrap();
        let inside = |at: i16| (0..16).contains(&at);
        inside(at.win_x) && inside(at.win_y)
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

/// The keys that an app has heard go down since the last look, and the windows that heard them.
fn keys(app: &X11App) -> Vec<(u32, u32)> {
    let pressed =
        |event| if let Event::KeyPress(key) = event { Some((key.event, u32::from(key.detail) - 8)) } else { None };
    app.events().into_iter().filter_map(pressed).collect()
}

/// The same for the app of Wayland that has a window in the scene, with the keys that were down when the keyboard came.
fn wayland_keys(stage: &Stage) -> Vec<u32> {
    let mut app = stage.app.borrow_mut();
    app.sync();
    let heard = app.heard.keyboard.drain(..).flat_map(|event| match event {
        wl_keyboard::Event::Key { key, .. } => vec![key],
        wl_keyboard::Event::Enter { keys, .. } => keys.as_chunks().0.iter().copied().map(u32::from_ne_bytes).collect(),
        _ => Vec::new(),
    });
    heard.collect()
}

/// A window of X11 gets the focus a moment after the keyboard of Wayland has left a menu.
fn gets_focus(app: &X11App, desk: &Desk, window: u32) {
    let focus = || app.connection.get_input_focus().unwrap().reply().unwrap().focus;
    desk.until("the window has the focus of X", |_| focus() == window);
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
    holds(&old.app, menu);
    gets_focus(&old.app, desk, menu);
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
fn the_keyboard_is_with_the_menu_of_an_icon_while_that_is_open() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let chooses = || {
        let menu = bar.menu_with_keys(&old);
        stage.key(DOWN);
        assert_eq!(keys(&old.app), [(menu, DOWN)]);
        desk.control(&Command::Key { code: ENTER, pressed: true });
        desk.until("the menu hears of Enter", |_| keys(&old.app) == [(menu, ENTER)]);
        old.ends(desk, menu);
        stage.settle();
    };
    wayland_keys(stage);
    chooses();
    desk.control(&Command::Key { code: ENTER, pressed: false });
    assert_eq!(wayland_keys(stage), [0; 0], "it hears nothing of the key that chose");
    stage.key(KEY_A);
    assert_eq!(wayland_keys(stage), [KEY_A; 2], "it has the keyboard again");
    let other = x11_app(desk);
    let window = other.window("other", (0, 0, 100, 100), 0x33_d17a);
    other.show(window);
    bar.place([100., 100.]);
    keys(&other);
    chooses();
    desk.control(&Command::Key { code: ENTER, pressed: false });
    assert!(keys(&other).is_empty(), "nor does this one");
    stage.key(KEY_A);
    assert_eq!(keys(&other), [(window, KEY_A)]);
}

#[test]
fn a_menu_takes_no_keyboard_that_the_user_has_not_given_it() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let other = x11_app_of_nobody(desk);
    let window = other.window("other", (0, 0, 100, 100), 0x33_d17a);
    other.show(window);
    bar.place([100., 100.]);
    let has_it = |why: &str| {
        keys(&other);
        stage.key(DOWN);
        assert_eq!(keys(&other), [(window, DOWN)], "{why}");
    };
    let unasked = old.app.menu("unasked", (10, 300, 50, 50), 0x33_d17a);
    bar.place([50., 50.]);
    has_it("nobody has clicked on the icon");
    bar.click(bar.icon(), LEFT);
    old.press(desk);
    other.menu("foreign", (10, 400, 60, 60), 0x33_d17a);
    bar.place([60., 60.]);
    has_it("the click was on the icon of another program");
    old.app.connection.destroy_window(unasked).unwrap();
    old.app.sync();
    // A program that keeps its menu open does not keep the keyboard.
    let menu = bar.menu_with_keys(&old);
    stage.key(ESCAPE);
    gets_focus(&other, desk, window);
    has_it("Escape was for the menu");
    old.closes(desk, menu);
    let menu = bar.menu_with_keys(&old);
    let [x, y] = bar.place([100., 100.]);
    stage.point(x + 50., y + 50.);
    stage.click(LEFT);
    gets_focus(&other, desk, window);
    has_it("the user has clicked on its window");
    old.ends(desk, menu);
    bar.menu_with_keys(&old);
    let next = other.window("next", (0, 0, 90, 90), 0x33_d17a);
    other.show(next);
    bar.place([90., 90.]);
    gets_focus(&other, desk, next);
    keys(&other);
    stage.key(DOWN);
    assert_eq!(keys(&other), [(next, DOWN)], "another window has come to the front");
}

/// Wine takes its hand from X's pointer when its menu loses the focus, and hears of no press beside it after that.
#[test]
fn a_menu_hears_of_a_press_beside_it_before_it_loses_the_keyboard() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let other = x11_app_of_nobody(desk);
    let window = other.window("other", (0, 0, 100, 100), 0x33_d17a);
    other.show(window);
    let [x, y] = bar.place([100., 100.]);
    let press = |x, y| {
        stage.point(x, y);
        stage.click(LEFT);
    };
    let next = || other.show(other.window("next", (0, 0, 90, 90), 0x33_d17a));
    let locks = || {
        desk.control(&Command::Lock(true));
    };
    let ways: [(&str, &dyn Fn()); 5] = [
        ("a press on a window of X11", &|| press(x + 50., y + 50.)),
        ("a press on what is not of X11", &|| press(300., 700.)),
        ("Escape", &|| stage.key(ESCAPE)),
        ("another window", &next),
        ("the lock", &locks),
    ];
    for (why, goes) in ways {
        let menu = bar.menu_with_keys(&old);
        goes();
        let mut heard = Vec::new();
        desk.until(why, |_| {
            heard.extend(old.app.events().into_iter().filter_map(|event| match event {
                Event::ButtonPress(press) if press.event == menu => Some("press"),
                Event::FocusOut(left) if left.event == menu => Some("focus"),
                _ => None,
            }));
            heard.contains(&"focus")
        });
        assert_eq!(heard, ["press", "focus"], "{why}");
        old.ends(desk, menu);
        stage.settle();
    }
}

/// Wine and others say nothing of what a window is for, and show their tip at the icon after a click as well.
#[test]
fn a_tip_at_an_icon_gets_no_keyboard_and_keeps_no_pointer() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let hears = ChangeWindowAttributesAux::new()
        .event_mask(EventMask::BUTTON_PRESS | EventMask::ENTER_WINDOW | EventMask::LEAVE_WINDOW);
    old.app.connection.change_window_attributes(old.icon, &hears).unwrap().check().unwrap();
    Watcher::start(desk).clicks(&bar, bar.icon());
    let press = old.press(desk);
    old.app.events();
    old.app.menu("tip", (press.root_x - 100, press.root_y + 20, 120, 200), 0x33_d17a);
    bar.place(MENU);
    std::thread::sleep(Duration::from_millis(1200));
    let crosses = |event: &Event| matches!(event, Event::EnterNotify(_) | Event::LeaveNotify(_));
    let crossed: Vec<_> = old.app.events().into_iter().filter(crosses).collect();
    assert!(crossed.is_empty(), "the pointer is on the icon all the time: {crossed:?}");
    wayland_keys(stage);
    stage.key(DOWN);
    assert!(wayland_keys(stage).contains(&DOWN), "the window keeps the keyboard");
    assert!(keys(&old.app).is_empty());
    stage.point(300., 500.);
    desk.until("the user has left the icon", |_| !old.has_pointer());
    bar.place(MENU);
}

/// All programs of Wine have their icons in one of them, and that one is not always of the same app.
#[test]
fn a_press_beside_x11_closes_a_menu_that_another_program_opens_at_an_icon() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let other = x11_app_of_nobody(desk);
    bar.click(bar.icon(), RIGHT_BUTTON);
    let press = old.press(desk);
    let menu = other.menu("menu", (press.root_x - 100, press.root_y, 120, 200), 0x33_d17a);
    bar.place(MENU);
    holds(&other, menu);
    stage.point(300., 500.);
    stage.click(LEFT);
    let hears = |event: &Event| matches!(event, Event::ButtonPress(press) if press.event == menu);
    desk.until("the program hears of the press", |_| other.events().iter().any(hears));
}

#[test]
fn a_fullscreen_window_has_the_keyboard_again_after_the_menu_of_an_icon() {
    let bar = on(DARK, &["1280x720", "1280x720"]);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let game = x11_app_of_nobody(desk);
    let window = game.window("game", (0, 0, 100, 100), 0x33_d17a);
    game.configure(window, &ConfigureWindowAux::new().x(1500).y(200));
    game.show(window);
    bar.place([100., 100.]);
    game.ask_state(window, true, ["_NET_WM_STATE_FULLSCREEN", ""]);
    let fills = |report: &Report| report.places.iter().any(|(_, place)| *place == [1280., 0., 1280., 720.]);
    let plays = || {
        assert!(fills(&desk.report()) && game.is(window, "_NET_WM_STATE_FULLSCREEN"));
        keys(&game);
        stage.key(DOWN);
        keys(&game)
    };
    desk.until("the game is fullscreen", fills);
    stage.settle();
    assert_eq!(plays(), [(window, DOWN)]);
    let menu = bar.menu_with_keys(&old);
    assert!(plays().is_empty());
    assert_eq!(keys(&old.app), [(menu, DOWN)]);
    old.app.connection.unmap_window(menu).unwrap();
    old.app.sync();
    desk.until("the menu is gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    assert_eq!(plays(), [(window, DOWN)], "the menu is unmapped");
    bar.menu_with_keys(&old);
    assert!(plays().is_empty());
    drop(old);
    desk.until("the menu has gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    assert_eq!(plays(), [(window, DOWN)], "the program of the menu has ended");
}

#[test]
fn the_pointer_of_x11_leaves_an_icon_with_that_of_the_user() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let tray = Watcher::start(desk);
    let x = bar.icon();
    let clicks = || {
        tray.clicks(&bar, x);
        assert!(old.has_pointer());
    };
    let stays = |why: &str| {
        rests();
        stage.point(x, 2.);
        assert!(old.has_pointer(), "the user has not left the icon: {why}");
    };
    let leaves = |why: &str| {
        desk.until(why, |_| !old.has_pointer());
        assert_eq!(tray.pointer().1, x11rb::NONE, "{why}: it is on no other window");
    };
    clicks();
    stays("a click");
    stage.point(300., 500.);
    leaves("the user has left the icon");
    clicks();
    stage.point(300., 500.);
    leaves("the user has left the icon at once");
    stage.button(true);
    stage.point(x, 2.);
    assert!(!old.has_pointer(), "a drag that passes it is no click");
    stage.point(300., 500.);
    stage.button(false);
    clicks();
    stays("before a drag");
    stage.button(true);
    stage.point(300., 500.);
    leaves("the user drags away from the icon");
    stage.button(false);
    let menu = bar.menu(&old);
    stage.point(300., 500.);
    stage.click(LEFT);
    old.closes(desk, menu);
    leaves("the user has pressed beside the menu");
    clicks();
    stays("before the lock");
    desk.control(&Command::Lock(true));
    leaves("the screen is locked");
    desk.control(&Command::Lock(false));
    desk.until("it is unlocked", |report| !report.locked.0);
    stage.settle();
    clicks();
    stays("before a fullscreen window");
    stage.windows[0].toplevel.set_fullscreen(None);
    let mut app = stage.app.borrow_mut();
    app.acknowledge(&stage.windows[0]);
    app.commit(&stage.windows[0].surface, (1280, 720), 0xff80_8080);
    leaves("a fullscreen window covers the bar");
}

#[test]
fn the_pointer_of_x11_stays_on_no_icon_that_the_user_has_left_for_another() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let (azure, green) = ([255, 0x35, 0x84, 0xe4], [255, 0x33, 0xd1, 0x7a]);
    let (first, tray) = (Old::dock(desk, Look::Alpha), Watcher::start(desk));
    bar.icon();
    first.draw(0xff35_84e4);
    let second = Old::dock(desk, Look::Alpha);
    bar.icon();
    let _third = App::join(&bar.bus.address, "Chat", green, true);
    let at = |color| {
        let mut at = Vec::new();
        desk.until("the icon is in the bar", |_| {
            at = discs(&stage.bar(1, BAR as u32), 1, color);
            at.len() == 1
        });
        at[0]
    };
    for color in [azure, green] {
        at(color);
    }
    stage.settle();
    let [of_first, of_second, of_third] = [azure, RED, green].map(at);
    let leaves = |why: &str| {
        desk.until(why, |_| !first.has_pointer() && !second.has_pointer());
        assert_eq!(tray.pointer().1, x11rb::NONE, "{why}: it is on no other window");
    };
    tray.clicks(&bar, of_first);
    assert!(first.has_pointer());
    tray.clicks(&bar, of_second);
    assert!(second.has_pointer());
    rests();
    stage.point(of_second, 2.);
    assert!(second.has_pointer(), "the user is on that one");
    second.app.events();
    for y in [1, -1] {
        desk.control(&Command::Wheel { x: 0, y });
        stage.settle();
    }
    assert!(second.has_pointer(), "a wheel leaves it there");
    let pressed = |event: &Event| matches!(event, Event::ButtonPress(_));
    assert!(!second.app.events().iter().any(pressed), "the program hears nothing of the wheel");
    stage.point(300., 500.);
    leaves("the user has left both");
    // One on the bus has no window that X's pointer can go to, so the tray says nothing of it.
    tray.clicks(&bar, of_first);
    assert!(first.has_pointer());
    // Before X's pointer has rested there for its time, so without a wait for the bar.
    eprintln!("DBG {:?} TEST native", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
    desk.control(&Command::Pointer { x: of_third, y: 0. });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: MIDDLE, pressed });
    }
    leaves("the user has gone to an icon that is not of X11");
    eprintln!("DBG {:?} TEST left", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
    assert!(desk.report().now == 0, "stop here");
    tray.clicks(&bar, of_first);
    let (there, _) = tray.pointer();
    drop(first);
    stage.settle();
    stage.point(300., 500.);
    desk.until("the user has left the place of an icon that has gone", |_| tray.pointer().0 != there);
    assert_eq!(tray.pointer().1, x11rb::NONE);
    tray.clicks(&bar, bar.icon());
    assert!(second.has_pointer(), "the next click is as before");
}

#[test]
fn a_menu_that_says_what_it_is_has_the_keyboard_without_a_hold() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    for kind in ["MENU", "DROPDOWN_MENU", "POPUP_MENU"] {
        bar.click(bar.icon(), RIGHT_BUTTON);
        old.press(desk);
        let menu = typed(&old.app, kind, (0, 300, 120, 200));
        assert_eq!(bar.place(MENU)[1], f64::from(BAR), "{kind} is at the icon");
        gets_focus(&old.app, desk, menu);
        keys(&old.app);
        stage.key(DOWN);
        assert_eq!(keys(&old.app), [(menu, DOWN)], "{kind}");
        let inner = typed(&old.app, kind, (10, 400, 50, 50));
        assert_eq!(bar.place([50., 50.]), [10., 400.], "what opens from it is where it wants to be");
        stage.key(DOWN);
        assert_eq!(keys(&old.app), [(menu, DOWN)], "{kind} has the keyboard still");
        old.app.connection.destroy_window(inner).unwrap();
        old.ends(desk, menu);
        stage.settle();
        wayland_keys(stage);
        stage.key(KEY_A);
        assert_eq!(wayland_keys(stage), [KEY_A; 2], "{kind} has closed");
    }
}

#[test]
fn a_menu_has_the_keyboard_once_its_program_holds_the_pointer() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    bar.click(bar.icon(), RIGHT_BUTTON);
    let press = old.press(desk);
    let menu = old.app.menu("menu", (press.root_x - 100, press.root_y, 120, 200), 0x33_d17a);
    bar.place(MENU);
    std::thread::sleep(Duration::from_millis(1500));
    wayland_keys(stage);
    stage.key(DOWN);
    assert_eq!(wayland_keys(stage), [DOWN; 2], "nothing says yet that it is a menu");
    holds(&old.app, menu);
    gets_focus(&old.app, desk, menu);
    keys(&old.app);
    stage.key(DOWN);
    assert_eq!(keys(&old.app), [(menu, DOWN)]);
}

#[test]
fn a_tip_leaves_the_click_to_the_menu_that_opens_after_it() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    bar.click(bar.icon(), RIGHT_BUTTON);
    let press = old.press(desk);
    old.app.menu("tip", (press.root_x - 30, press.root_y, 60, 20), 0x33_d17a);
    bar.place([60., 20.]);
    let menu = old.app.menu("menu", (0, 300, 120, 200), 0x33_d17a);
    assert_eq!(bar.place(MENU)[1], f64::from(BAR), "it is at the icon");
    holds(&old.app, menu);
    gets_focus(&old.app, desk, menu);
    // The menu has used the click.
    old.app.menu("late tip", (10, 400, 50, 50), 0x33_d17a);
    assert_eq!(bar.place([50., 50.]), [10., 400.]);
    keys(&old.app);
    stage.key(DOWN);
    assert_eq!(keys(&old.app), [(menu, DOWN)]);
    old.ends(desk, menu);
    stage.settle();
    // One that nothing is known of keeps what it opens beside it.
    bar.click(bar.icon(), RIGHT_BUTTON);
    let press = old.press(desk);
    old.app.menu("unknown", (press.root_x - 100, press.root_y, 120, 200), 0x33_d17a);
    let [x, y] = bar.place(MENU);
    stage.point(x + 60., y + 100.);
    old.app.menu("inner", (10, 300, 40, 40), 0x33_d17a);
    assert_eq!(bar.place([40., 40.]), [10., 300.]);
}

/// Wine has the icons of all its programs in one, however those were started. What they have in common is their server.
#[test]
fn a_menu_is_known_as_that_of_an_icon_by_the_server_of_both_programs() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let memory = || {
        let memory = memfd_create("dwerg-test", MemfdFlags::empty()).unwrap();
        ftruncate(&memory, 4096).unwrap();
        memory
    };
    let (shared, foreign) = (memory(), memory());
    let (host, _host) = Served::start(desk, &shared);
    let hears = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
    let old = Old::of(desk, host, Look::Alpha, hears);
    let clicks = || {
        bar.click(bar.icon(), RIGHT_BUTTON);
        old.press(desk);
    };
    // SAFETY: nobody else knows of this piece of memory, and it is only looked at by its name.
    unsafe { mmap(null_mut(), 4096, ProtFlags::READ, MapFlags::SHARED, &shared, 0) }.unwrap();
    let ((of_another, _another), of_this) = (Served::start(desk, &foreign), x11_app(desk));
    let (own, _own) = Served::start(desk, &shared);
    // By the clicks the desktop has heard whose these are, and with them whose the menus are.
    for app in [&of_another, &of_this, &own] {
        app.bare("main", (0, 0, 1, 1), BLUE);
        app.sync();
    }
    for (why, app) in [("another server", &of_another), ("another program", &of_this)] {
        clicks();
        let menu = typed(app, "POPUP_MENU", (10, 300, 120, 200));
        assert_eq!(bar.place(MENU), [10., 300.], "{why}");
        wayland_keys(stage);
        stage.key(KEY_A);
        assert_eq!(wayland_keys(stage), [KEY_A; 2], "{why}");
        assert!(keys(app).is_empty(), "{why}");
        app.connection.destroy_window(menu).unwrap();
        app.sync();
        desk.until("the menu is gone", |report| report.places.iter().all(|(_, place)| place[2..] != MENU));
    }
    clicks();
    let menu = own.menu("menu", (10, 300, 120, 200), 0x33_d17a);
    assert_eq!(bar.place(MENU)[1], f64::from(BAR), "it is at the icon");
    holds(&own, menu);
    gets_focus(&own, desk, menu);
    keys(&own);
    stage.key(DOWN);
    assert_eq!(keys(&own), [(menu, DOWN)]);
}

#[test]
fn a_menu_hears_no_key_that_is_for_another() {
    let bar = open(DARK);
    let (stage, desk) = (&bar.stage, &bar.stage.desk);
    let old = Old::dock(desk, Look::Alpha);
    let other = x11_app_of_nobody(desk);
    let clicks = || {
        bar.click(bar.icon(), RIGHT_BUTTON);
        old.press(desk);
    };
    let hear = |why: &str, wayland: &[u32]| {
        stage.settle();
        wayland_keys(stage);
        keys(&old.app);
        keys(&other);
        stage.key(KEY_A);
        assert_eq!(wayland_keys(stage), wayland, "{why}");
        assert_eq!((keys(&old.app), keys(&other)), (Vec::new(), Vec::new()), "{why}");
    };
    let locks = |is: bool| {
        desk.control(&Command::Lock(is));
        desk.until("the lock", |report| report.locked.0 == is);
    };
    let unasked = typed(&old.app, "POPUP_MENU", (10, 300, 50, 50));
    bar.place([50., 50.]);
    hear("nobody has clicked on the icon", &[KEY_A; 2]);
    old.app.connection.destroy_window(unasked).unwrap();
    clicks();
    let foreign = typed(&other, "POPUP_MENU", (10, 400, 60, 60));
    bar.place([60., 60.]);
    hear("the click was on the icon of another program", &[KEY_A; 2]);
    other.connection.destroy_window(foreign).unwrap();
    other.sync();
    clicks();
    locks(true);
    let menu = typed(&old.app, "POPUP_MENU", (10, 300, 120, 200));
    hear("it has opened under the lock", &[]);
    locks(false);
    hear("it has opened under the lock, which has gone", &[KEY_A; 2]);
    old.ends(desk, menu);
    let menu = bar.menu_with_keys(&old);
    locks(true);
    hear("the screen is locked", &[]);
    locks(false);
    old.ends(desk, menu);
    clicks();
    desk.control(&Command::Toggle { name: "power-off".into() });
    let asks = |report: &Report| report.surfaces.iter().any(|surface| surface.name == "end-session" && surface.open);
    desk.until("the desktop asks", asks);
    typed(&old.app, "POPUP_MENU", (10, 300, 120, 200));
    bar.place(MENU);
    hear("the keys are for the desktop itself", &[]);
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
    let bar = on(DARK, &["1920x1080*2"]);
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

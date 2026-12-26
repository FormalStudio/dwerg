//! The Settings app in a window on the desktop.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control;
use dwerg_test::{Desk, Image, golden, program};
use zbus::{
    Connection, connection, fdo, interface,
    zvariant::{OwnedValue, Value},
};

use crate::now_playing::players::Bus;

const DESKTOP: &str = "1040x760";
/// The left button, and the dot of "Turn Screen Off After" on that desktop.
const LEFT: u32 = 0x110;
const DOT: [f64; 2] = [526., 221.];
const WALLPAPERS: &str = "[appearance]\nwallpaper = \"Hills.png\"\nwallpaper-dark = \"Hills at Night.png\"\n";
/// The middle of the small wallpaper before its name.
const THUMBNAIL: [usize; 2] = [405, 480];

/// The portal, which says whether apps are dark. This is the number that means it, or 2 for light.
struct Portal(u32);

const LOOK: &str = "org.freedesktop.appearance";

#[interface(name = "org.freedesktop.portal.Settings")]
impl Portal {
    fn read_all(&self, _groups: Vec<String>) -> HashMap<&str, HashMap<&str, Value<'_>>> {
        HashMap::from([(LOOK, HashMap::from([("color-scheme", self.0.into())]))])
    }

    fn read_one(&self, group: &str, key: &str) -> fdo::Result<OwnedValue> {
        if (group, key) == (LOOK, "color-scheme") { Ok(self.0.into()) } else { Err(fdo::Error::Failed("none".into())) }
    }

    fn read(&self, group: &str, key: &str) -> fdo::Result<OwnedValue> {
        self.read_one(group, key)
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// A wallpaper: a sky over three rows of hills.
fn hills(file: &Path, is_night: bool) {
    const SIZE: (u32, u32) = (960, 600);
    let [top, bottom, land] = if is_night {
        [[24., 36., 69.], [131., 127., 181.], [59., 68., 120.]]
    } else {
        [[143., 193., 234.], [253., 240., 223.], [93., 128., 170.]]
    };
    let mut pixels = Vec::new();
    for (y, x) in (0..SIZE.1).flat_map(|y| (0..SIZE.0).map(move |x| (y, x))) {
        let (across, down) = (x as f32 / SIZE.0 as f32, y as f32 / SIZE.1 as f32);
        let hill = |row: f32| 0.5 + row * 0.14 - ((across + row * 0.21) * (9. - row * 2.)).sin() * 0.07;
        let near = [0., 1., 2.].into_iter().filter(|row| down > hill(*row)).count() as f32;
        pixels.extend([0, 1, 2].map(|part| {
            let sky = top[part] + (bottom[part] - top[part]) * (down * 1.6).min(1.);
            let shade = if near > 0. { land[part] * (1.35 - near * 0.25) } else { sky };
            shade.min(255.) as u8
        }));
        pixels.push(255);
    }
    golden::write(file, &Image { width: SIZE.0, height: SIZE.1, pixels }).unwrap();
}

/// Starts the app at a page or a setting.
fn start(desk: &Desk, folder: &Path, bus: &Bus, wanted: &str) -> Child {
    Command::new(program("dwerg-settings"))
        .arg(wanted)
        .env("XDG_RUNTIME_DIR", desk.dir())
        .env("WAYLAND_DISPLAY", desk.socket())
        .env("XDG_CONFIG_HOME", folder)
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("ND_APP_DATA_DIR", folder.join("data"))
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("LANG", "en_US.UTF-8")
        .env("LP_NATIVE_VECTOR_WIDTH", "128")
        .env_remove("DISPLAY")
        .spawn()
        .unwrap()
}

struct Settings {
    desk: Desk,
    app: Child,
    file: PathBuf,
    folder: tempfile::TempDir,
    _portal: Connection,
    bus: Bus,
}

impl Settings {
    /// Opens the app on a page, in a style.
    fn open(page: &str, style: &str, text: &str) -> Self {
        Self::open_at(DESKTOP, page, style, text)
    }

    fn open_at(desktop: &str, page: &str, style: &str, text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        fs::create_dir(path("dwerg")).unwrap();
        let text = ["Hills.png", "Hills at Night.png"].iter().fold(text.to_owned(), |text, name| {
            if !text.contains(name) {
                return text;
            }
            hills(&path(name), name.contains("Night"));
            text.replace(name, &path(name).display().to_string())
        });
        fs::write(path("dwerg/settings.toml"), text).unwrap();
        let bus = Bus::start();
        let portal = connection::Builder::address(&*bus.address).unwrap();
        let portal = portal.name("org.freedesktop.portal.Desktop").unwrap();
        let portal = portal.serve_at("/org/freedesktop/portal/desktop", Portal(if style == "dark" { 1 } else { 2 }));
        let portal = block_on(portal.unwrap().build()).unwrap();
        let desk = Desk::start(&[desktop]);
        let app = start(&desk, folder.path(), &bus, page);
        let settings = Self { desk, app, file: path("dwerg/settings.toml"), folder, _portal: portal, bus };
        settings
            .desk
            .until("it has a window", |report| report.windows.iter().any(|(_, app, _)| app == "org.dwerg.Settings"));
        settings.desk.control(&control::Command::Pointer { x: 1., y: 1. });
        settings
    }

    fn press(&self, at: [f64; 2]) {
        self.desk.control(&control::Command::Pointer { x: at[0], y: at[1] });
        for pressed in [true, false] {
            self.desk.control(&control::Command::Button { code: LEFT, pressed });
        }
        self.desk.control(&control::Command::Pointer { x: 1., y: 1. });
    }

    /// Another start of the app.
    fn start(&self, wanted: &str) -> Child {
        start(&self.desk, self.folder.path(), &self.bus, wanted)
    }

    /// The same without the page's scroll bar, which fades by the real clock, some time after the page or the pointer has moved.
    fn without_its_scroll_bar(&self) -> Image {
        self.desk.until("the scroll bar is gone", |_| {
            let now = self.desk.capture(1);
            (110..now.height).step_by(20).all(|y| now.at(1034, y) == now.at(1020, y))
        });
        self.picture()
    }

    /// The desktop once nothing on it moves.
    fn picture(&self) -> Image {
        let mut before = self.desk.capture(1);
        for _ in 0..40 {
            self.desk.advance(Duration::from_millis(400));
            let now = self.desk.capture(1);
            if now.pixels == before.pixels {
                return now;
            }
            before = now;
        }
        panic!("it never rests");
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        self.app.kill().ok();
        self.app.wait().ok();
    }
}

#[test]
fn its_pages_look_like_the_desktop_they_are_of() {
    let text = "[appearance]\nblur = 0.6\nwallpaper = \"Hills.png\"\nwallpaper-dark = \"Hills at Night.png\"\n[tiling]\ngap = 8.0\n[power]\nscreen-off = 600\n";
    let mut wrong = Vec::new();
    for style in ["light", "dark"] {
        for page in ["appearance", "windows", "power"] {
            let app = Settings::open(page, style, text);
            let name = format!("settings-{page}-{style}");
            wrong.extend(golden::check("3G", &name, &app.picture()).err());
        }
        for page in ["appearance", "power"] {
            let app = Settings::open_at("480x760", page, style, text);
            wrong.extend(golden::check("3G", &format!("settings-{page}-narrow-{style}"), &app.picture()).err());
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// NativeDesktop opens pictures in a second process of the same program, which has no home folder.
#[test]
fn a_wallpaper_is_seen_in_the_row_that_names_it() {
    let app = Settings::open("appearance", "light", "[appearance]\nwallpaper = \"Hills.png\"\n");
    app.desk.until("the wallpaper is in its row", |_| {
        let now = app.desk.capture(1);
        let [red, .., blue, _] = now.pixels[(THUMBNAIL[1] * now.width as usize + THUMBNAIL[0]) * 4..][..4] else {
            return false;
        };
        blue > red.saturating_add(20)
    });
}

#[test]
fn a_page_on_which_something_is_chosen_shows_what_there_is() {
    let mut wrong = Vec::new();
    for (name, style, clicks, row) in [
        ("wallpaper", "light", 0, 492.),
        ("font", "dark", 0, 671.),
        ("icons", "light", 5, 638.),
        ("cursor", "dark", 5, 693.),
    ] {
        let app = Settings::open("appearance", style, WALLPAPERS);
        app.picture();
        if clicks > 0 {
            app.desk.control(&control::Command::Pointer { x: 900., y: 640. });
            app.desk.control(&control::Command::Wheel { x: 0, y: clicks * 120 });
            app.picture();
        }
        app.press([700., row]);
        wrong.extend(golden::check("3G", &format!("settings-choose-{name}-{style}"), &app.picture()).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_dot_beside_a_label_has_a_menu_with_the_way_back() {
    let app = Settings::open("power", "light", "# mine\n[power]\nscreen-off = 600\n");
    app.picture();
    app.press(DOT);
    app.picture();
    golden::check("3G", "settings-dot-menu", &app.without_its_scroll_bar()).unwrap();
}

#[test]
fn a_second_start_shows_its_setting_in_the_window_that_is_open() {
    let app = Settings::open("appearance", "light", "");
    let before = app.picture();
    let of = |key: &str| {
        let mut second = app.start(key);
        app.desk.until("the second one has ended", |_| second.try_wait().unwrap().is_some());
        assert!(second.wait().unwrap().success());
    };
    of("windows.raise");
    app.desk.until("it shows something else", |_| app.desk.capture(1).pixels != before.pixels);
    // The mark goes by the real clock.
    std::thread::sleep(Duration::from_secs(2));
    app.picture();
    golden::check("3G", "settings-asked-for", &app.without_its_scroll_bar()).unwrap();
    let report = app.desk.until("it is still one window", |report| !report.windows.is_empty());
    assert_eq!(report.windows.len(), 1);
}

#[test]
fn a_change_by_an_editor_is_seen_in_the_window() {
    let app = Settings::open("windows", "light", "");
    let before = app.picture();
    fs::write(&app.file, "[windows]\nround-corners = false\n").unwrap();
    app.desk.until("the switch has moved", |_| app.desk.capture(1).pixels != before.pixels);
}

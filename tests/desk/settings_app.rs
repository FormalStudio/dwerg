//! The Settings app in a window on the desktop.

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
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

struct Settings {
    desk: Desk,
    app: Child,
    file: PathBuf,
    _folder: tempfile::TempDir,
    _portal: Connection,
    _bus: Bus,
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
        fs::write(path("dwerg/settings.toml"), text).unwrap();
        let bus = Bus::start();
        let portal = connection::Builder::address(&*bus.address).unwrap();
        let portal = portal.name("org.freedesktop.portal.Desktop").unwrap();
        let portal = portal.serve_at("/org/freedesktop/portal/desktop", Portal(if style == "dark" { 1 } else { 2 }));
        let portal = block_on(portal.unwrap().build()).unwrap();
        let desk = Desk::start(&[desktop]);
        let app = Command::new(program("dwerg-settings"))
            .arg(page)
            .env("XDG_RUNTIME_DIR", desk.dir())
            .env("WAYLAND_DISPLAY", desk.socket())
            .env("XDG_CONFIG_HOME", folder.path())
            .env("XDG_STATE_HOME", path("state"))
            .env("ND_APP_DATA_DIR", path("data"))
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("LANG", "en_US.UTF-8")
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .env_remove("DISPLAY")
            .spawn()
            .unwrap();
        let settings =
            Self { desk, app, file: path("dwerg/settings.toml"), _folder: folder, _portal: portal, _bus: bus };
        settings
            .desk
            .until("it has a window", |report| report.windows.iter().any(|(_, app, _)| app == "org.dwerg.Settings"));
        settings.desk.control(&control::Command::Pointer { x: 1., y: 1. });
        settings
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
    let text = "[appearance]\nblur = 0.6\n[tiling]\ngap = 8.0\n[power]\nscreen-off = 600\n";
    let mut wrong = Vec::new();
    for style in ["light", "dark"] {
        for page in ["appearance", "windows", "power"] {
            let app = Settings::open(page, style, text);
            let name = format!("settings-{page}-{style}");
            wrong.extend(golden::check("3G", &name, &app.picture()).err());
        }
        let app = Settings::open_at("480x760", "power", style, text);
        wrong.extend(golden::check("3G", &format!("settings-power-narrow-{style}"), &app.picture()).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_dot_beside_a_label_has_a_menu_with_the_way_back() {
    let app = Settings::open("power", "light", "# mine\n[power]\nscreen-off = 600\n");
    app.picture();
    let press = |at: [f64; 2]| {
        app.desk.control(&control::Command::Pointer { x: at[0], y: at[1] });
        for pressed in [true, false] {
            app.desk.control(&control::Command::Button { code: LEFT, pressed });
        }
        app.desk.control(&control::Command::Pointer { x: 1., y: 1. });
    };
    press(DOT);
    golden::check("3G", "settings-dot-menu", &app.picture()).unwrap();
}

#[test]
fn a_change_by_an_editor_is_seen_in_the_window() {
    let app = Settings::open("windows", "light", "");
    let before = app.picture();
    fs::write(&app.file, "[windows]\nround-corners = false\n").unwrap();
    app.desk.until("the switch has moved", |_| app.desk.capture(1).pixels != before.pixels);
}

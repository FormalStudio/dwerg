//! The Settings app in a window on the desktop.

mod maintenance;
mod network;
mod printing;
pub(crate) mod users;

use std::{
    collections::HashMap,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_comp::control;
use dwerg_test::{Desk, Image, golden, patience, program};
use zbus::{
    Connection, connection, fdo, interface,
    zvariant::{OwnedValue, Value},
};

use crate::{
    costs::PipeWire,
    fprintd::Fprintd,
    now_playing::players::Bus,
    quick::{
        fake::{Asks, Fake},
        laptop,
        polydrop::PolyDrop,
    },
    stage::{DOWN, ENTER},
};

const DESKTOP: &str = "1040x760";
/// The left button, and the dot of "Turn Screen Off After" on that desktop.
const LEFT: u32 = 0x110;
const DOT: [f64; 2] = [533., 134.];
/// The colour of a switch that is on, and the button of the network "Lighthouse" on that desktop.
const ACCENT: [u8; 3] = [0x35, 0x84, 0xe4];
const LIGHTHOUSE: [f64; 2] = [862., 381.];
/// The button "Pair" of the first device that is not paired.
const PAIR: [f64; 2] = [878., 381.];
/// The rows of "Close Window" and of the user's own shortcut, once the list has gone to them.
const CLOSE_WINDOW: [f64; 2] = [600., 733.];
const TERMINAL: [f64; 2] = [600., 385.];
/// The rows of the layouts and of the options on the page of the keyboard.
const LAYOUTS: [f64; 2] = [600., 134.];
const OPTIONS: [f64; 2] = [600., 295.];
/// The dot of "Repeat Keys", where there is one layout.
const REPEAT_DOT: [f64; 2] = [472., 302.];
/// "Apply" in the header, and the button that closes the window.
const APPLY: [f64; 2] = [948., 23.];
const CLOSE: [f64; 2] = [1017., 23.];
const WALLPAPERS: &str = "[appearance]\nwallpaper = \"Hills.png\"\nwallpaper-dark = \"Hills at Night.png\"\n";
/// The middle of the small wallpaper before its name.
const THUMBNAIL: [usize; 2] = [412, 580];

/// The portal, which says whether apps are dark, 1 for that and 2 for light, and whether they need more contrast.
struct Portal {
    style: u32,
    contrast: u32,
}

/// The store of the portal, in which two apps may share the screen without asking.
struct Store;

#[interface(name = "org.freedesktop.impl.portal.PermissionStore")]
impl Store {
    fn list(&self, _table: &str) -> Vec<&str> {
        vec!["1", "2"]
    }

    fn lookup(&self, _table: &str, id: &str) -> (HashMap<&str, Vec<&str>>, Value<'static>) {
        let text = |all: [&str; 5]| <(String, String, String, String, String)>::from(all.map(str::to_owned));
        let display = text(["display", "Dell", "U2720Q", "", "DP-1"]);
        let window = text(["window", "7", "org.example.Letters", "", ""]);
        let (app, lasts, all) = match id {
            "1" => ("org.example.Paint", 2_u32, vec![display, window]),
            _ => ("org.example.Discs", 1, vec![window]),
        };
        (HashMap::new(), ("dwerg", 3_u32, Value::from((app, lasts, all))).into())
    }
}

const LOOK: &str = "org.freedesktop.appearance";

#[interface(name = "org.freedesktop.portal.Settings")]
impl Portal {
    fn read_all(&self, _groups: Vec<String>) -> HashMap<&str, HashMap<&str, Value<'_>>> {
        HashMap::from([(
            LOOK,
            HashMap::from([("color-scheme", self.style.into()), ("contrast", self.contrast.into())]),
        )])
    }

    fn read_one(&self, group: &str, key: &str) -> fdo::Result<OwnedValue> {
        match (group, key) {
            (LOOK, "color-scheme") => Ok(self.style.into()),
            (LOOK, "contrast") => Ok(self.contrast.into()),
            _ => Err(fdo::Error::Failed("none".into())),
        }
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
fn start(desk: &Desk, folder: &Path, bus: &Bus, system: &str, wanted: &str) -> Child {
    let (binary, wanted) = if let Some(scene) = wanted.strip_prefix("wifi:") {
        ("examples/network", scene)
    } else if let Some(scene) = wanted.strip_prefix("maintenance:") {
        ("examples/maintenance", scene)
    } else if let Some(scene) = wanted.strip_prefix("printing:") {
        ("examples/printing", scene)
    } else {
        wanted.strip_prefix("map:").map_or(("dwerg-settings", wanted), |zone| ("examples/region", zone))
    };
    Command::new(program(binary))
        .arg(wanted)
        .envs((wanted == "about").then_some(("DWERG_STORE_FAKE", "1")))
        .env("XDG_RUNTIME_DIR", desk.dir())
        .env("WAYLAND_DISPLAY", desk.socket())
        .env("XDG_CONFIG_HOME", folder)
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("XDG_DATA_HOME", folder.join("share"))
        .env("XDG_DATA_DIRS", without_programs(folder))
        .env("ND_APP_DATA_DIR", folder.join("data"))
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("DBUS_SYSTEM_BUS_ADDRESS", system)
        .env("LANG", "en_US.UTF-8")
        .env("LP_NATIVE_VECTOR_WIDTH", "128")
        .env_remove("DISPLAY")
        .spawn()
        .unwrap()
}

/// What the machine has for all programs, except the apps, which are others on each machine.
fn without_programs(folder: &Path) -> PathBuf {
    let shared = folder.join("shared");
    // It is there when the app starts for a second time.
    if fs::create_dir(&shared).is_ok() {
        for one in
            fs::read_dir("/usr/share").unwrap().map(Result::unwrap).filter(|one| one.file_name() != "applications")
        {
            symlink(one.path(), shared.join(one.file_name())).unwrap();
        }
    }
    shared
}

/// Three installed apps.
fn programs(folder: &Path) {
    fs::create_dir_all(folder.join("share/applications")).unwrap();
    for (name, icon) in [("Letters", "text-editor"), ("Discs", "folder"), ("Paint", "applications-graphics")] {
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\nIcon={icon}\n");
        fs::write(folder.join(format!("share/applications/org.example.{name}.desktop")), text).unwrap();
    }
}

struct Settings {
    desk: Desk,
    app: Child,
    file: PathBuf,
    folder: tempfile::TempDir,
    _portal: Connection,
    bus: Bus,
    fprintd: Fprintd,
}

impl Settings {
    /// Opens the app on a page, in a style.
    fn open(page: &str, style: &str, text: &str) -> Self {
        Self::open_at(DESKTOP, page, style, text)
    }

    fn open_at(desktop: &str, page: &str, style: &str, text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        Self::with(Desk::start(&[desktop]), folder, Fprintd::start("", 0, &[]), 0, page, style, text)
    }

    /// The same on a compositor that follows the file, as in a session.
    fn open_on(desktops: &[&str], page: &str, style: &str, text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let desk = Desk::start(desktops);
        symlink(desk.dir(), folder.path().join("dwerg")).unwrap();
        Self::with(desk, folder, Fprintd::start("", 0, &[]), 0, page, style, text)
    }

    /// The page of the fingerprints, on a desktop that wants more contrast or not.
    fn open_with_reader(desktop: &str, fprintd: Fprintd, contrast: u32, style: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        Self::with(Desk::start(&[desktop]), folder, fprintd, contrast, "fingerprint", style, "")
    }

    /// The app on a machine with networks, Bluetooth and sound.
    fn open_on_machine(desktop: &str, machine: &Fake, page: &str, style: &str) -> (Self, PipeWire) {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let desk = Desk::start(&[desktop]);
        let pipewire = PipeWire::start(desk.dir());
        // The app has one bus of the system, which is the machine's here.
        let mut fprintd = Fprintd::start("", 0, &[]);
        fprintd.address.clone_from(&machine.address);
        (Self::with(desk, folder, fprintd, 0, page, style, ""), pipewire)
    }

    fn with(
        desk: Desk,
        folder: tempfile::TempDir,
        fprintd: Fprintd,
        contrast: u32,
        page: &str,
        style: &str,
        text: &str,
    ) -> Self {
        let path = |name: &str| folder.path().join(name);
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
        let portal = portal.serve_at(
            "/org/freedesktop/portal/desktop",
            Portal { style: if style == "dark" { 1 } else { 2 }, contrast },
        );
        let portal = portal.unwrap().name("org.freedesktop.impl.portal.PermissionStore").unwrap();
        let portal = portal.serve_at("/org/freedesktop/impl/portal/PermissionStore", Store);
        let portal = block_on(portal.unwrap().build()).unwrap();
        let app = start(&desk, folder.path(), &bus, &fprintd.address, page);
        let file = path("dwerg/settings.toml");
        let settings = Self { desk, app, file, folder, _portal: portal, bus, fprintd };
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

    /// Takes what is at a place to another, and lets it go there.
    fn drag(&self, from: [f64; 2], to: [f64; 2]) {
        let point = |at: [f64; 2]| self.desk.control(&control::Command::Pointer { x: at[0], y: at[1] });
        point(from);
        self.desk.control(&control::Command::Button { code: LEFT, pressed: true });
        for step in 1..=10 {
            let share = f64::from(step) / 10.;
            point([0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * share));
            self.picture();
        }
        self.desk.control(&control::Command::Button { code: LEFT, pressed: false });
        point([1., 1.]);
    }

    /// Another start of the app.
    fn start(&self, wanted: &str) -> Child {
        start(&self.desk, self.folder.path(), &self.bus, &self.fprintd.address, wanted)
    }

    /// The same once the scroll bars of the page and the sidebar are gone, in a window 1040 wide. They fade by the
    /// real clock, some time after the pointer or what they scroll has moved. Only a picture at rest tells: before that
    /// a bar may be still to come.
    fn without_its_scroll_bar(&self) -> Image {
        let mut picture = self.desk.capture(1);
        self.desk.until("the scroll bars are gone", |_| {
            picture = self.picture();
            let same = |a, b, end| (110..end).step_by(20).all(|y| picture.at(a, y) == picture.at(b, y));
            // At its lower end the sidebar fades out, not all columns alike.
            same(1034, 1020, picture.height) && same(235, 240, picture.height - 60)
        });
        picture
    }

    fn sample(&self, page: &str) -> Image {
        if page == "screensaver" {
            self.desk.until("the ASCII preview shows its lettering", |_| {
                let frame = self.desk.capture(1);
                let centre = if frame.width > 740 { (frame.width + 244) / 2 } else { frame.width / 2 };
                (105..220).any(|y| {
                    (centre - 85..centre + 85).any(|x| {
                        let [r, _, b, _] = frame.at(x, y);
                        b > 100 && b.saturating_sub(r) > 20
                    })
                })
            });
        }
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

struct RegionalClock;

#[interface(name = "org.freedesktop.timedate1")]
impl RegionalClock {
    #[zbus(property)]
    fn timezone(&self) -> &str {
        "Atlantic/Canary"
    }
    #[zbus(property, name = "NTP")]
    fn ntp(&self) -> bool {
        true
    }
    #[zbus(property, name = "CanNTP")]
    fn can_ntp(&self) -> bool {
        true
    }
}

struct RegionalLanguage(std::sync::mpsc::Sender<()>);

#[interface(name = "org.freedesktop.locale1")]
impl RegionalLanguage {
    #[zbus(property)]
    fn locale(&self) -> Vec<&str> {
        let _ = self.0.send(());
        vec!["LANG=en_GB.UTF-8", "LC_TIME=es_ES.UTF-8"]
    }
}

fn key(app: &Settings, code: u32) {
    for pressed in [true, false] {
        app.desk.control(&control::Command::Key { code, pressed });
    }
    app.desk.settle();
}

#[test]
fn region_pictures() {
    let (read, ready) = std::sync::mpsc::channel();
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    let system = Fprintd::start("", 0, &[]);
    let builder = connection::Builder::address(&*system.address)
        .unwrap()
        .serve_at("/org/freedesktop/timedate1", RegionalClock)
        .unwrap()
        .serve_at("/org/freedesktop/locale1", RegionalLanguage(read))
        .unwrap()
        .name("org.freedesktop.timedate1")
        .unwrap()
        .name("org.freedesktop.locale1")
        .unwrap();
    let _services = block_on(builder.build()).unwrap();
    let desk = Desk::start(&["1040x960"]);
    let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
    desk.control(&control::Command::Settings { toml: toml.into() });
    let page = Settings::with(desk, folder, system, 0, "region", "light", "");
    page.desk.until("Settings read the system clock and language", |_| ready.try_recv().is_ok());
    page.desk.settle();
    golden!("settings/region", "page", page.without_its_scroll_bar());
    page.press([528., 190.]);
    // Leave out the clock below the map, which shows the current minute.
    golden!("settings/region", "in-settings", page.without_its_scroll_bar().part((244, 0, 796, 448)));
    key(&page, crate::stage::TAB);
    golden!("settings/region", "map-focus", page.without_its_scroll_bar().part((244, 0, 796, 448)));
}

#[test]
fn unavailable_settings_services() {
    for (page, group) in [("region", "settings/region"), ("users", "settings/users")] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let desk = Desk::start(&["1040x960"]);
        let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
        desk.control(&control::Command::Settings { toml: toml.into() });
        let app = Settings::with(desk, folder, Fprintd::start("", 0, &[]), 0, page, "light", "motion.reduced = true");
        std::thread::sleep(Duration::from_millis(650));
        golden!(group, "unavailable", app.without_its_scroll_bar());
    }
}

#[test]
fn sidebar_at_760() {
    let page = Settings::open_at("1040x760", "about", "light", "motion.reduced = true");
    golden!("settings/about", "sidebar", page.picture().part((0, 0, 244, 760)));
    // Tab reaches the list at the page that is open, and the arrows move the scroll view to the first row and back. Look for
    // the long blue edge of the focused row, clear of the pane's own outline.
    let lit = |image: &Image, mut rows: std::ops::Range<u32>| {
        rows.any(|y| {
            (60..180).step_by(10).all(|x| {
                let [r, _, b, _] = image.at(x, y);
                b.saturating_sub(r) > 35
            })
        })
    };
    let mut frames = vec![page.picture().part((0, 0, 244, 760))];
    for (at, rows) in [(crate::stage::TAB, 712..754), (crate::stage::UP, 56..98), (crate::stage::DOWN, 712..754)] {
        // At the last row an arrow changes nothing more.
        let is_there = (0..32).any(|_| {
            key(&page, at);
            let image = page.picture().part((0, 0, 244, 760));
            let ends = at == crate::stage::TAB || frames.last().is_some_and(|before| before.pixels == image.pixels);
            let is_there = ends && lit(&image, rows.clone());
            frames.push(image);
            is_there
        });
        if !is_there {
            let file = dwerg_test::root().join("artifacts/golden/sidebar-tabs.png");
            golden::write(&file, &Image::row(&frames)).unwrap();
            panic!("the focus outline never came to the rows at {rows:?}");
        }
        if at == crate::stage::UP {
            golden!("settings/about", "sidebar-focus", page.without_its_scroll_bar().part((0, 0, 244, 760)));
        }
    }
}

#[test]
fn region_pictures_map() {
    for scheme in ["light", "dark"] {
        for width in [360, 600, 900] {
            let size = format!("{width}x{}", width / 2 + 222);
            let app = Settings::open_at(&size, "map:Atlantic/Canary", scheme, "");
            golden!("settings/region", &format!("map-{scheme}-{width}"), app.picture());
        }
    }
    for (name, zone) in [("west", "Pacific/Fiji"), ("east", "Pacific/Pago_Pago"), ("search", "search")] {
        let app = Settings::open_at("600x522", &format!("map:{zone}"), "light", "");
        golden!("settings/region", name, app.picture());
    }
}

#[test]
fn its_pages_look_like_the_desktop_they_are_of() {
    let group = |page: &str| if page == "power" { "settings/power" } else { "3G" };
    let text = "[appearance]\nblur = 0.6\nwallpaper = \"Hills.png\"\nwallpaper-dark = \"Hills at Night.png\"\n[tiling]\ngap = 8.0\n[power]\nscreen-off = 600\n";
    let mut wrong = Vec::new();
    for style in ["light", "dark"] {
        for page in ["appearance", "windows", "power", "screensaver"] {
            let app = Settings::open(page, style, text);
            let name = format!("settings-{page}-{style}");
            wrong.extend(golden::check(group(page), &name, &app.sample(page)).err());
        }
        for page in ["appearance", "power", "screensaver"] {
            let app = Settings::open_at("480x760", page, style, text);
            wrong.extend(
                golden::check(group(page), &format!("settings-{page}-narrow-{style}"), &app.sample(page)).err(),
            );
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
        ("wallpaper", "light", 0, 580.),
        ("font", "dark", 5, 527.),
        ("icons", "light", 10, 507.),
        ("cursor", "dark", 10, 562.),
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
fn the_shortcuts_are_a_list_with_a_page_for_each() {
    let text = "[keys]\nclose = ['Alt+F4', 'Super+l']\n[[keys.command]]\nname = 'Terminal'\ncommand = 'foot'\nshortcut = 'Super+Return'\n";
    let mut wrong = Vec::new();
    for (name, desktop, key, style, press) in [
        ("list", DESKTOP, "keys.command", "light", None),
        ("lost", DESKTOP, "keys.lock", "dark", None),
        ("narrow", "480x760", "keys.close", "light", None),
        ("one", DESKTOP, "keys.close", "light", Some(CLOSE_WINDOW)),
        ("own", DESKTOP, "keys.command", "dark", Some(TERMINAL)),
    ] {
        let app = Settings::open_at(desktop, key, style, text);
        // The mark goes by the real clock.
        std::thread::sleep(Duration::from_secs(2));
        app.picture();
        if let Some(at) = press {
            app.press(at);
            app.picture();
        }
        let picture = if desktop == DESKTOP { app.without_its_scroll_bar() } else { app.picture() };
        wrong.extend(golden::check("3G", &format!("settings-shortcuts-{name}"), &picture).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_bar_the_dock_and_the_workspaces_have_their_pages() {
    const NARROW: &str = "420x760";
    let text = format!(
        "{WALLPAPERS}[dock]\npinned = ['org.example.Letters', 'org.example.Discs', 'org.example.Gone']\n\
         [workspaces]\nnames = ['Web', 'Mail', 'Code', 'Notes', 'Music', 'Photos', 'Games', 'Films', 'Other']\n"
    );
    let mut wrong = Vec::new();
    for (name, desktop, wanted, style, press) in [
        ("light", DESKTOP, "bar", "light", None),
        ("dark", DESKTOP, "bar", "dark", None),
        ("narrow", NARROW, "bar", "dark", None),
        ("tiles", DESKTOP, "quick-settings.tiles", "light", Some([600., 733.])),
        ("names", DESKTOP, "workspaces.names", "light", Some([600., 189.])),
        ("cider", DESKTOP, "cider", "light", None),
        ("cider-narrow", NARROW, "cider", "dark", None),
        ("apps", DESKTOP, "dock.pinned", "dark", Some([600., 733.])),
        ("apps-narrow", NARROW, "dock.pinned", "light", Some([200., 725.])),
    ] {
        let folder = tempfile::tempdir().unwrap();
        for sub in ["dwerg", "share/applications"] {
            fs::create_dir_all(folder.path().join(sub)).unwrap();
        }
        programs(folder.path());
        let app = Settings::with(Desk::start(&[desktop]), folder, Fprintd::start("", 0, &[]), 0, wanted, style, &text);
        app.picture();
        if wanted != "bar" {
            // The mark goes by the real clock.
            std::thread::sleep(Duration::from_secs(2));
            app.picture();
        }
        if let Some(at) = press {
            app.press(at);
            app.picture();
        }
        let picture = if desktop == DESKTOP { app.without_its_scroll_bar() } else { app.picture() };
        wrong.extend(golden::check("3G", &format!("settings-bar-{name}"), &picture).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The clock in the bar of the page, the free room after the first items, and the shelf of the hidden ones.
const CLOCK: [f64; 2] = [642., 134.];
const FREE: [f64; 2] = [520., 134.];
const SHELF: [f64; 2] = [642., 213.];

#[test]
fn items_of_the_bar_are_dragged_and_have_a_menu() {
    let app = Settings::open("bar", "light", WALLPAPERS);
    app.picture();
    app.press(CLOCK);
    // The press brings the scroll bar back.
    app.picture();
    let mut wrong: Vec<_> =
        golden::check("3G", "settings-bar-item", &app.without_its_scroll_bar()).err().into_iter().collect();
    // Beside the menu, which goes.
    app.press([1000., 400.]);
    app.picture();
    let has = |text: &str| fs::read_to_string(&app.file).unwrap().contains(text);
    app.drag(CLOCK, FREE);
    let is_at_start = || has("left = [\"workspaces\", \"live\", \"clock\"]") && has("center = []");
    app.desk.until("the clock is at the start", |_| is_at_start());
    // It is the third one there.
    app.drag([480., 134.], SHELF);
    app.desk.until("the clock is hidden", |_| has("left = [\"workspaces\", \"live\"]"));
    app.picture();
    wrong.extend(golden::check("3G", "settings-bar-hidden", &app.without_its_scroll_bar()).err());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn layouts_and_options_have_the_names_of_xkb() {
    let text = "[keyboard]\nlayouts = ['es', 'us(intl)']\noptions = ['caps:escape']\n";
    let mut wrong = Vec::new();
    for (name, desktop, style, press) in [
        ("page", DESKTOP, "light", None),
        ("layouts", DESKTOP, "light", Some(LAYOUTS)),
        ("options", DESKTOP, "dark", Some(OPTIONS)),
    ] {
        let app = Settings::open_at(desktop, "keyboard", style, text);
        app.picture();
        if let Some(at) = press {
            app.press(at);
            app.picture();
        }
        wrong.extend(golden::check("3G", &format!("settings-keyboard-{name}"), &app.without_its_scroll_bar()).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The row of the first rule, on a page that was asked for the rules.
const RULE: [f64; 2] = [600., 577.];

#[test]
fn layouts_buttons_and_rules_are_seen_as_they_are() {
    let text = "[appearance]\nwallpaper = \"Hills.png\"\nwallpaper-dark = \"Hills at Night.png\"\n[tiling]\nlayout = 'scrolling'\n[windows]\nbuttons = ['minimise', 'close']\n[[windows.rule]]\napp = 'org.example.Letters'\nworkspace = 2\nstate = 'maximised'\n[[windows.rule]]\napp = '*'\ntitle = 'Mail*'\nfloating = true\n[[windows.rule]]\napp = 'paint'\non-top = true\n";
    let mut wrong = Vec::new();
    for (name, desktop, wanted, style, press) in [
        ("buttons", DESKTOP, "windows", "light", None),
        ("narrow", "480x760", "windows", "dark", None),
        ("rules", DESKTOP, "windows.rule", "light", None),
        ("rule", DESKTOP, "windows.rule", "dark", Some(RULE)),
        ("rule-app", DESKTOP, "windows.rule", "light", Some([RULE[0], RULE[1] + 110.])),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        programs(folder.path());
        let app = Settings::with(Desk::start(&[desktop]), folder, Fprintd::start("", 0, &[]), 0, wanted, style, text);
        // The mark goes by the real clock.
        std::thread::sleep(Duration::from_secs(2));
        app.picture();
        if let Some(at) = press {
            app.press(at);
            app.picture();
        }
        let picture = if desktop == DESKTOP { app.without_its_scroll_bar() } else { app.picture() };
        wrong.extend(golden::check("3G", &format!("settings-windows-{name}"), &picture).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_gesture_is_seen_above_its_row() {
    let runs = "[gestures]\nthree-vertical = 'lock'\n";
    let mut wrong = Vec::new();
    for (name, desktop, wanted, style, text, over) in [
        ("light", DESKTOP, "gestures.three-vertical", "light", "", None),
        ("dark", DESKTOP, "gestures.three-horizontal", "dark", "", None),
        ("narrow", "480x760", "gestures.three-vertical", "dark", "", None),
        ("runs", DESKTOP, "gestures.three-vertical", "light", runs, None),
        ("workspaces", DESKTOP, "gestures.four-horizontal", "light", "[touchpad]\nnatural-scroll = false\n", None),
        ("pinch", DESKTOP, "gestures.four-pinch", "dark", "[gestures]\nfour-pinch = 'overview'\n", None),
        ("pointed-at", DESKTOP, "gestures.four-horizontal", "light", "", Some([600., 568.])),
    ] {
        let text = format!("{WALLPAPERS}{text}");
        let app = Settings::open_at(desktop, wanted, style, &text);
        app.picture();
        if let Some([x, y]) = over {
            app.desk.control(&control::Command::Pointer { x, y });
            app.picture();
        }
        if name == "pinch" {
            // Its row is far below the picture.
            app.desk.control(&control::Command::Pointer { x: 300., y: 400. });
            for y in [-12_000, 1200] {
                app.desk.control(&control::Command::Wheel { x: 0, y });
                app.picture();
            }
            app.desk.control(&control::Command::Pointer { x: 1., y: 1. });
        }
        // The mark goes, and the pointer rests, by the real clock.
        std::thread::sleep(Duration::from_secs(2));
        let picture = if desktop == DESKTOP { app.without_its_scroll_bar() } else { app.picture() };
        wrong.extend(golden::check("3G", &format!("settings-gestures-{name}"), &picture).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_press_on_the_dot_does_not_press_its_row() {
    let text = "[keyboard]\nrepeat = false\n";
    let app = Settings::open("keyboard", "light", text);
    let before = app.picture();
    app.press(REPEAT_DOT);
    app.desk.until("the menu is open", |_| app.desk.capture(1).pixels != before.pixels);
    app.picture();
    // The app writes on a thread of its own.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(fs::read_to_string(&app.file).unwrap(), text);
}

#[test]
fn the_dot_beside_a_label_has_a_menu_with_the_way_back() {
    let app = Settings::open("power", "light", "# mine\n[power]\nscreen-off = 600\n");
    app.picture();
    app.press(DOT);
    app.picture();
    golden::check("settings/power", "settings-dot-menu", &app.without_its_scroll_bar()).unwrap();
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

/// A mode, and a display that does not take it.
const MODE: &str = "1024x768";
const REFUSES: &str = "1040x760+drops=1024x768";

/// Has another mode on the page of the displays, up to the button that applies it.
fn with_another_mode(app: &Settings) {
    app.picture();
    app.press([870., 134.]);
    app.picture();
    for code in [DOWN, ENTER] {
        for pressed in [true, false] {
            app.desk.control(&control::Command::Key { code, pressed });
        }
    }
}

/// Waits by the real clock and asks nothing of the desktop, whose display may be dark.
fn until_the_file(app: &Settings, what: &str, is: impl Fn(&str) -> bool) {
    let start = Instant::now();
    while !is(&fs::read_to_string(&app.file).unwrap()) {
        assert!(start.elapsed() < Duration::from_secs(40), "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_displays_are_shown_as_they_stand() {
    let text = "[appearance]\nwallpaper = \"Hills.png\"\n[[display]]\nconnector = \"HEADLESS-2\"\nscale = 1.25\n";
    let mut wrong = Vec::new();
    for (size, name, style) in [
        ("1040x760", "", "light"),
        ("1040x760", "", "dark"),
        ("480x760", "-narrow", "light"),
        ("480x760", "-narrow", "dark"),
    ] {
        let app = Settings::open_on(&[size, "1280x800"], "displays", style, text);
        wrong.extend(golden::check("3G", &format!("settings-displays{name}-{style}"), &app.picture()).err());
    }
    let app = Settings::open("displays", "light", "");
    with_another_mode(&app);
    wrong.extend(golden::check("3G", "settings-displays-apply", &app.picture()).err());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_mode_that_the_display_refuses_goes_back_by_itself() {
    let mine = "# mine\n[power]\nscreen-off = 600\n";
    let app = Settings::open_on(&[REFUSES], "displays", "light", mine);
    with_another_mode(&app);
    let plain = app.picture().at(300, 700);
    app.press(APPLY);
    until_the_file(&app, "the mode is written", |text| text.contains(MODE));
    let start = Instant::now();
    app.desk.until("it asks over the dimmed window", |_| app.desk.capture(1).at(300, 700) != plain);
    until_the_file(&app, "it goes back", |text| text == mine);
    assert!(start.elapsed() > Duration::from_secs(12), "it goes back after {:?}", start.elapsed());
}

#[test]
fn a_window_that_closes_takes_the_displays_back() {
    let app = Settings::open_on(&[REFUSES], "displays", "light", "");
    with_another_mode(&app);
    app.picture();
    app.press(APPLY);
    until_the_file(&app, "the mode is written", |text| text.contains(MODE));
    let start = Instant::now();
    app.desk.until("the window is asked to close", |_| {
        app.press(CLOSE);
        !fs::read_to_string(&app.file).unwrap().contains(MODE)
    });
    assert!(start.elapsed() < Duration::from_secs(12), "it waited for its time");
}

/// The button that adds a finger on that desktop and on a narrow one, and the first finger in its menu.
const ADD: [f64; 2] = [893., 133.];
const FIRST: [f64; 2] = [30., 25.];
const APPLE: &str = "Apple secure enclave fingerprint sensor";

#[test]
fn a_finger_that_is_added_fills_the_drawing() {
    let mut wrong = Vec::new();
    for (name, reader, desktop, contrast, style) in [
        ("light", APPLE, DESKTOP, 0, "light"),
        ("dark", APPLE, DESKTOP, 0, "dark"),
        ("contrast", APPLE, DESKTOP, 1, "light"),
        ("generic", "A Reader", DESKTOP, 0, "light"),
    ] {
        let app = Settings::open_with_reader(desktop, Fprintd::start(reader, 8, &[]), contrast, style);
        let mut take = |what: &str| {
            let picture = app.without_its_scroll_bar();
            wrong.extend(golden::check("3G", &format!("settings-finger-{what}-{name}"), &picture).err());
        };
        take("page");
        app.press(ADD);
        app.picture();
        app.press([ADD[0] + FIRST[0], ADD[1] + FIRST[1]]);
        app.desk.until("the reader waits", |_| app.fprintd.state().adds.is_some());
        for _ in 0..5 {
            app.fprintd.says("enroll-stage-passed", false);
        }
        // The ink goes by the real clock.
        std::thread::sleep(Duration::from_millis(1500));
        take("partial");
        if name == "generic" {
            app.fprintd.says("enroll-data-full", true);
            std::thread::sleep(Duration::from_millis(500));
            take("full");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_networks_devices_and_sound_of_the_machine_have_their_pages() {
    let mut wrong = Vec::new();
    for (page, desktop, style) in [
        ("network", DESKTOP, "light"),
        ("network", DESKTOP, "dark"),
        ("network", "480x760", "light"),
        ("bluetooth", DESKTOP, "light"),
        ("bluetooth", DESKTOP, "dark"),
        ("bluetooth", "480x760", "light"),
        ("sound", DESKTOP, "light"),
        ("sound", "480x760", "dark"),
    ] {
        let machine = laptop();
        machine.wired(100);
        machine.stranger(7, Some("Kitchen Speaker"));
        machine.stranger(8, Some("Travel Keyboard"));
        let (app, _pipewire) = Settings::open_on_machine(desktop, &machine, page, style);
        app.desk.until("the services have told of it", |_| {
            // The first switch or slider of the page is on.
            let now = app.desk.capture(1);
            let first = &now.pixels[now.width as usize * 100 * 4..now.width as usize * 240 * 4];
            first.as_chunks::<4>().0.iter().any(|pixel| pixel[..3] == ACCENT)
        });
        // The rest is told of right after it, which no frame waits for.
        std::thread::sleep(Duration::from_millis(700));
        let narrow = if desktop == DESKTOP { "" } else { "-narrow" };
        let mut take = |name: &str, picture: &Image| wrong.extend(golden::check("3G", name, picture).err());
        take(&format!("settings-{page}{narrow}-{style}"), &app.picture());
        if (page, desktop, style) == ("network", DESKTOP, "light") {
            app.press(LIGHTHOUSE);
            take("settings-network-password", &app.without_its_scroll_bar());
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_device_that_is_paired_asks_the_user_in_its_row() {
    let mut wrong = Vec::new();
    for (name, asks, style) in [("confirm", Asks::Confirm(42_317), "light"), ("pin", Asks::Pin, "dark")] {
        let machine = laptop();
        machine.stranger(7, Some("Kitchen Speaker"));
        machine.pairs(&[asks], None);
        let (app, _pipewire) = Settings::open_on_machine(DESKTOP, &machine, "bluetooth", style);
        std::thread::sleep(Duration::from_secs(3));
        app.picture();
        app.press(PAIR);
        std::thread::sleep(Duration::from_secs(1));
        wrong.extend(golden::check("3G", &format!("settings-bluetooth-{name}-{style}"), &app.picture()).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_pages_of_the_system_have_what_is_theirs() {
    let text = "[privacy]\nallowed-programs = ['/usr/bin/wl-paste']\n[apps.'org.example.Paint']\nnotifications = 'list'\n\
                [workspaces]\ncount = 5\ndisplays = 'separate'\nnames = ['Web', 'Mail']\n\
                [[workspaces.pin]]\nworkspace = 2\noutput = 'DP-1'\n[[workspaces.layout]]\nworkspace = 3\nlayout = 'dwindle'\n";
    let mut wrong = Vec::new();
    for (page, desktop, style, press) in [
        ("privacy", DESKTOP, "light", None),
        ("privacy", "480x760", "dark", None),
        ("notifications", DESKTOP, "light", None),
        ("workspaces", DESKTOP, "light", None),
        ("workspaces", DESKTOP, "light", Some(("displays", [600., 299.]))),
        ("workspaces", DESKTOP, "dark", Some(("layouts", [600., 354.]))),
        ("apps", DESKTOP, "light", None),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        programs(folder.path());
        let app = Settings::with(Desk::start(&[desktop]), folder, Fprintd::start("", 0, &[]), 0, page, style, text);
        // The apps are read by a thread, which no frame waits for.
        std::thread::sleep(Duration::from_secs(1));
        let mut more = if desktop == DESKTOP { String::new() } else { "-narrow".into() };
        if let Some((name, at)) = press {
            app.picture();
            app.press(at);
            more = format!("-{name}");
        }
        wrong.extend(golden::check("3G", &format!("settings-{page}{more}-{style}"), &app.picture()).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The app is asked for the group before PolyDrop runs.
#[test]
fn nearby_sharing_is_come_to_once_polydrop_runs() {
    let mut wrong = Vec::new();
    for (desktop, style, more) in [(DESKTOP, "light", ""), ("480x760", "dark", "-narrow")] {
        let app = Settings::open_at(desktop, "nearby-sharing", style, "");
        app.picture();
        let polydrop = block_on(async { PolyDrop::new(app.bus.connect().await).await });
        block_on(polydrop.is(|mock| mock.is_on = [false, true]));
        let before = app.desk.capture(1);
        block_on(polydrop.runs());
        app.desk.until("the group is there", |_| app.desk.capture(1) != before);
        // The mark on the group goes by the real clock.
        let begin = Instant::now();
        wrong.extend(loop {
            let picture = if desktop == DESKTOP { app.without_its_scroll_bar() } else { app.picture() };
            let looks = golden::check("3G", &format!("settings-nearby{more}-{style}"), &picture);
            if looks.is_ok() || begin.elapsed() > patience() {
                break looks.err();
            }
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_plugins_page_controls_an_installed_panel_plugin() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    let data = folder.path().join("share");
    assert!(
        Command::new(program("dwerg-plugin"))
            .env("XDG_DATA_HOME", &data)
            .arg("install")
            .arg(dwerg_test::root().join("plugins/greeting").canonicalize().unwrap())
            .status()
            .unwrap()
            .success()
    );
    let active = data.join("dwerg/plugins/greeting/enabled");
    let app = Settings::with(Desk::start(&[DESKTOP]), folder, Fprintd::start("", 0, &[]), 0, "plugins", "dark", "");
    let switch = |enabled: bool| {
        app.desk.until("the switch reflects the installed plugin", |_| {
            let frame = app.desk.capture(1);
            let white = |x| frame.at(x, 148)[0] > 170;
            white(853) == enabled && white(832) != enabled
        });
    };
    switch(false);
    assert!(!active.exists());
    for enabled in [true, false] {
        app.press([841., 148.]);
        app.desk.until("the plugin marker changes", |_| active.exists() == enabled);
        switch(enabled);
    }
}

#[test]
fn the_plugins_page_selects_a_layout_and_restores_the_builtin() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    let data = folder.path().join("share");
    let source = dwerg_test::root().join("plugins/balanced").canonicalize().unwrap();
    for (action, value) in [("install", source.to_str().unwrap()), ("enable", "balanced")] {
        assert!(
            Command::new(program("dwerg-plugin"))
                .env("XDG_DATA_HOME", &data)
                .args([action, value])
                .status()
                .unwrap()
                .success()
        );
    }
    let app = Settings::with(Desk::start(&[DESKTOP]), folder, Fprintd::start("", 0, &[]), 0, "plugins", "dark", "");
    app.desk.until("the enabled Balanced plugin is listed", |_| {
        let frame = app.desk.capture(1);
        frame.at(853, 148)[0] > 170 && frame.at(832, 148)[0] < 170
    });
    for (arrow, chosen) in [(DOWN, true), (crate::stage::UP, false)] {
        app.press([864., 239.]);
        app.picture();
        for code in [arrow, ENTER] {
            for pressed in [true, false] {
                app.desk.control(&control::Command::Key { code, pressed });
            }
        }
        app.picture();
        until_the_file(&app, "the layout choice is saved", |text| {
            let Ok(file) = toml::from_str::<toml::Table>(text) else { return false };
            let id = file.get("tiling").and_then(|t| t.get("plugin")).and_then(toml::Value::as_str);
            id.unwrap_or_default() == if chosen { "balanced" } else { "" }
        });
    }
}

#[test]
fn accessibility_page_and_its_typing_options() {
    let enabled = "[accessibility]\nzoom=true\nslow-keys=true\nsticky-keys=true\nbounce-keys=true";
    for (name, width, style, text) in [
        ("default", DESKTOP, "dark", ""),
        ("page", "1040x1600", "light", enabled),
        ("compact", "480x760", "dark", enabled),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let desk = Desk::start(&[width]);
        if width != DESKTOP {
            let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
            desk.control(&control::Command::Settings { toml: toml.into() });
        }
        let app = Settings::with(desk, folder, Fprintd::start("", 0, &[]), 0, "accessibility", style, text);
        std::thread::sleep(Duration::from_secs(1));
        golden!("settings/accessibility", name, app.picture());
    }
}

//! The icons of apps, with apps that stand in for real ones on a bus of their own.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    thread::sleep,
    time::Duration,
};

use async_io::block_on;
use dwerg_test::{Image, golden};
use zbus::{
    Connection,
    connection::Builder,
    fdo, interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedValue, Value},
};

use super::{displays::say, reader::Daemon};
use crate::{
    now_playing::listening::{MICROPHONE, record, serve},
    stage::{DOWN, ENTER, ESCAPE, LEFT, LEFT_KEY, MENU, MIDDLE, RIGHT, RIGHT_BUTTON, Scene, Stage, UP, changed},
};

const ITEM: &str = "/StatusNotifierItem";
const LIST: &str = "/MenuBar";
/// The row that is a menu itself.
const STATUS: i32 = 3;
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WHITE: [u8; 4] = [255, 255, 255, 255];
pub const RED: [u8; 4] = [255, 224, 27, 36];
const BLUE: [u8; 4] = [255, 53, 132, 228];

type Heard = Arc<Mutex<Vec<String>>>;
type Pixmaps = Vec<(i32, i32, Vec<u8>)>;

/// A disc in a colour, alpha first as the bus has it.
fn disc(color: [u8; 4]) -> Pixmaps {
    let inside = |x: i32, y: i32| (2 * x - 31).pow(2) + (2 * y - 31).pow(2) < 30 * 30;
    let pixels = (0..32).flat_map(|y| (0..32).map(move |x| if inside(x, y) { color } else { [0; 4] }));
    vec![(32, 32, pixels.flatten().collect())]
}

struct Icon {
    name: String,
    picture: Pixmaps,
    /// Whether a click on it does something, or there is only its menu.
    acts: bool,
    heard: Heard,
}

impl Icon {
    fn hear(&self, what: impl Into<String>) {
        self.heard.lock().unwrap().push(what.into());
    }
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Icon {
    #[zbus(property)]
    fn id(&self) -> &str {
        &self.name
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        &self.name
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmaps {
        self.picture.clone()
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(if self.name == "Legacy" { "/NO_DBUSMENU" } else { LIST })
    }

    fn activate(&self, _x: i32, _y: i32) -> fdo::Result<()> {
        if !self.acts {
            return Err(fdo::Error::UnknownMethod("Activate".into()));
        }
        self.hear("click");
        Ok(())
    }

    fn context_menu(&self, _x: i32, _y: i32) {
        self.hear("context");
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.hear("middle");
    }

    fn provide_xdg_activation_token(&self, token: &str) {
        assert!(!token.is_empty());
        self.hear("token");
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

type Properties = HashMap<&'static str, Value<'static>>;
type Row = (i32, Properties, Vec<Value<'static>>);

fn row(id: i32, properties: &[(&'static str, Value<'static>)], children: Vec<Row>) -> Row {
    (id, properties.iter().cloned().collect(), children.into_iter().map(Value::from).collect())
}

fn plain(id: i32, label: &'static str) -> Row {
    row(id, &[("label", label.into())], Vec::new())
}

/// The rows of every app's menu, or of the one in it.
fn list(of: i32) -> Row {
    let submenu = |id, label: &'static str, rows| {
        row(id, &[("label", label.into()), ("children-display", "submenu".into())], rows)
    };
    let choice = |id, label: &'static str, on: i32| {
        row(id, &[("label", label.into()), ("toggle-type", "radio".into()), ("toggle-state", on.into())], Vec::new())
    };
    let status = submenu(STATUS, "Status", vec![choice(31, "Online", 1), choice(32, "Away", 0)]);
    if of == STATUS {
        return status;
    }
    let checked = [("label", "_Notifications".into()), ("toggle-type", "checkmark".into()), ("toggle-state", 1.into())];
    let hidden = [("label", "Hidden".into()), ("visible", false.into())];
    let grey = [("label", "Update".into()), ("enabled", false.into())];
    let rows = vec![
        plain(1, "Open"),
        row(2, &checked, Vec::new()),
        status,
        row(4, &hidden, Vec::new()),
        row(5, &[("type", "separator".into())], Vec::new()),
        row(6, &grey, Vec::new()),
        plain(7, "Quit"),
    ];
    submenu(0, "", rows)
}

struct List(Heard);

#[interface(name = "com.canonical.dbusmenu")]
impl List {
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Row) {
        (1, list(parent))
    }

    fn event(&self, id: i32, kind: &str, _data: OwnedValue, _time: u32) {
        self.0.lock().unwrap().push(format!("{kind} {id}"));
    }
}

pub struct App {
    bus: Connection,
    heard: Heard,
}

impl App {
    /// Puts an icon into the bar once there is a place for it.
    pub fn join(address: &str, name: &str, color: [u8; 4], acts: bool) -> Self {
        let heard = Heard::default();
        let icon = Icon { name: name.into(), picture: disc(color), acts, heard: heard.clone() };
        let builder = Builder::address(address).unwrap();
        let builder = builder.serve_at(ITEM, icon).unwrap().serve_at(LIST, List(heard.clone())).unwrap();
        let bus = block_on(builder.build()).unwrap();
        let joins = || {
            let path = "/StatusNotifierWatcher";
            block_on(bus.call_method(Some(WATCHER), path, Some(WATCHER), "RegisterStatusNotifierItem", &ITEM)).is_ok()
        };
        assert!(
            (0..300).any(|_| joins() || {
                sleep(Duration::from_millis(100));
                false
            }),
            "no place for icons"
        );
        Self { bus, heard }
    }

    fn becomes(&self, color: [u8; 4]) {
        let icon = block_on(self.bus.object_server().interface::<_, Icon>(ITEM)).unwrap();
        block_on(icon.get_mut()).picture = disc(color);
        block_on(Icon::new_icon(icon.signal_emitter())).unwrap();
    }

    /// What it has heard since the last time, once there is as much as that.
    fn hears(&self, what: &[&str]) {
        for _ in 0..200 {
            if self.heard.lock().unwrap().len() >= what.len() {
                break;
            }
            sleep(Duration::from_millis(50));
        }
        assert_eq!(self.heard(), what);
    }

    fn heard(&self) -> Vec<String> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
}

struct Bar {
    stage: Stage,
    address: String,
    _bus: Daemon,
}

impl Bar {
    fn open(output: &str, settings: &str) -> Self {
        Self::with(output, settings, &[], &["tray=goes"])
    }

    fn with(output: &str, settings: &str, environment: &[&str], machine: &[&str]) -> Self {
        let (bus, address) = Daemon::start();
        let address_is = format!("DBUS_SESSION_BUS_ADDRESS={address}");
        let environment = &[environment, &[&address_is]].concat();
        let stage = Scene { outputs: &[output], settings, environment, machine, ..Scene::default() }.open();
        Self { stage, address, _bus: bus }
    }

    fn join(&self, name: &str, color: [u8; 4], acts: bool) -> App {
        let before = self.stage.drawn();
        let app = App::join(&self.address, name, color, acts);
        self.stage.desk.until("the bar has the icon", |_| self.stage.drawn() != before);
        self.stage.settle();
        app
    }

    fn follow(&self, settings: &str) {
        self.stage.follow(settings);
        self.stage.settle();
    }

    /// Waits for the menu that a click opens, which its app is asked for first.
    fn menu(&self, open: bool) {
        self.stage.desk.until("the menu", |report| {
            report.surfaces.iter().any(|s| matches!(s.name.as_str(), "tray" | "tray-alt") && s.open) == open
        });
        self.stage.settle();
    }

    fn click(&self, x: f64, y: f64, code: u32) {
        self.stage.point(x, y);
        self.stage.click(code);
    }
}

const DARK: &str = "appearance.style = \"dark\"\nappearance.wallpaper = \"#203040\"\n";

/// Where the discs of a colour are in a bar, by their middles.
pub fn discs(bar: &Image, scale: u32, color: [u8; 4]) -> Vec<f64> {
    let [_, r, g, b] = color;
    let y = bar.height / 2;
    let is = |x: u32| (0..3).all(|part| bar.at(x, y)[part].abs_diff([r, g, b][part]) < 12);
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for x in (0..bar.width).filter(|x| is(*x)) {
        match runs.last_mut() {
            Some((_, to)) if x - *to <= 1 => *to = x,
            _ => runs.push((x, x)),
        }
    }
    let wide = runs.into_iter().filter(|(from, to)| to - from >= 12 * scale);
    wide.map(|(from, to)| f64::from(from + to + 1) / f64::from(2 * scale)).collect()
}

#[test]
fn an_icon_without_a_menu_tree_gets_the_context_click_itself() {
    let bar = Bar::open("1280x720", DARK);
    let app = bar.join("Legacy", RED, true);
    let x = discs(&bar.stage.bar(1, 32), 1, RED)[0];
    bar.click(x, 0., RIGHT_BUTTON);
    app.hears(&["context"]);
    bar.menu(false);
}

#[test]
fn a_click_reaches_the_app_and_the_other_button_opens_its_menu() {
    let bar = Bar::open("1280x720", DARK);
    let plain = bar.stage.bar(1, 32);
    let (chat, sync) = (bar.join("Chat", RED, true), bar.join("Sync", WHITE, false));
    let there = bar.stage.bar(1, 32);
    golden!("shell", "tray", there);
    let (at, [_, _, wide, _]) = (discs(&there, 1, RED), changed(&plain, &there));
    assert_eq!((at.len(), wide), (1, 34 + 16), "two icons, a button apart");
    let (chat_at, sync_at) = (at[0], at[0] + 34.);

    bar.click(chat_at, 0., LEFT);
    chat.hears(&["token", "click"]);
    bar.click(chat_at, 0., MIDDLE);
    chat.hears(&["middle"]);
    bar.click(chat_at, 0., RIGHT_BUTTON);
    bar.menu(true);
    chat.hears(&["opened 0"]);
    golden!("shell", "tray-menu", bar.stage.desk.capture(1));
    bar.click(chat_at, 0., LEFT);
    bar.menu(false);
    chat.hears(&["closed 0"]);

    // An app that knows no click has only a menu.
    bar.click(sync_at, 0., LEFT);
    bar.menu(true);
    sync.hears(&["token", "opened 0"]);
    bar.click(chat_at, 0., RIGHT_BUTTON);
    chat.hears(&["opened 0"]);
    sync.hears(&["closed 0"]);
    bar.menu(true);
    bar.stage.key(ESCAPE);
    bar.menu(false);
    chat.hears(&["closed 0"]);

    bar.click(640., 12., LEFT);
    bar.stage.point(chat_at, 12.);
    bar.stage.point(sync_at, 12.);
    assert!(bar.stage.desk.report().surfaces.iter().any(|s| s.open && s.name == "calendar"));
    assert!(chat.heard().is_empty() && sync.heard().is_empty(), "hover sends no activation or menu request");
}

#[test]
fn keys_go_through_a_menu_and_the_one_in_it() {
    let bar = Bar::open("1280x720", DARK);
    let chat = bar.join("Chat", RED, true);
    bar.click(discs(&bar.stage.bar(1, 32), 1, RED)[0], 0., RIGHT_BUTTON);
    bar.menu(true);
    chat.hears(&["opened 0"]);
    for _ in 0..3 {
        bar.stage.key(DOWN);
    }
    let folded = bar.stage.desk.capture(1);
    bar.stage.key(RIGHT);
    chat.hears(&["opened 3"]);
    bar.stage.settle();
    golden!("shell", "tray-menu-unfolded", bar.stage.desk.capture(1));
    bar.stage.key(DOWN);
    bar.stage.key(LEFT_KEY);
    bar.stage.settle();
    assert!(bar.stage.desk.capture(1) == folded, "from a row in it too");
    bar.stage.key(RIGHT);
    chat.hears(&["opened 3"]);
    bar.stage.settle();
    bar.stage.key(DOWN);
    bar.stage.key(DOWN);
    bar.stage.key(ENTER);
    bar.menu(false);
    bar.stage.settle();
    let mut heard = chat.heard();
    heard.sort();
    assert_eq!(heard, ["clicked 32", "closed 0", "token"]);
}

#[test]
fn what_is_too_much_for_the_bar_is_in_a_menu() {
    let bar = Bar::open("1280x720", DARK);
    let apps: Vec<_> = (b'a'..=b'g').map(|name| bar.join(&format!("App {}", name as char), RED, true)).collect();
    let icons = || discs(&bar.stage.bar(1, 32), 1, RED);
    let there = icons();
    assert_eq!(there.len(), 5);
    golden!("shell", "tray-more", bar.stage.bar(1, 32));
    let more = there[0] - 34.;
    bar.click(more, 0., LEFT);
    bar.menu(true);
    golden!("shell", "tray-more-open", bar.stage.desk.capture(1));
    bar.stage.key(DOWN);
    bar.stage.key(ENTER);
    apps[5].hears(&["token", "click"]);
    bar.menu(false);
    bar.click(more, 0., LEFT);
    bar.menu(true);
    bar.stage.key(UP);
    bar.stage.key(MENU);
    apps[6].hears(&["opened 0"]);
    bar.menu(true);
    bar.stage.key(ESCAPE);
    bar.menu(false);

    bar.click(there[0], 0., RIGHT_BUTTON);
    bar.menu(true);
    bar.stage.point(more, 12.);
    bar.stage.desk.until("More Icons takes over from the app menu", |report| {
        report.surfaces.iter().any(|s| s.name == "tray-alt" && s.open)
    });
    bar.stage.key(ESCAPE);
    bar.menu(false);

    bar.click(640., 12., LEFT);
    for x in [more, 640.] {
        bar.stage.desk.control(&dwerg_comp::control::Command::Pointer { x, y: 12. });
    }
    bar.stage.settle();
    assert!(bar.stage.desk.report().surfaces.iter().any(|s| s.name == "calendar" && s.open));
    bar.stage.key(ESCAPE);

    bar.follow(&format!("{DARK}bar.tray-max = 7"));
    assert_eq!(icons().len(), 7);
    bar.follow(&format!("{DARK}bar.tray = \"menu\""));
    assert_eq!(icons().len(), 0);
    let menu = bar.stage.bar(1, 32);
    bar.follow(&format!("{DARK}bar.tray = \"off\""));
    let [_, _, wide, _] = changed(&menu, &bar.stage.bar(1, 32));
    assert!(wide > 0, "the button for the menu is gone too");
    let has_place = || {
        let bus = zbus::fdo::DBusProxy::new(&apps[0].bus);
        block_on(async { bus.await.unwrap().name_has_owner(WATCHER.try_into().unwrap()).await.unwrap() })
    };
    bar.stage.desk.until("apps have no place for icons", |_| !has_place());
}

#[test]
fn no_icon_is_under_the_notch() {
    let bar = Bar::open("3024x1964@120*2+notch=368x63", &format!("{DARK}bar.tray-max = 20"));
    let empty = bar.stage.bar(1, 74);
    let mut apps = Vec::new();
    for count in 0..=12 {
        let now = bar.stage.bar(1, 74);
        for x in 659 * 2..853 * 2 {
            assert!((0..74).all(|y| now.at(x, y) == empty.at(x, y)), "{count} icons and something at {x}");
        }
        assert_eq!(discs(&now, 2, RED).len(), count);
        if count == 12 {
            golden!("shell", "tray-notch", now);
        } else {
            apps.push(bar.join(&format!("App {count:02}"), RED, true));
        }
    }
}

#[test]
fn icons_that_have_no_room_go_into_the_menu_and_come_back() {
    let settings = format!("{DARK}bar = {{ tray-max = 20, right = [\"tray\", \"status\"] }}");
    let bar = Bar::open("640x480", &settings);
    let icons = || discs(&bar.stage.bar(1, 32), 1, RED);
    let mut apps: Vec<_> = (0..8).map(|name| bar.join(&format!("App {name}"), RED, true)).collect();
    let there = icons();
    assert!((2..8).contains(&there.len()), "{there:?}");
    golden!("shell", "tray-narrow", bar.stage.bar(1, 32));
    while apps.len() > 2 {
        let before = bar.stage.drawn();
        drop(apps.pop());
        bar.stage.desk.until("the icon is gone", |_| bar.stage.drawn() != before || apps.len() >= there.len());
        bar.stage.settle();
    }
    assert_eq!(icons().len(), 2);
}

/// The sign of a hidden bar comes where there is no room for it beside the icons, so some of them go into the menu first.
#[test]
fn icons_make_room_for_the_sign_of_a_bar_that_hides() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let _server = serve(folder);
    let lists = "bar.tray-max = 7\nbar.left = [\"tray\", \"indicators\"]\nbar.center = []\nbar.right = []\n";
    let settings = format!("{DARK}{lists}");
    let runtime = format!("XDG_RUNTIME_DIR={}", folder.display());
    let bar = Bar::with("1280x720*2+notch=280x64", &settings, &[&runtime], &["tray=goes", "sound=goes"]);
    let _apps: Vec<_> = (0..7).map(|name| bar.join(&format!("App {name}"), RED, true)).collect();
    let hides = format!("{settings}bar.hide = \"always\"");
    say(&bar.stage, &hides);
    bar.follow(&hides);
    let look = || {
        for view in [1, 0] {
            bar.stage.overview(view);
            bar.stage.settle();
        }
        bar.stage.bar(1, 64)
    };
    let none = look();
    let _records = record(folder, "call", MICROPHONE, "");
    bar.stage.desk.until("the sign is there", |_| bar.stage.bar(1, 64) != none);
    bar.stage.settle();
    let sign = bar.stage.bar(1, 64);
    assert!(sign == look(), "it is another one once the bar was there");
}

#[test]
fn an_app_that_goes_takes_its_icon_and_its_menu_along() {
    let bar = Bar::open("1280x720", DARK);
    let empty = bar.stage.bar(1, 32);
    let chat = bar.join("Chat", RED, true);
    bar.click(discs(&bar.stage.bar(1, 32), 1, RED)[0], 0., RIGHT_BUTTON);
    bar.menu(true);
    drop(chat);
    bar.menu(false);
    bar.stage.point(320., 300.);
    assert!(bar.stage.bar(1, 32) == empty);
}

#[test]
fn an_icon_that_changes_is_drawn_and_one_that_rests_is_not() {
    let bar = Bar::open("1280x720", DARK);
    let chat = bar.join("Chat", RED, true);
    let before = bar.stage.drawn();
    chat.becomes(BLUE);
    bar.stage.desk.until("the other picture", |_| bar.stage.drawn() != before);
    bar.stage.settle();
    assert_eq!([RED, BLUE].map(|color| discs(&bar.stage.bar(1, 32), 1, color).len()), [0, 1]);
    let drawn = bar.stage.drawn();
    chat.becomes(BLUE);
    sleep(Duration::from_millis(300));
    bar.stage.settle();
    assert_eq!(bar.stage.drawn(), drawn);
}

#[test]
fn a_white_icon_is_seen_on_a_light_bar_and_a_coloured_one_stays() {
    let theme = "appearance.colours = { bar = \"#f0f0f0\", on-bar = \"#202020\" }";
    let bar = Bar::open("1280x720", &format!("{DARK}{theme}"));
    // The icons of the system have the ink as well.
    let seen = || {
        let bar = bar.stage.bar(1, 32);
        [RED, [255, 32, 32, 32]].map(|color| discs(&bar, 1, color).len())
    };
    let [_, own] = seen();
    let _chat = bar.join("Chat", RED, true);
    assert_eq!(seen(), [1, own]);
    let _sync = bar.join("Sync", WHITE, true);
    assert_eq!(seen(), [1, own + 1]);
}

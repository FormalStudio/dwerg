//! Notifications in the real shell, sent as an app does over a bus of the test's own: the banner, the list beside the
//! calendar, and what the sender hears.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    os::fd::AsRawFd,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_comp::control;
use dwerg_test::{Image, Report, Role, budget, golden, probe};
use futures_lite::StreamExt;
use zbus::{Connection, MatchRule, MessageStream, connection::Builder, message::Type, zvariant::Value};

use crate::{
    panel::tray::{App, RED, discs},
    stage::*,
    windows::ms,
};

const DARK: &str = "appearance.style = \"dark\"";
const LIGHT: &str = "appearance.style = \"light\"";
const ON_ALL: &str = "appearance.style = \"dark\"\nbar.displays = \"all\"";
const LONG: Duration = Duration::from_secs(30);
const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DELETE: u32 = 111;
const PAGE_DOWN: u32 = 109;
const SHIFT: u32 = 42;
/// The time of the scenes, which is over. So everything has just come.
const NOW: &str = "STAGE_NOW=2026-12-24T10:10:00Z";
const APPS: [(&str, &str); 2] = [("Mail", "org.gnome.Geary"), ("Files", "org.gnome.Nautilus")];
const TEXT: &str = "The harbour photos are ready, and so are the two of the lighthouse at night. Shall we send them \
     to Lena today, or wait for the last ones from the boat?";

pub type Hints<'a> = HashMap<&'a str, Value<'a>>;

/// The shell with a bus that apps send on.
struct Desk {
    stage: Stage,
    app: Connection,
    heard: Receiver<(String, u32, String)>,
    _bus: Bus,
}

/// A bus with nobody on it.
pub struct Bus {
    daemon: Child,
    pub address: String,
    _folder: tempfile::TempDir,
}

impl Bus {
    pub fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self { daemon, address, _folder: folder }
    }

    /// An app, once the shell takes notifications.
    pub fn app(&self) -> Connection {
        let app = block_on(Builder::address(&*self.address).unwrap().build()).unwrap();
        let begin = Instant::now();
        let names = block_on(zbus::fdo::DBusProxy::new(&app)).unwrap();
        while !block_on(names.name_has_owner(NAME.try_into().unwrap())).unwrap() {
            assert!(begin.elapsed() < LONG, "the shell takes no notifications");
            std::thread::sleep(ms(5));
        }
        app
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

/// Sends one of an app, whose number is returned.
pub fn send(from: &Connection, app: &str, title: &str, body: &str, actions: &[&str], mut hints: Hints) -> u32 {
    let id = format!("org.example.{app}");
    hints.entry("desktop-entry").or_insert_with(|| id.into());
    let said = (app, 0_u32, "", title, body, actions, hints, -1_i32);
    let answer = from.call_method(Some(NAME), PATH, Some(NAME), "Notify", &said);
    block_on(answer).unwrap().body().deserialize().unwrap()
}

fn scene<'a>() -> Scene<'a> {
    Scene { settings: DARK, apps: &APPS, environment: &[NOW], ..Scene::default() }
}

impl Desk {
    fn open(scene: Scene) -> Self {
        let there = Bus::start();
        let bus = format!("STAGE_SESSION_BUS={}", there.address);
        // A slow machine needs longer to look at a banner than one is there for.
        let environment: Vec<_> =
            ["STAGE_BANNER=60000", &*bus].into_iter().chain(scene.environment.iter().copied()).collect();
        let stage = Scene { environment: &environment, ..scene }.open();
        let app = there.app();
        let (tells, heard) = channel();
        let rule = MatchRule::builder().msg_type(Type::Signal).interface(NAME).unwrap().build();
        let mut signals = block_on(MessageStream::for_match_rule(rule, &app, None)).unwrap();
        std::thread::spawn(move || {
            while let Some(Ok(message)) = block_on(signals.next()) {
                let body = message.body();
                let (of, what) = body.deserialize::<(u32, String)>().unwrap_or_else(|_| {
                    let (of, why) = body.deserialize::<(u32, u32)>().unwrap();
                    (of, why.to_string())
                });
                let member = message.header().member().unwrap().to_string();
                if tells.send((member, of, what)).is_err() {
                    return;
                }
            }
        });
        Self { stage, app, heard, _bus: there }
    }

    fn send(&self, app: &str, title: &str, body: &str, actions: &[&str], hints: Hints) -> u32 {
        send(&self.app, app, title, body, actions, hints)
    }

    /// Sends one and waits until its banner has come to rest.
    fn show(&self, title: &str, body: &str, actions: &[&str], hints: Hints) -> u32 {
        let number = self.send("Mail", title, body, actions, hints);
        self.stage.desk.until("the banner opens", |report| banner(report).open);
        self.stage.settle();
        number
    }

    /// What the sender hears next.
    fn hears(&self) -> (String, u32, String) {
        self.heard.recv_timeout(LONG).unwrap()
    }

    /// Three of one app and one of another, whose banners are over.
    fn fill(&self) {
        for (title, body) in [("Copied 3 files", "To Harbour"), ("Copied 12 files", "To Lighthouse")] {
            self.send("Files", title, body, &[], Hints::new());
        }
        self.send("Files", "Copied 48 files", "To Regatta", &[], Hints::new());
        self.send("Mail", "Ana Prieto", TEXT, &["reply", "Reply"], picture());
        self.stage.rest(|_| true);
    }

    fn open_list(&self) {
        self.stage.desk.control(&control::Command::Toggle { name: "calendar".into() });
        self.stage.desk.until("the calendar opens", |report| list(report).open);
        self.stage.settle();
    }

    /// A picture of the popup and what is round it, with room for it to grow.
    fn list_part(&self, scale: u32) -> Image {
        self.shown(list, 600, scale)
    }

    fn banner_part(&self, scale: u32) -> Image {
        self.shown(banner, 178, scale)
    }

    fn shown(&self, of: fn(&Report) -> &control::Surface, high: i64, scale: u32) -> Image {
        let [x, y, width, _] = rect(&self.stage, of);
        self.stage.desk.capture(1).part(part([x, y, width, high], scale))
    }

    /// Where the banner is seen in the dark scheme. The desk tells only where one is that has not expanded.
    fn banner_now(&self) -> Rect {
        let [x, y, width, _] = rect(&self.stage, banner);
        let picture = self.stage.desk.capture(1);
        let high = (y..500).take_while(|y| picture.at(x as u32 + 5, *y as u32 + 16)[0] > 60).count() as i64;
        // The corners are round there.
        [x, y, width, 16 + high + 4]
    }
}

/// Hints with a picture of a person.
fn picture<'a>() -> Hints<'a> {
    Hints::from([("image-path", "avatar-default".into())])
}

fn banner(report: &Report) -> &control::Surface {
    report.surfaces.iter().find(|surface| surface.role == u32::from(Role::Banner)).expect("a banner")
}

fn list(report: &Report) -> &control::Surface {
    report.surfaces.iter().find(|surface| surface.name == "calendar").expect("a calendar")
}

fn rect(stage: &Stage, of: fn(&Report) -> &control::Surface) -> Rect {
    of(&stage.desk.report()).rect.unwrap().map(|side| side.round() as i64)
}

fn part([x, y, width, height]: Rect, scale: u32) -> (u32, u32, u32, u32) {
    let round = 12;
    let [x, y, width, height] = [x - round, y - round, width + 2 * round, height + 2 * round];
    let [x, y, width, height] = [x.max(0), y.max(0), width, height].map(|side| side as u32 * scale);
    (x, y, width, height)
}

/// Looks the same in both schemes and at both scales as far as the display allows.
fn each_look(mut look: impl FnMut(&str, u32, Scene)) {
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        for scale in [1, 2] {
            let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
            look(scheme, scale, Scene { outputs: &[&output], settings, ..scene() });
        }
    }
}

#[test]
fn a_banner_looks_right_in_both_schemes_at_both_scales() {
    each_look(|scheme, scale, scene| {
        let desk = Desk::open(scene);
        desk.show("Ana Prieto", TEXT, &["reply", "Reply", "read", "Mark as Read"], Hints::new());
        let mut pictures = vec![desk.banner_part(scale)];
        if scale == 1 {
            near("the banner", rect(&desk.stage, banner), gnome("banner", ".message.notification-banner")[0]);
        }
        desk.stage.point(960., 80.);
        desk.stage.settle();
        if (scheme, scale) == ("dark", 1) {
            near("all of it", desk.banner_now(), gnome("banner-expanded", ".message.notification-banner")[0]);
        }
        pictures.push(desk.banner_part(scale));
        golden!("2F", &format!("banner-{scheme}-{scale}"), Image::row(&pictures));
    });
}

#[test]
fn region_pictures_calendar() {
    let settings =
        "clock.world-clocks = ['America/New_York', 'Asia/Kathmandu']\nclock.first-day = 'monday'\nclock.format = '24h'";
    let desk = Desk::open(Scene { settings, ..scene() });
    desk.open_list();
    golden!("settings/region", "calendar", desk.list_part(1));
}

#[test]
fn a_banner_with_a_picture_is_as_high_as_gnomes() {
    let desk = Desk::open(scene());
    desk.show("Ana Prieto", "See you there!", &[], picture());
    near("the banner", rect(&desk.stage, banner), gnome("banner-picture", ".message.notification-banner")[0]);
    golden!("2F", "banner-picture", desk.banner_part(1));
}

#[test]
fn the_list_looks_right_in_both_schemes_at_both_scales() {
    each_look(|scheme, scale, scene| {
        let desk = Desk::open(Scene { settings: &format!("{}\n{QUIET}", scene.settings), ..scene });
        desk.open_list();
        let popup = gnome("calendar-empty", ".popup-menu-content.datemenu-popover")[0];
        // GNOME's is higher for the clocks of the world.
        let [x, _, width, _] = rect(&desk.stage, list);
        near("the popup", [x, 0, width, 0], [popup[0], 0, popup[2], 0]);
        let mut pictures = vec![desk.list_part(scale)];
        desk.fill();
        desk.stage.settle();
        pictures.push(desk.list_part(scale));
        let [_, top, ..] =
            gnome("calendar-groups", ".message-notification-group").into_iter().max_by_key(|r| r[1]).unwrap();
        desk.stage.point(700., top as f64 + 60.);
        desk.stage.click(LEFT);
        desk.stage.settle();
        pictures.push(desk.list_part(scale));
        golden!("2F", &format!("calendar-{scheme}-{scale}"), Image::row(&pictures));
    });
}

/// No banners.
const QUIET: &str = "notifications.do-not-disturb = true";

#[test]
fn from_the_right_with_week_numbers_and_larger_text_it_looks_right() {
    let settings = format!("{DARK}\n{QUIET}\nclock.week-numbers = true\nfonts.scale = 1.25");
    let desk = Desk::open(Scene { settings: &settings, language: "ar_EG.UTF-8", ..scene() });
    desk.fill();
    desk.open_list();
    golden!("2F", "calendar-rtl", desk.list_part(1));
    let desk = Desk::open(Scene { language: "ar_EG.UTF-8", ..scene() });
    desk.show("Ana Prieto", TEXT, &["reply", "Reply"], picture());
    golden!("2F", "banner-rtl", desk.banner_part(1));
}

/// A banner comes in, expands under the pointer, folds halfway for one of its replaced text, and goes.
#[test]
fn its_motion_is_smooth_and_can_be_turned_round() {
    let held = Held::new();
    let desk = Desk::open(Scene { environment: &[NOW, &held.variable()], ..scene() });
    let stage = &desk.stage;
    let place = Some((694, 28, 533, 200));
    held.hold(0);
    stage.after_a_refresh();
    desk.send("Mail", "Ana Prieto", TEXT, &["reply", "Reply"], Hints::new());
    stage.frame_by_frame_until("the banner opens", |report| banner(report).open);
    let comes = stage.desk.strip(1, place, &[20, 70, 120, 400]);
    stage.desk.control(&control::Command::Pointer { x: 960., y: 80. });
    let opens = stage.desk.strip(1, place, &[20, 60, 120, 300]);
    golden!("2F", "banner-comes", comes);
    golden!("2F", "banner-motion", opens);
}

/// The dot after the time says that there is something new, and a press on the clock shows the list on its display.
#[test]
fn the_clock_tells_of_what_is_new_and_opens_the_list() {
    let outputs = ["1920x1080", "1920x1080"];
    let desk = Desk::open(Scene { outputs: &outputs, settings: ON_ALL, ..scene() });
    let stage = &desk.stage;
    stage.desk.control(&control::Command::Settings { toml: ON_ALL.into() });
    stage.settle();
    let clock = |output| stage.desk.capture(output).part((780, 0, 360, 32));
    let before = clock(1);
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    let news = clock(1);
    // The button of the time in `gnome("notification")` ends at 1036.
    near("the dot", changed(&before, &news), [1030 - 780, 12, 8, 8]);
    assert!(clock(2).pixels == news.pixels);
    stage.point(1920. + 960., 16.);
    stage.click(LEFT);
    stage.desk.until("the calendar opens", |report| list(report).open);
    stage.point(1920. + 300., 700.);
    stage.settle();
    let report = stage.desk.report();
    assert_eq!((list(&report).output, rect(stage, list)[0]), (2, 583));
    assert!(clock(1).pixels == before.pixels, "all has been seen, and it is open elsewhere");
    golden!("2F", "clock", Image::row(&[before.clone(), news, clock(2)]));
    stage.key(ESCAPE);
    stage.settle();
    assert!(clock(2).pixels == before.pixels);
    // By its key it opens where the user works, also when a clock elsewhere was the last to open it.
    desk.open_list();
    assert_eq!(list(&stage.desk.report()).output, 1);
}

/// The other display has no clock that anything could be under, and the user works there.
#[test]
fn with_one_bar_the_banner_and_the_list_come_where_that_is() {
    let outputs = ["1920x1080", "1920x1080"];
    let desk = Desk::open(Scene { outputs: &outputs, ..scene() });
    let stage = &desk.stage;
    stage.point(1920. + 300., 700.);
    let clock = || stage.desk.capture(1).part((780, 0, 360, 32));
    let (before, empty) = (clock(), stage.desk.capture(2));
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    let report = stage.desk.report();
    let [x, y, width, _] = rect(stage, banner);
    assert_eq!((banner(&report).output, x + width / 2), (1, 960));
    assert!((32..60).contains(&y), "{y} is under the bar");
    assert!(stage.desk.capture(2).pixels == empty.pixels);
    let news = clock();
    assert!(news.pixels != before.pixels);

    desk.open_list();
    assert_eq!((list(&stage.desk.report()).output, rect(stage, list)[0]), (1, 583));
    // Beside the text, where the button of a clock has another colour while its list is open.
    assert!(clock().at(180, 4) != before.at(180, 4), "the clock has the list open");
    stage.key(ESCAPE);
    stage.settle();
    assert!(clock().pixels == before.pixels);
}

/// The compositor gives less than is asked for where that has no room, and whole pixels at a scale like 1.25.
#[test]
fn a_list_that_is_wider_than_the_display_is_smaller_and_the_shell_rests() {
    let large = format!("{DARK}\nfonts.scale = 2.0");
    let mut pictures = Vec::new();
    for (output, settings, room) in
        [("640x480", DARK, 640), ("1280x800", &*large, 1280), ("1600x1000*1.25", DARK, 1280)]
    {
        let desk = Desk::open(Scene { outputs: &[output], settings, ..scene() });
        desk.fill();
        desk.open_list();
        let [x, _, width, _] = rect(&desk.stage, list);
        assert!(x >= 0 && x + width <= room, "{x} and {width} on {output}");
        let whole = desk.stage.desk.capture(1);
        pictures.push(whole.part((0, 0, whole.width, 480)));
        desk.stage.key(ESCAPE);
        desk.stage.settle();
        let before = list(&desk.stage.desk.report()).commits;
        for _ in 0..10 {
            desk.stage.desk.advance(ms(100));
            // The shell draws in real time.
            std::thread::sleep(ms(20));
        }
        assert_eq!(list(&desk.stage.desk.report()).commits, before, "it draws for nobody on {output}");
    }
    golden!("2F", "calendar-narrow", Image::row(&pictures));
}

/// Each opens from its own place in the bar, whatever is open or on its way out.
#[test]
fn the_banner_and_the_list_keep_their_places_beside_the_menu_of_an_icon() {
    let bus = Bus::start();
    let environment = [NOW, &*format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address)];
    let desk = Desk::open(Scene { machine: &["tray=goes"], environment: &environment, ..scene() });
    let bar = || desk.stage.bar(1, 32);
    let _chat = App::join(&bus.address, "Chat", RED, true);
    desk.stage.desk.until("the bar has the icon", |_| !discs(&bar(), 1, RED).is_empty());
    let has_menu = |report: &Report| report.surfaces.iter().any(|surface| surface.name == "tray" && surface.open);
    let press = |x: f64, code: u32| {
        desk.stage.point(x, 0.);
        desk.stage.click(code);
    };
    let icon = discs(&bar(), 1, RED)[0];
    let open_menu = || {
        press(icon, RIGHT_BUTTON);
        desk.stage.desk.until("the menu of the icon", has_menu);
    };
    let middle = |of| {
        let [x, y, width, _] = rect(&desk.stage, of);
        (x + width / 2, y)
    };

    open_menu();
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    assert_eq!(middle(banner).0, 960);
    assert!(has_menu(&desk.stage.desk.report()), "a banner takes nothing away");
    desk.stage.point(960., 0.);
    desk.stage.desk.until("the list opens on hover", |report| list(report).open && !has_menu(report));
    desk.stage.settle();
    let place = middle(list);
    assert_eq!(place, (960, 38));
    desk.stage.key(ESCAPE);
    desk.stage.settle();

    // While the menu goes, and by the key, which no place comes with.
    open_menu();
    desk.stage.press(ESCAPE);
    desk.stage.desk.until("the menu goes", |report| !has_menu(report));
    desk.open_list();
    assert_eq!(middle(list), place);
}

/// The clock goes and gets wider and narrower, and the list, which nobody sees, is not drawn for that.
#[test]
fn a_clock_with_seconds_does_not_draw_the_closed_list() {
    let settings = format!("{DARK}\nclock.seconds = true");
    let desk = Desk::open(Scene { settings: &settings, clock: "", environment: &[], ..scene() });
    let drawn = || {
        let report = desk.stage.desk.report();
        let bar = report.surfaces.iter().find(|surface| surface.role == u32::from(Role::Panel)).unwrap();
        [bar.commits, list(&report).commits]
    };
    let before = drawn();
    desk.stage.desk.until("the clock has gone on for some seconds", |_| drawn()[0] >= before[0] + 4);
    assert_eq!(drawn()[1], before[1]);
}

/// The owner's panel, whose notch divides the clock. The dot is after the time, and the list hangs from the middle.
#[test]
fn a_clock_that_a_notch_divides_tells_of_news_and_opens_the_list_in_the_middle() {
    let outputs = ["1512x982+notch=184x32"];
    let desk = Desk::open(Scene { outputs: &outputs, ..scene() });
    let bar = || desk.stage.desk.capture(1).part((560, 0, 420, 37));
    let before = bar();
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    let news = bar();
    let [x, _, width, height] = changed(&before, &news);
    assert_eq!((width, height), (8, 8), "only the dot is new");
    assert!(x > 853 - 560, "it is after the time, which is after the notch");
    desk.open_list();
    let [x, _, width, _] = rect(&desk.stage, list);
    assert_eq!(x + width / 2, 1512 / 2);
    golden!("2F", "clock-notch", Image::row(&[before, news, bar()]));
}

/// A stack opens, folds halfway and opens again, and then one of its cards goes.
#[test]
fn the_list_moves_and_can_be_turned_round() {
    let held = Held::new();
    let settings = format!("{DARK}\n{QUIET}");
    let desk = Desk::open(Scene { settings: &settings, environment: &[NOW, &held.variable()], ..scene() });
    desk.fill();
    desk.open_list();
    held.hold(0);
    let [x, y, width, _] = rect(&desk.stage, list).map(|side| side as u32);
    // The shell draws with every frame for as long as anything moves, so there is no end to wait for.
    let at = |milliseconds: u32| {
        held.hold(milliseconds);
        desk.stage.desk.advance(ms(60));
        desk.stage.desk.capture(1).part((x - 10, y - 6, width / 2 + 80, 620))
    };
    let click = |x: u32, y: u32| {
        desk.stage.desk.control(&control::Command::Pointer { x: f64::from(x), y: f64::from(y) });
        desk.stage.desk.advance(ms(60));
        for pressed in [true, false] {
            desk.stage.desk.control(&control::Command::Button { code: LEFT, pressed });
        }
        // The spring begins at the time that there is.
        desk.stage.desk.advance(ms(60));
    };
    let mut pictures = vec![at(1000)];
    click(x + 100, y + 190);
    pictures.extend([1050, 1120].map(&at));
    // The button of the heading is on its way there too.
    click(x + 402, y + 153);
    pictures.extend([1150, 1220].map(&at));
    pictures.push(at(3000));
    golden!("2F", "calendar-motion", Image::row(&pictures));
    click(x + 100, y + 190);
    at(5000);
    click(x + 400, y + 199);
    golden!("2F", "calendar-card-goes", Image::row(&[5040, 5100, 7000].map(&at)));
}

#[test]
fn a_click_tells_the_sender_and_lets_its_window_come_up() {
    let desk = Desk::open(scene());
    let number = desk.show("Ana Prieto", TEXT, &["default", "Open", "reply", "Reply"], Hints::new());
    desk.stage.point(960., 80.);
    desk.stage.settle();
    // On the one button that there is.
    let [x, y, width, height] = desk.banner_now();
    desk.stage.point((x + width / 2) as f64, (y + height - 25) as f64);
    desk.stage.click(LEFT);
    let (member, of, token) = desk.hears();
    assert_eq!((&*member, of), ("ActivationToken", number));
    assert!(!token.is_empty());
    assert_eq!(desk.hears(), ("ActionInvoked".into(), number, "reply".into()));
    assert_eq!(desk.hears(), ("NotificationClosed".into(), number, "2".into()));
    desk.stage.desk.until("the banner closes", |report| !banner(report).open);

    desk.stage.point(300., 600.);
    let number = desk.show("Ana Prieto", TEXT, &["default", "Open"], Hints::new());
    desk.stage.point(960., 80.);
    desk.stage.click(LEFT);
    assert_eq!(desk.hears().0, "ActivationToken");
    assert_eq!(desk.hears(), ("ActionInvoked".into(), number, "default".into()));
}

/// The token is one that the compositor takes: the app that has it comes to the front.
#[test]
fn a_click_on_one_without_an_action_goes_to_its_app() {
    let desk = Desk::open(Scene { windows: &["Mail", "Files"], ..scene() });
    let in_front = |report: &Report| report.windows.last().unwrap().0;
    let before = in_front(&desk.stage.desk.report());
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    desk.stage.point(960., 80.);
    desk.stage.click(LEFT);
    desk.stage.desk.until("another window is in front", |report| in_front(report) != before);
    // From the list it is the same, which goes out of the way.
    desk.stage.settle();
    let before = in_front(&desk.stage.desk.report());
    desk.send("Files", "Copied 3 files", "To Harbour", &[], Hints::new());
    desk.open_list();
    let [x, y, ..] = rect(&desk.stage, list);
    desk.stage.point((x + 200) as f64, (y + 60) as f64);
    desk.stage.click(LEFT);
    desk.stage.desk.until("the other window is in front and the list closed", |report| {
        in_front(report) != before && !list(report).open
    });
}

#[test]
fn a_banner_goes_after_its_time_and_stays_under_the_pointer() {
    let desk = Desk::open(Scene { environment: &[NOW, "STAGE_BANNER=1500"], ..scene() });
    let is_open = || banner(&desk.stage.desk.report()).open;
    let begin = Instant::now();
    desk.send("Mail", "One", "It goes by itself", &[], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    // Its time begins when somebody is there, and a fast machine takes the desk past a second before it opens.
    desk.stage.point(300., 600.);
    desk.stage.desk.until("it closes", |report| !banner(report).open);
    assert!(begin.elapsed() >= ms(1500));
    desk.stage.settle();
    desk.send("Mail", "Two", "It stays", &[], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    desk.stage.settle();
    desk.stage.point(960., 80.);
    std::thread::sleep(ms(2500));
    assert!(is_open(), "the pointer is on it");
    desk.stage.point(300., 600.);
    desk.stage.desk.until("it closes", |report| !banner(report).open);
    // One that says something is wrong does not go.
    desk.stage.settle();
    desk.send("Mail", "Three", "It is critical", &[], Hints::from([("urgency", 2_u8.into())]));
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    desk.stage.point(300., 620.);
    std::thread::sleep(ms(2500));
    assert!(is_open());
}

/// It came up under the pointer, which the user has for something else there.
#[test]
fn a_pointer_that_lay_there_does_not_open_all_of_it() {
    let desk = Desk::open(scene());
    desk.stage.point(960., 80.);
    desk.show("Ana Prieto", TEXT, &["reply", "Reply"], Hints::new());
    let line = desk.banner_now();
    desk.stage.point(970., 84.);
    desk.stage.settle();
    assert_eq!(desk.banner_now(), line);
    desk.stage.point(300., 600.);
    desk.stage.point(960., 80.);
    desk.stage.settle();
    assert!(desk.banner_now()[3] > line[3] + 30, "it does once the pointer comes for it");
}

/// The next one does not have what the one before was opened to.
#[test]
fn a_banner_after_an_open_one_shows_a_line() {
    let desk = Desk::open(scene());
    desk.show("One", TEXT, &[], Hints::new());
    let line = desk.banner_now();
    desk.stage.point(960., 80.);
    desk.stage.settle();
    assert!(desk.banner_now()[3] > line[3]);
    desk.send("Mail", "Two", TEXT, &[], Hints::from([("transient", true.into())]));
    desk.stage.settle();
    desk.stage.click(LEFT);
    desk.stage.point(300., 600.);
    desk.stage.desk.until("the second one opens", |report| banner(report).open);
    desk.stage.settle();
    assert_eq!(desk.banner_now(), line);
    // One that only had a banner ends with that, also when there is none for it any more.
    let third = desk.send("Mail", "Three", "", &[], Hints::from([("transient", true.into())]));
    desk.stage.settle();
    desk.stage.follow(&format!("{DARK}\n{QUIET}"));
    // The first one went with the press.
    let of_third = std::iter::repeat_with(|| desk.hears()).find(|(_, of, _)| *of == third);
    assert_eq!(of_third, Some(("NotificationClosed".into(), third, "1".into())));
}

/// An app that says something else in the same one has all of the time for that.
#[test]
fn a_banner_with_another_text_begins_its_time_again() {
    let desk = Desk::open(Scene { environment: &[NOW, "STAGE_BANNER=2500"], ..scene() });
    let send = |title| {
        desk.send("Mail", title, "", &[], Hints::from([("x-canonical-private-synchronous", "one".into())]));
    };
    send("Half");
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    desk.stage.point(300., 600.);
    std::thread::sleep(ms(1200));
    let begin = Instant::now();
    send("All");
    // It is still there for somebody.
    desk.stage.point(300., 620.);
    desk.stage.desk.until("it closes", |report| !banner(report).open);
    assert!(begin.elapsed() >= ms(2500));
}

#[test]
fn a_banner_stays_while_it_has_the_keyboard() {
    const SUPER: u32 = 125;
    const N: u32 = 49;
    let desk = Desk::open(Scene { environment: &[NOW, "STAGE_BANNER=2000"], ..scene() });
    desk.send("Mail", "One", TEXT, &["reply", "Reply"], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    for (code, pressed) in [(SUPER, true), (N, true), (N, false), (SUPER, false)] {
        desk.stage.desk.control(&control::Command::Key { code, pressed });
    }
    std::thread::sleep(ms(3000));
    desk.stage.desk.settle();
    assert!(banner(&desk.stage.desk.report()).open);
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("it closes", |report| !banner(report).open);
}

/// `resident`: the app has more to say in it.
#[test]
fn one_that_stays_is_in_the_list_after_a_press() {
    let desk = Desk::open(scene());
    desk.open_list();
    let empty = desk.list_part(1);
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    let number = desk.show("A call", "", &["default", "Open"], Hints::from([("resident", true.into())]));
    desk.stage.point(960., 80.);
    desk.stage.click(LEFT);
    assert_eq!(desk.hears().0, "ActivationToken");
    assert_eq!(desk.hears(), ("ActionInvoked".into(), number, "default".into()));
    desk.stage.desk.until("the banner closes", |report| !banner(report).open);
    desk.stage.point(300., 700.);
    desk.open_list();
    assert!(desk.list_part(1).pixels != empty.pixels);
}

/// The shell waits a moment for a picture and no longer. This one is on a disk that does not answer: whoever opens a file
/// waits for the one who has a lease on it, for 45 s.
#[test]
fn a_picture_that_does_not_come_holds_nobody_up() {
    /// Of `fcntl.h`, which libc does not have.
    const F_SETSIG: i32 = 10;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("slow.png");
    image::RgbImage::from_pixel(48, 48, image::Rgb([255, 0, 0])).save(&path).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    // SAFETY: both only take numbers. Nobody minds the signal, which would end this process otherwise.
    let leased = unsafe {
        libc::fcntl(file.as_raw_fd(), F_SETSIG, libc::SIGURG);
        libc::fcntl(file.as_raw_fd(), libc::F_SETLEASE, libc::F_WRLCK)
    };
    assert_eq!(leased, 0, "{}", std::io::Error::last_os_error());
    let desk = Desk::open(scene());
    let begin = Instant::now();
    desk.send("Mail", "One", "", &[], Hints::from([("image-path", path.to_str().unwrap().into())]));
    // The kernel lets the one that waits look again and again, so nothing here may wait for all to be at rest.
    while !banner(&desk.stage.desk.report()).open {
        assert!(begin.elapsed() < Duration::from_secs(20), "it waits for the picture");
        desk.stage.desk.control(&control::Command::Advance { nanoseconds: 18_000_000 });
        std::thread::sleep(ms(5));
    }
}

/// The dot at the clock is for what nobody has read.
#[test]
fn a_banner_that_was_opened_is_read() {
    let desk = Desk::open(scene());
    let clock = || desk.stage.desk.capture(1).part((780, 0, 360, 32));
    let before = clock();
    desk.show("Ana Prieto", TEXT, &[], Hints::new());
    assert!(clock().pixels != before.pixels, "it is new");
    desk.stage.point(960., 80.);
    desk.stage.settle();
    assert!(clock().pixels == before.pixels);
}

/// As in GNOME, where one that comes a second after the last input has its time from the next one on.
#[test]
fn a_banner_waits_for_somebody_to_be_there() {
    let desk = Desk::open(Scene { environment: &[NOW, "STAGE_BANNER=1500"], ..scene() });
    desk.stage.desk.advance(ms(2000));
    desk.send("Mail", "One", "It is not missed", &[], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    std::thread::sleep(ms(3000));
    desk.stage.desk.advance(ms(1000));
    assert!(banner(&desk.stage.desk.report()).open, "nobody has seen it");
    let begin = Instant::now();
    desk.stage.point(300., 600.);
    desk.stage.desk.until("it closes", |report| !banner(report).open);
    assert!(begin.elapsed() >= ms(1500));
}

#[test]
fn what_is_not_to_disturb_is_only_in_the_list() {
    let settings = format!("{DARK}\n{QUIET}\n[apps.\"org.example.Files\"]\nnotifications = \"off\"");
    let desk = Desk::open(Scene { settings: &settings, ..scene() });
    let files = desk.send("Files", "Copied 3 files", "To Harbour", &[], Hints::new());
    assert_eq!(desk.hears(), ("NotificationClosed".into(), files, "1".into()), "the app is to say nothing");
    let unnamed = desk.send("Files", "Copied 3 files", "", &[], Hints::from([("desktop-entry", "".into())]));
    assert_eq!(desk.hears(), ("NotificationClosed".into(), unnamed, "1".into()), "it says its name only");
    desk.send("Mail", "Ana Prieto", TEXT, &[], Hints::new());
    desk.stage.settle();
    assert!(!banner(&desk.stage.desk.report()).open);
    desk.open_list();
    let [x, y, ..] = rect(&desk.stage, list);
    let shown = desk.stage.desk.capture(1);
    let card = shown.at(x as u32 + 200, y as u32 + 20);
    assert_ne!(card, shown.at(x as u32 + 200, y as u32 + 200), "there is one card and nothing under it");
    // A critical one is heard all the same.
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    desk.show("The battery is empty", "", &[], Hints::from([("urgency", 2_u8.into())]));
}

#[test]
fn the_list_is_gone_through_with_the_keyboard() {
    let desk = Desk::open(Scene { settings: &format!("{DARK}\n{QUIET}"), ..scene() });
    let first = desk.send("Mail", "One", "", &[], Hints::new());
    let second = desk.send("Mail", "Two", "", &[], Hints::new());
    desk.open_list();
    let high = rect(&desk.stage, list)[3];
    // The front card of the stack, which opens it, then its button, and then the older one.
    for key in [TAB, ENTER, TAB, TAB, DELETE] {
        desk.stage.key(key);
    }
    assert_eq!(desk.hears(), ("NotificationClosed".into(), first, "2".into()));
    desk.stage.settle();
    desk.stage.key(DELETE);
    assert_eq!(desk.hears(), ("NotificationClosed".into(), second, "2".into()), "the other one has the keyboard");
    let month = |desk: &Desk| {
        let [x, y, ..] = rect(&desk.stage, list);
        desk.stage.desk.capture(1).part((x as u32 + 460, y as u32 + 90, 280, 300))
    };
    desk.stage.settle();
    let now = month(&desk);
    desk.stage.key(PAGE_DOWN);
    let next = month(&desk);
    assert!(next.pixels != now.pixels, "another month");
    // The wheel turns it back, and on again.
    let [x, y, ..] = rect(&desk.stage, list);
    desk.stage.point((x + 600) as f64, (y + 200) as f64);
    let turn = |notches: i32| {
        desk.stage.desk.control(&control::Command::Wheel { x: 0, y: notches * 120 });
        desk.stage.point((x + 300) as f64, 900.);
        let there = month(&desk);
        desk.stage.point((x + 600) as f64, (y + 200) as f64);
        there
    };
    assert!(turn(-1).pixels == now.pixels, "the month before");
    assert!(turn(1).pixels == next.pixels, "the month after");
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("it closes", |report| !list(report).open);
    desk.stage.settle();
    desk.open_list();
    assert!(month(&desk).pixels == now.pixels, "it opens on today");
    assert_eq!(rect(&desk.stage, list)[3], high);
}

#[test]
fn clear_puts_all_of_them_away() {
    let desk = Desk::open(Scene { settings: &format!("{DARK}\n{QUIET}"), ..scene() });
    desk.open_list();
    let empty = desk.list_part(1);
    desk.fill();
    desk.stage.settle();
    let [x, y, _, height] = rect(&desk.stage, list);
    desk.stage.point((x + 60) as f64, (y + height - 34) as f64);
    desk.stage.click(LEFT);
    let mut gone: Vec<_> = (0..4).map(|_| desk.hears()).map(|(member, of, why)| (member, why, of)).collect();
    gone.sort();
    assert!(gone.iter().all(|(member, why, _)| (&**member, &**why) == ("NotificationClosed", "2")), "{gone:?}");
    desk.stage.point(300., 700.);
    desk.stage.settle();
    assert!(desk.list_part(1).pixels == empty.pixels, "it is as it was before");
}

/// What comes over a game waits, and is told as one when the game is no longer there.
#[test]
fn a_game_is_not_disturbed() {
    let game = "apps.\"org.example.Game\".game = true";
    let desk = Desk::open(Scene {
        settings: &format!("{DARK}\n{game}"),
        windows: &["Game"],
        environment: &[NOW, "STAGE_AWAY=100"],
        ..scene()
    });
    desk.stage.desk.control(&control::Command::Settings { toml: game.into() });
    desk.stage.windows[0].toplevel.set_fullscreen(None);
    desk.stage.app.borrow_mut().sync();
    desk.stage.desk.until("the game has the display", |report| !report.fullscreen.is_empty());
    desk.stage.settle();
    desk.fill();
    std::thread::sleep(ms(300));
    assert!(!banner(&desk.stage.desk.report()).open);
    desk.stage.windows[0].toplevel.unset_fullscreen();
    desk.stage.windows[0].toplevel.set_minimized();
    desk.stage.app.borrow_mut().sync();
    desk.stage.desk.until("one banner for all of them", |report| banner(report).open);
    desk.stage.settle();
    golden!("2F", "banner-played", desk.banner_part(1));
}

/// To look at something else for a moment is not the end of a game.
#[test]
fn a_game_is_over_only_after_a_while() {
    let game = "apps.\"org.example.Game\".game = true";
    let desk = Desk::open(Scene {
        settings: &format!("{DARK}\n{game}"),
        windows: &["Game"],
        environment: &[NOW, "STAGE_AWAY=3000"],
        ..scene()
    });
    desk.stage.desk.control(&control::Command::Settings { toml: game.into() });
    desk.stage.windows[0].toplevel.set_fullscreen(None);
    desk.stage.app.borrow_mut().sync();
    desk.stage.desk.until("the game has the display", |report| !report.fullscreen.is_empty());
    desk.stage.settle();
    desk.send("Mail", "One", "", &[], Hints::new());
    let left = Instant::now();
    desk.stage.windows[0].toplevel.unset_fullscreen();
    desk.stage.windows[0].toplevel.set_minimized();
    desk.stage.app.borrow_mut().sync();
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    assert!(left.elapsed() >= ms(3000), "{:?}", left.elapsed());
}

/// What came during a game is told as one after it, but not what was seen in the list before that.
#[test]
fn what_was_seen_in_the_list_is_not_told_after_a_game() {
    let game = "apps.\"org.example.Game\".game = true";
    let desk = Desk::open(Scene {
        settings: &format!("{DARK}\n{game}"),
        windows: &["Game"],
        environment: &[NOW, "STAGE_AWAY=100"],
        ..scene()
    });
    let plays = |on: bool| {
        let window = &desk.stage.windows[0].toplevel;
        if on {
            window.set_fullscreen(None)
        } else {
            window.unset_fullscreen()
        }
        desk.stage.app.borrow_mut().sync();
        desk.stage.desk.until("the game has the display or not", |report| report.fullscreen.is_empty() != on);
        desk.stage.settle();
    };
    desk.stage.desk.control(&control::Command::Settings { toml: game.into() });
    plays(true);
    desk.send("Mail", "One", "", &[], Hints::new());
    desk.stage.desk.settle();
    desk.open_list();
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("the list closes", |report| !list(report).open);
    desk.send("Files", "Two", "", &[], Hints::new());
    desk.stage.desk.settle();
    plays(false);
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    desk.stage.settle();
    let told = desk.banner_part(1);
    // The same without the first one.
    let desk = Desk::open(scene());
    desk.send("Files", "Two", "", &[], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    desk.stage.settle();
    assert!(told.pixels == desk.banner_part(1).pixels);
}

/// Nobody sees a banner behind the lock, so it has its time after that, and what comes meanwhile is told as one then.
#[test]
fn what_comes_behind_the_lock_is_told_after_it() {
    let stays = ms(3000);
    let desk = Desk::open(Scene { environment: &[NOW, "STAGE_BANNER=3000"], ..scene() });
    let lock = |on| {
        desk.stage.desk.control(&control::Command::Lock(on));
        // Nobody unlocks a session without the keyboard, and a banner waits for somebody.
        desk.stage.press(SHIFT);
        // A notification takes another way than the lock, and one that is there first has a banner of its own.
        desk.stage.desk.settle();
    };
    let is_open = || banner(&desk.stage.desk.report()).open;
    let comes = || {
        desk.stage.desk.until("a banner opens", |report| banner(report).open);
        desk.stage.desk.until("it closes", |report| !banner(report).open);
        desk.stage.settle();
    };
    desk.send("Mail", "One", "It is there before", &[], Hints::new());
    desk.stage.desk.until("the banner opens", |report| banner(report).open);
    lock(true);
    std::thread::sleep(stays + ms(500));
    let begin = Instant::now();
    lock(false);
    comes();
    assert!(begin.elapsed() >= stays);

    lock(true);
    let passing = desk.send("Mail", "Two", "It is for now only", &[], Hints::from([("transient", true.into())]));
    assert_eq!(desk.hears(), ("NotificationClosed".into(), passing, "1".into()));
    desk.send("Mail", "Three", "It is the only one", &[], Hints::new());
    std::thread::sleep(stays + ms(500));
    assert!(!is_open());
    lock(false);
    comes();

    lock(true);
    desk.fill();
    lock(false);
    desk.stage.desk.until("one banner for all of them", |report| banner(report).open);
    let high = banner(&desk.stage.desk.report()).picture.unwrap().1;
    assert!(high < 120, "it has no buttons, as the last one of them has: {high}");
    comes();
    std::thread::sleep(ms(500));
    assert!(!is_open(), "none of them comes by itself as well");
}

/// One that is not kept is over with its banner, whatever ends that, and its app hears so.
#[test]
fn one_that_is_not_kept_ends_with_its_banner() {
    let passing = || Hints::from([("transient", true.into()), ("x-canonical-private-synchronous", "one".into())]);
    let desk = Desk::open(scene());
    let number = desk.show("Ana Prieto", "See you there!", &[], passing());
    desk.open_list();
    assert_eq!(desk.hears(), ("NotificationClosed".into(), number, "1".into()), "the list has it nowhere");
    let empty = desk.list_part(1);
    // One that is in the list goes out of it when it is not to be kept any more.
    let number = desk.send("Mail", "One", "", &[], Hints::from([("x-canonical-private-synchronous", "one".into())]));
    desk.stage.settle();
    assert!(desk.list_part(1).pixels != empty.pixels);
    assert_eq!(desk.send("Mail", "Two", "", &[], passing()), number);
    assert_eq!(desk.hears(), ("NotificationClosed".into(), number, "1".into()));
    desk.stage.settle();
    assert!(desk.list_part(1).pixels == empty.pixels);
}

/// It waits for the banner before it, and by then the user looks at the list.
#[test]
fn one_that_is_not_kept_ends_when_its_turn_comes_and_it_gets_no_banner() {
    let desk = Desk::open(scene());
    desk.show("Ana Prieto", "See you there!", &[], Hints::new());
    let number = desk.send("Files", "Copied 3 files", "", &[], Hints::from([("transient", true.into())]));
    desk.stage.settle();
    desk.open_list();
    assert_eq!(desk.hears(), ("NotificationClosed".into(), number, "1".into()));
}

#[test]
fn the_list_follows_the_clock_when_it_moves() {
    let bar = |center: &str, right: &str| format!("bar.center = [{center}]\nbar.right = [{right}]");
    let settings = format!("{DARK}\nbar.left = []\n{}", bar("\"clock\"", ""));
    let desk = Desk::open(Scene { settings: &settings, ..scene() });
    desk.open_list();
    let [before, ..] = rect(&desk.stage, list);
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("the list closes", |report| !list(report).open);
    desk.stage.edit_settings(&bar("\"clock\"", ""), &bar("", "\"clock\""));
    desk.stage.settle();
    desk.open_list();
    let [after, ..] = rect(&desk.stage, list);
    assert!(after > before + 100, "{before} {after}");
}

/// Many an icon has a picture in it. One that is elsewhere on the disk is not for whoever sends a notification to show.
#[test]
fn an_icon_is_drawn_with_the_picture_in_it_and_without_one_from_the_disk() {
    let folder = tempfile::tempdir().unwrap();
    let red = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGN4IK0CAAL+ASBvuFoDAAAAAElFTkSuQmCC";
    let at = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
    let drawing = |name: &str, inside: &str| {
        let names = "xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"";
        std::fs::write(at(name), format!("<svg {names} width=\"16\" height=\"16\">{inside}</svg>")).unwrap();
        at(name)
    };
    let link = |to: &str| format!("<image width=\"16\" height=\"16\" xlink:href=\"{to}\"/>");
    image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0])).save(at("red.png")).unwrap();
    let there = drawing("boat.svg", &link(&format!("data:image/png;base64,{red}")));
    let (elsewhere, nothing) = (drawing("linked.svg", &link(&at("red.png"))), drawing("empty.svg", ""));
    let missing = at("none.svg");
    let [drawn, fallback] = [&there, &missing].map(|icon| {
        let desk = Desk::open(Scene { apps: &[("Mail", icon)], ..scene() });
        desk.show("One", "", &[], Hints::new());
        let [x, y, ..] = rect(&desk.stage, banner);
        desk.stage.desk.capture(1).part((x as u32 + 13, y as u32 + 16, 16, 16))
    });
    assert!(drawn.pixels != fallback.pixels, "the app has its icon");
    let [drawn, fallback, linked, empty] = [&there, &missing, &elsewhere, &nothing].map(|icon| {
        let desk = Desk::open(Scene { apps: &[], ..scene() });
        let said = ("Boats", 0_u32, icon.as_str(), "One", "", &[""; 0][..], Hints::new(), -1_i32);
        block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &said)).unwrap();
        desk.stage.desk.until("the banner opens", |report| banner(report).open);
        desk.stage.settle();
        desk.banner_part(1)
    });
    assert!(drawn.pixels != fallback.pixels, "it is part of the file");
    assert!(linked.pixels == empty.pixels, "it could be anything");
}

/// A picture on the bus can have many megabytes, and a card shows it at 48 pixels.
#[test]
fn the_list_does_not_keep_what_a_picture_came_in() {
    const SIDE: i32 = 700;
    let desk = Desk::open(Scene { settings: &format!("{DARK}\n{QUIET}"), ..scene() });
    let shell = desk.stage.desk.report().shell.unwrap();
    let send = |app| {
        let pixels = (SIDE, SIDE, SIDE * 3, false, 8, 3, vec![120_u8; (SIDE * SIDE * 3) as usize]);
        desk.send(app, "A photo", "", &[], Hints::from([("image-data", pixels.into())]));
        desk.stage.rest(|_| true);
    };
    send("Mail");
    let before = probe::memory(shell);
    for _ in 0..9 {
        ["Mail", "Files"].into_iter().for_each(send);
    }
    let grown = probe::memory(shell) - before;
    assert!(grown < 12., "18 pictures of 2 MB each took {grown} MB");
}

/// Each of them is drawn, so the graphics card has it too, whose memory is shared when Mesa draws.
#[test]
fn a_picture_that_was_replaced_is_gone() {
    const SIDE: i32 = 96;
    let desk = Desk::open(Scene { outputs: &["3840x2160*2"], ..scene() });
    let shell = desk.stage.desk.report().shell.unwrap();
    let memory = || {
        let all = std::fs::read_to_string(format!("/proc/{shell}/smaps_rollup")).unwrap();
        let of =
            |name: &str| all.lines().find_map(|line| line.strip_prefix(name)?.trim().strip_suffix(" kB")?.parse().ok());
        let parts: [f64; 3] = ["Pss_Anon:", "Pss_Shmem:", "SwapPss:"].map(|name| of(name).unwrap());
        parts.iter().sum::<f64>() / 1024.
    };
    let colour = |shade: i32| [shade as u8, 255 - shade as u8, shade as u8, 255];
    let send = |shade: i32| {
        let pixels = colour(shade).repeat((SIDE * SIDE) as usize);
        let photo = (SIDE, SIDE, SIDE * 4, true, 8, 4, pixels);
        let hints = Hints::from([("image-data", photo.into()), ("x-canonical-private-synchronous", "photo".into())]);
        let drawn = banner(&desk.stage.desk.report()).commits;
        desk.send("Mail", "A photo", "", &[], hints);
        desk.stage.desk.until("it is drawn", |report| banner(report).commits > drawn);
    };
    let check = |shade| {
        desk.stage.settle();
        let image = desk.banner_part(2);
        let matches = image.pixels.as_chunks::<4>().0.iter().filter(|pixel| **pixel == colour(shade)).count();
        assert!(matches > 100, "the banner should show picture {shade}, got {matches} matching pixels");
    };
    // What the shell began with is gone by then.
    (0..100).for_each(send);
    check(99);
    let before = memory();
    (100..260).for_each(send);
    let grown = memory() - before;
    check(259);
    assert!(grown < 2., "160 pictures of 36 kB, one after the other, took {grown} MB");
}

/// What was opened, turned and scrolled is as it was before.
#[test]
fn the_list_opens_from_its_beginning_and_stays_on_the_display() {
    let settings = format!("{DARK}\n{QUIET}");
    let apps = ["One", "Two", "Three", "Four", "Five", "Six"].map(|app| (app, "folder"));
    let desk = Desk::open(Scene { outputs: &["800x480"], settings: &settings, apps: &apps, ..scene() });
    for (app, _) in apps {
        desk.send(app, "First", TEXT, &[], Hints::new());
        desk.send(app, "Second", TEXT, &[], Hints::new());
    }
    desk.open_list();
    let [_, y, _, high] = rect(&desk.stage, list);
    assert!(y + high <= 480, "{y} {high}");
    let first = desk.stage.desk.capture(1);
    // The front stack opens. What has the keyboard then is always seen, also where the list has to scroll for that.
    desk.stage.key(TAB);
    desk.stage.key(ENTER);
    let mut last = desk.stage.desk.capture(1);
    for step in 0..12 {
        desk.stage.key(TAB);
        let now = desk.stage.desk.capture(1);
        assert!(now.pixels != last.pixels, "step {step}");
        last = now;
    }
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("it closes", |report| !list(report).open);
    desk.stage.settle();
    desk.open_list();
    assert!(desk.stage.desk.capture(1).pixels == first.pixels);
}

/// The time goes on while the list is open.
#[test]
fn a_new_day_and_a_later_minute_are_seen_in_the_open_list() {
    let settings = format!("{DARK}\n{QUIET}");
    let later = |desk: &Desk| {
        desk.stage.desk.control(&control::Command::Toggle { name: "later".into() });
        desk.stage.rest(|_| true);
    };
    let open = |environment: &[&str]| {
        let desk = Desk::open(Scene { settings: &settings, environment, ..scene() });
        desk.send("Mail", "One", "", &[], Hints::new());
        desk.open_list();
        desk
    };
    let desk = open(&[NOW, "STAGE_LATER=1440"]);
    let before = desk.list_part(1);
    later(&desk);
    let after = desk.list_part(1);
    assert!(after.pixels != before.pixels);
    assert!(after.pixels == open(&["STAGE_NOW=2026-12-25T10:10:00Z"]).list_part(1).pixels, "it is the 25th");
    // Ten minutes after it came.
    let desk = open(&["STAGE_LATER=10"]);
    let before = desk.list_part(1);
    later(&desk);
    assert!(desk.list_part(1).pixels != before.pixels);
}

/// The list opens on the next frames, with what came last.
#[test]
fn the_list_opens_at_once() {
    let desk = Desk::open(Scene { settings: &format!("{DARK}\n{QUIET}"), ..scene() });
    desk.fill();
    let before = desk.stage.desk.capture(1);
    let is_there = |picture: &Image| picture.at(700, 300) != before.at(700, 300);
    let open = || drop(desk.stage.desk.control(&control::Command::Toggle { name: "calendar".into() }));
    let frames = desk.stage.desk.latency(1, open, is_there);
    budget!("2F", "calendar-latency", frames);
}

#[test]
fn fractional_banners_open_with_one_or_more_lines() {
    for output in ["1920x1200*1.25", "1920x1200*1.5", "1920x1200*1.75"] {
        let desk = Desk::open(Scene { outputs: &[output], ..scene() });
        let stage = &desk.stage;
        for body in ["See you there!", TEXT] {
            desk.send("Mail", "Ana Prieto", body, &[], Hints::new());
            stage.sized(&[(Role::Banner, "banner")]);
            let [x, y, width, _] = banner(&stage.desk.report()).rect.unwrap();
            stage.point(x + width / 2., y + 48.);
            stage.sized(&[(Role::Banner, "banner")]);
            stage.desk.control(&control::Command::Toggle { name: "calendar".into() });
            stage.sized(&[(Role::Popup, "calendar")]);
            stage.key(ESCAPE);
            stage.settle();
        }
    }
}

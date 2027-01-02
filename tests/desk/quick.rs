//! The quick settings in the real shell, over a machine that is a table of the test's own.

use std::path::PathBuf;

use dwerg_comp::control::{Command, Surface};
use dwerg_test::{Image, Report, budget, golden, program};

use crate::{stage::*, windows::ms};

#[path = "../../crates/dwerg-services/tests/fake/mod.rs"]
pub mod fake;
use fake::{Fake, Joins, NO_ADDRESS, NO_SECRETS};

#[path = "../../crates/dwerg-services/tests/monitor/mod.rs"]
pub mod monitor;

#[path = "../../crates/dwerg-services/tests/polydrop/mod.rs"]
pub mod polydrop;

mod away;
mod capture;
mod headphones;
mod nearby;
mod night;
mod users;

pub const DARK: &str = "appearance.style = \"dark\"";
pub const LIGHT: &str = "appearance.style = \"light\"";
const NOW: &str = "STAGE_NOW=2026-12-24T10:10:00Z";
const SPACE: u32 = 57;
const BACKSPACE: u32 = 14;
/// The keys of `asdfghjk`.
const WORD: [u32; 8] = [30, 31, 32, 33, 34, 35, 36, 37];

/// The shell on such a machine.
pub struct Desk {
    pub stage: Stage,
    pub machine: Fake,
    /// Where the light of the display is.
    light: PathBuf,
}

/// A laptop with all that there is a tile for.
pub fn laptop() -> Fake {
    let machine = Fake::start();
    machine.battery(80., 2, 130);
    machine.profiles("balanced", &["power-saver", "balanced", "performance"]);
    machine.wifi();
    for (name, strength, security, is_known) in
        [("Harbour", 85, 0x100, true), ("Ferry", 60, 0, false), ("Lighthouse", 45, 0x100, false)]
    {
        machine.network(name, strength, security, is_known);
    }
    machine.tunnel("Work");
    machine.bluetooth(true);
    machine.device(1, "Mouse", "input-mouse", false, None);
    machine.device(2, "Earbuds", "audio-headset", true, Some(60));
    machine.radio(0, 1, false, false);
    machine.radio(1, 2, false, false);
    machine
}

/// The usual ones without the night light.
const TILES_HERE: &str = "['wired', 'wi-fi', 'vpn', 'bluetooth', 'power-mode', 'dark-style', 'do-not-disturb', \
                          'keep-awake', 'keyboard-light', 'airplane-mode', 'window-layout', 'nearby']";

/// The first row of tiles under the buttons and the two sliders.
const TILES: f64 = 149.;

impl Desk {
    pub fn open(scene: Scene, machine: Fake) -> Self {
        let bus = format!("DBUS_SYSTEM_BUS_ADDRESS={}", machine.address);
        let user = format!("DBUS_SESSION_BUS_ADDRESS={}", machine.address);
        let switches = format!("machine={}", machine.switches().display());
        let folder = tempfile::tempdir().unwrap().keep();
        let inside = folder.join("inside");
        std::fs::create_dir(&inside).unwrap();
        for (file, text) in [("type", "raw"), ("max_brightness", "401"), ("brightness", "301")] {
            std::fs::write(inside.join(file), text).unwrap();
        }
        let light = format!("light={}", folder.display());
        // The night light has a test of its own, and what it says depends on the time.
        let tiles = format!("quick-settings.tiles = {TILES_HERE}\n{}", scene.settings);
        let settings = if scene.settings.contains("quick-settings.tiles") { scene.settings } else { &tiles };
        let environment: Vec<_> = [NOW, &bus, &user].into_iter().chain(scene.environment.iter().copied()).collect();
        let usual = ["speakers=74", &light, &switches];
        let machine_: Vec<_> = usual.into_iter().chain(scene.machine.iter().copied()).collect();
        let stage = Scene { settings, environment: &environment, machine: &machine_, ..scene }.open();
        Self { stage, machine, light: inside }
    }

    /// Opens it and waits until the machine is known.
    pub fn show(&self) {
        self.stage.desk.control(&Command::Toggle { name: "quick-settings".into() });
        self.stage.desk.until("the quick settings open", |report| quick(report).open);
        self.stage.settle();
    }

    /// Presses what is there in the popup, as it is laid out from the left.
    fn click(&self, x: f64, y: f64) {
        let [left, top, ..] = rect(&self.stage);
        self.stage.point(left as f64 + x, top as f64 + y);
        self.stage.click(LEFT);
        self.stage.point(300., 700.);
        self.stage.settle();
    }

    /// Presses the tile of this number, or what opens its menu.
    fn tile(&self, number: u32, menu: bool) {
        let x = 19. + f64::from(number % 2) * 188. + if menu { 157. } else { 60. };
        self.click(x, TILES + f64::from(number / 2) * 60. + 24.);
    }

    /// How far the slider at this height is filled.
    fn filled(&self, y: f64) -> usize {
        let [left, top, ..] = rect(&self.stage).map(|side| side as f64);
        let picture = self.stage.desk.capture(1);
        let fill = picture.at(left as u32 + 61, (top + y) as u32);
        // The end of the line is round.
        (61..377).take_while(|x| picture.at((left + f64::from(*x)) as u32, (top + y) as u32) == fill).count()
    }

    /// Whether the user's other programs are kept from reading the shell's memory.
    fn is_private(&self) -> bool {
        let shell = self.stage.desk.report().shell.unwrap();
        std::fs::read(format!("/proc/{shell}/environ")).is_err()
    }

    fn part(&self, scale: u32, high: i64) -> Image {
        let [x, y, width, _] = rect(&self.stage);
        let [x, y, width, height] = [x - 12, y - 12, width + 18, high].map(|side| side.max(0) as u32 * scale);
        self.stage.desk.capture(1).part((x, y, width, height))
    }
}

fn quick(report: &Report) -> &Surface {
    report.surfaces.iter().find(|surface| surface.name == "quick-settings").expect("quick settings")
}

pub fn rect(stage: &Stage) -> Rect {
    quick(&stage.desk.report()).rect.unwrap().map(|side| side.round() as i64)
}

/// On a slow machine a test takes until the next scan, which has a circle go round beside the title of the networks.
const UNTURNED: &str = "appearance.style = \"dark\"\nmotion.reduced = true";

/// Without the Settings app there is no button for it.
const SETTINGS: &[(&str, &str)] = &[("org.dwerg.Settings", "folder")];

/// The tiles by their numbers, in the order of the settings.
const WIFI: u32 = 0;
const TUNNEL: u32 = 1;
const BLUETOOTH: u32 = 2;
const PROFILE: u32 = 3;
const STYLE: u32 = 4;
const QUIET: u32 = 5;
const AWAKE: u32 = 6;
const AIRPLANE: u32 = 7;

#[test]
fn it_looks_right_in_both_schemes_at_both_scales() {
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        for scale in [1, 2] {
            let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
            let scene = Scene { outputs: &[&output], settings, apps: SETTINGS, ..Scene::default() };
            let desk = Desk::open(scene, laptop());
            desk.stage.desk.advance(ms(100));
            desk.show();
            let theirs = gnome("quick-settings", ".popup-menu-content.quick-settings")[0];
            near("the popup", rect(&desk.stage), [theirs[0], theirs[1], theirs[2], 396]);
            let mut pictures = vec![desk.part(scale, 700)];
            desk.tile(WIFI, true);
            let [.., high] = rect(&desk.stage);
            // Three networks, and no rule or way to all of them.
            assert_eq!(high, 396 + 12 + 247 - 19 - 37);
            pictures.push(desk.part(scale, 700));
            golden!("2F", &format!("quick-{scheme}-{scale}"), Image::row(&pictures));
        }
    }
}

/// A picture has whole pixels there where the popup has not.
#[test]
fn at_one_and_a_half_it_opens_with_a_menu_and_rests() {
    let desk = Desk::open(Scene { outputs: &["2880x1620*1.5"], ..Scene::default() }, laptop());
    desk.show();
    let look = || {
        let [x, y, width, _] = rect(&desk.stage).map(|side| side as f64);
        let [x, y, width, high] = [x - 12., y - 12., width + 18., 700.].map(|side| (side * 1.5) as u32);
        desk.stage.desk.capture(1).part((x, y, width, high))
    };
    let mut pictures = vec![look()];
    desk.tile(WIFI, true);
    pictures.push(look());
    golden!("2F", "quick-one-and-a-half", Image::row(&pictures));
}

#[test]
fn each_menu_says_what_there_is() {
    let machine = laptop();
    machine.ends(["yes"; 3], &[["sleep", "Files", "copies a folder", "block"]]);
    let desk = Desk::open(Scene { machine: &["headphones=80"], ..Scene::default() }, machine);
    desk.show();
    let mut pictures = Vec::new();
    for tile in [TUNNEL, BLUETOOTH, PROFILE, AWAKE] {
        desk.tile(tile, true);
        pictures.push(desk.part(1, 720));
        desk.tile(tile, true);
    }
    // The power button, and the arrow beside the volume.
    for (x, y) in [(364., 38.), (369., 83.)] {
        desk.click(x, y);
        pictures.push(desk.part(1, 720));
        desk.click(x, y);
    }
    golden!("2F", "quick-menus", Image::row(&pictures));
}

#[test]
fn each_tile_does_its_part_and_shows_what_came_of_it() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    let hears = |what: &str| assert_eq!(desk.machine.next(), what);
    let mut pictures = vec![desk.part(1, 420)];
    desk.tile(WIFI, false);
    hears("WirelessEnabled false");
    desk.tile(TUNNEL, false);
    hears("join Work");
    desk.tile(BLUETOOTH, false);
    hears("Powered false");
    desk.tile(PROFILE, false);
    hears("ActiveProfile power-saver");
    desk.tile(AWAKE, false);
    desk.tile(AIRPLANE, false);
    pictures.push(desk.part(1, 420));
    // These two are in the user's settings.
    desk.tile(QUIET, false);
    desk.stage.desk.until("it is written", |_| desk.stage.settings().contains("do-not-disturb = true"));
    desk.tile(STYLE, false);
    desk.stage.desk.until("it is written", |_| desk.stage.settings().contains("style = \"light\""));
    desk.stage.settle();
    pictures.push(desk.part(1, 420));
    for (tile, what) in [
        (WIFI, "WirelessEnabled true"),
        (TUNNEL, "leave Work"),
        (BLUETOOTH, "Powered true"),
        (PROFILE, "ActiveProfile balanced"),
    ] {
        desk.tile(tile, false);
        hears(what);
    }
    golden!("2F", "quick-tiles", Image::row(&pictures));
}

/// The switch goes between the balanced profile and the last other one, also when that is not the first.
#[test]
fn the_switch_for_the_power_mode_goes_back_to_the_one_before() {
    let machine = laptop();
    machine.profiles("performance", &["power-saver", "balanced", "performance"]);
    let desk = Desk::open(Scene::default(), machine);
    desk.show();
    for what in ["ActiveProfile balanced", "ActiveProfile performance"] {
        desk.tile(PROFILE, false);
        assert_eq!(desk.machine.next(), what);
        desk.stage.settle();
    }
}

/// The tile stands for the first of them only while none is in use.
#[test]
fn the_tile_ends_the_private_network_that_is_in_use() {
    let machine = laptop();
    machine.tunnel("Workshop");
    let desk = Desk::open(Scene::default(), machine);
    desk.show();
    desk.tile(TUNNEL, true);
    desk.click(80., TILES + 48. + 12. + 13. + 54. + 37. + 18.);
    assert_eq!(desk.machine.next(), "join Workshop");
    desk.stage.settle();
    desk.tile(TUNNEL, false);
    assert_eq!(desk.machine.next(), "leave Workshop");
}

#[test]
fn a_press_beside_everything_closes_the_menu_alone() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    desk.tile(BLUETOOTH, true);
    assert!(rect(&desk.stage)[3] > 396);
    // Between the edge and the tiles.
    desk.click(8., TILES + 24.);
    assert!(quick(&desk.stage.desk.report()).open);
    assert_eq!(rect(&desk.stage)[3], 396);
}

/// A scan takes power, and slows down what comes over the network.
#[test]
fn nobody_looks_for_networks_once_it_is_closed() {
    let scene = Scene { machine: &["scans=1"], settings: UNTURNED, ..Scene::default() };
    let desk = Desk::open(scene, laptop());
    desk.show();
    desk.tile(WIFI, true);
    // Observe both the immediate scan and the timer firing before closing the menu.
    assert_eq!(desk.machine.next(), "scan");
    assert_eq!(desk.machine.next(), "scan");
    desk.stage.desk.control(&Command::Toggle { name: "quick-settings".into() });
    desk.stage.desk.until("they close", |report| !quick(report).open);
    desk.stage.settle();
    desk.machine.asked();
    // Allow an in-flight request above, then wait for three full intervals.
    std::thread::sleep(ms(3000));
    assert_eq!(desk.machine.asked(), [""; 0]);
}

/// It looks on as soon as it is pressed, and off again once the machine has said no.
#[test]
fn a_switch_that_is_refused_goes_back() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    let before = desk.part(1, 396);
    desk.machine.refuse();
    for (tile, what) in [(WIFI, "WirelessEnabled false"), (PROFILE, "ActiveProfile power-saver")] {
        desk.tile(tile, false);
        assert_eq!(desk.machine.next(), what);
        desk.stage.settle();
        assert!(desk.part(1, 396) == before, "{what} is shown though it was refused");
    }
}

/// The services say more than one thing about each of them, and take their time for it.
#[test]
fn what_is_on_its_way_looks_so() {
    let machine = laptop();
    machine.wired(50);
    // The circle would go round for as long as it hangs.
    let settings = format!("{DARK}\nmotion.reduced = true");
    let desk = Desk::open(Scene { settings: &settings, ..Scene::default() }, machine);
    desk.show();
    desk.machine.joins(Joins::Hangs);
    // The cable has the first place.
    desk.tile(TUNNEL, true);
    let first_row = TILES + 48. + 12. + 13. + 54. + 18.;
    desk.click(80., first_row);
    let mut pictures = vec![desk.part(1, 720)];
    assert_eq!([desk.machine.next(), desk.machine.next()], ["scan", "join Harbour"]);
    desk.machine.put(fake::ADAPTER, "org.bluez.Adapter1", fake::turning_off());
    desk.machine.wired(100);
    desk.machine.battery(30., 1, 45);
    desk.machine.profiles("performance", &["balanced", "performance"]);
    desk.machine.device(1, "Mouse", "input-mouse", true, Some(20));
    desk.machine.radio(0, 1, true, false);
    desk.machine.radio(1, 2, true, false);
    desk.stage.settle();
    pictures.push(desk.part(1, 720));
    golden!("2F", "quick-on-its-way", Image::row(&pictures));
}

#[test]
fn the_bar_has_the_charge_beside_the_battery_when_it_is_to_say_so() {
    let said = format!("{DARK}\nbar.battery-percentage = true");
    let ends = |desk: &Desk, x: u32| desk.stage.bar(1, 32).part((x, 0, 260, 32));
    let desk = Desk::open(Scene { outputs: &["1280x720"], settings: DARK, ..Scene::default() }, laptop());
    desk.stage.settle();
    let without = ends(&desk, 1020);
    desk.stage.follow(&said);
    desk.stage.settle();
    let mut pictures = vec![ends(&desk, 1020)];
    assert!(pictures[0] != without);
    desk.machine.battery(100., 4, 0);
    desk.stage.desk.until("the other charge is there", |_| ends(&desk, 1020) != pictures[0]);
    desk.stage.settle();
    pictures.push(ends(&desk, 1020));
    desk.machine.battery(80., 2, 130);
    desk.stage.follow(DARK);
    desk.stage.settle();
    assert!(ends(&desk, 1020) == without);
    let arabic = Scene { outputs: &["1280x720"], settings: &said, language: "ar_EG.UTF-8", ..Scene::default() };
    let desk = Desk::open(arabic, laptop());
    desk.stage.settle();
    pictures.push(ends(&desk, 0));
    golden!("shell", "bar-battery", Image::row(&pictures));
}

/// It opens with the picture that it has, so that is always the right one, and nothing else is drawn for nobody.
#[test]
fn while_it_is_closed_only_what_it_opens_with_is_drawn() {
    let settings = format!("{DARK}\nclock.seconds = true");
    let desk = Desk::open(Scene { settings: &settings, clock: "", ..Scene::default() }, laptop());
    desk.stage.settle();
    let commits = || quick(&desk.stage.desk.report()).commits;
    let bar = || desk.stage.desk.report().surfaces.iter().find(|s| s.role == 0).unwrap().commits;
    let (before, ticks) = (commits(), bar());
    // It would be in a menu, which is not open.
    desk.machine.device(3, "Keyboard", "input-keyboard", false, None);
    desk.stage.windows[0].toplevel.set_title("Another title".into());
    desk.stage.windows[0].surface.commit();
    desk.stage.app.borrow_mut().sync();
    desk.stage.desk.until("the clock has gone on for some seconds", |_| bar() >= ticks + 3);
    assert_eq!(commits(), before);
    desk.machine.battery(79., 2, 120);
    desk.stage.desk.until("it has the other charge", |_| commits() > before);
}

/// Nothing is shown of what the machine lacks, and what comes later is there then.
#[test]
fn a_machine_without_much_has_few_tiles() {
    let machine = Fake::start();
    machine.wired(100);
    let desk = Desk::open(Scene::default(), machine);
    desk.show();
    let mut pictures = vec![desk.part(1, 420)];
    let [.., high] = rect(&desk.stage);
    assert_eq!(high, 396 - 2 * 60);
    desk.machine.bluetooth(true);
    desk.machine.wifi();
    desk.stage.settle();
    let [.., high] = rect(&desk.stage);
    assert_eq!(high, 396 - 60);
    pictures.push(desk.part(1, 420));
    golden!("2F", "quick-few", Image::row(&pictures));
}

#[test]
fn a_network_is_joined_with_the_password_that_is_written() {
    let desk = Desk::open(Scene { settings: UNTURNED, ..Scene::default() }, laptop());
    desk.show();
    desk.tile(WIFI, true);
    let row = |number: f64| TILES + 48. + 12. + 13. + 54. + 37. * number + 18.;
    // It looks for others all the while.
    let next = || std::iter::repeat_with(|| desk.machine.next()).find(|asked| asked != "scan").unwrap();
    // Its password has to be asked for.
    desk.click(80., row(2.));
    let mut pictures = vec![desk.part(1, 720)];
    desk.machine.joins(Joins::Fails(NO_SECRETS));
    for key in WORD {
        desk.stage.press(key);
    }
    desk.stage.key(BACKSPACE);
    desk.stage.key(ENTER);
    assert!(desk.machine.asked().iter().all(|asked| asked == "scan"), "it is too short to be one");
    desk.stage.press(WORD[7]);
    desk.stage.settle();
    pictures.push(desk.part(1, 720));
    desk.stage.key(ENTER);
    assert_eq!(next(), "join Lighthouse asdfghjk");
    desk.stage.settle();
    pictures.push(desk.part(1, 720));
    desk.machine.joins(Joins::Works);
    for key in WORD {
        desk.stage.press(key);
    }
    desk.stage.key(ENTER);
    assert_eq!(next(), "join Lighthouse asdfghjk");
    desk.stage.settle();
    pictures.push(desk.part(1, 720));
    golden!("2F", "quick-password", Image::row(&pictures));
    // One that is open needs none, and one that does not answer says so.
    desk.machine.joins(Joins::Fails(NO_ADDRESS));
    desk.click(80., row(2.));
    assert_eq!(next(), "join Ferry");
    desk.stage.settle();
    golden!("2F", "quick-not-joined", desk.part(1, 720));
}

/// What was written for a network is for no other one, also when that has its name.
#[test]
fn a_password_goes_with_the_network_that_it_was_written_for() {
    let machine = laptop();
    let pier = machine.network("Pier", 30, 0x100, false);
    // The circle would go round for as long as it hangs.
    let settings = format!("{DARK}\nmotion.reduced = true");
    let desk = Desk::open(Scene { settings: &settings, ..Scene::default() }, machine);
    desk.show();
    desk.tile(WIFI, true);
    let row = TILES + 48. + 12. + 13. + 54. + 37. * 3. + 18.;
    let write = || {
        desk.click(80., row);
        assert!(desk.is_private());
        WORD.iter().for_each(|key| desk.stage.press(*key));
        desk.stage.settle();
    };
    let is_forgotten = || {
        assert!(!desk.is_private());
        desk.click(80., row);
        desk.stage.key(ENTER);
        assert!(!desk.machine.asked().iter().any(|asked| asked.starts_with("join")));
        // Takes back what that press asks for.
        desk.stage.key(ESCAPE);
    };
    assert!(!desk.is_private());
    write();
    desk.machine.secure(&pier, 0x400);
    desk.stage.settle();
    is_forgotten();
    write();
    desk.tile(WIFI, false);
    desk.tile(WIFI, false);
    is_forgotten();
    // One on its way stays private when nobody looks any more.
    desk.machine.joins(Joins::Hangs);
    write();
    desk.stage.key(ENTER);
    let joins = std::iter::repeat_with(|| desk.machine.next()).find(|asked| asked.starts_with("join"));
    assert_eq!(joins.unwrap(), "join Pier asdfghjk");
    desk.stage.desk.control(&Command::Toggle { name: "quick-settings".into() });
    desk.stage.desk.until("the quick settings close", |report| !quick(report).open);
    desk.stage.settle();
    assert!(desk.is_private());
}

/// The keyboard stays on a row that is still there, and this one is another one's by then.
#[test]
fn a_row_that_the_keyboard_is_on_is_not_pressed_for_a_network_with_other_security() {
    let machine = laptop();
    let bay = machine.network("Bay", 95, 0x100, false);
    let desk = Desk::open(Scene { settings: UNTURNED, ..Scene::default() }, machine);
    desk.show();
    desk.tile(WIFI, true);
    // The one that is known is above it.
    desk.stage.key(DOWN);
    desk.stage.key(DOWN);
    desk.stage.key(ENTER);
    desk.stage.settle();
    assert!(desk.is_private(), "its password is asked for");
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    assert!(!desk.is_private());

    desk.tile(WIFI, true);
    desk.tile(WIFI, true);
    desk.stage.key(DOWN);
    desk.stage.key(DOWN);
    desk.machine.weakens(&bay);
    desk.stage.settle();
    desk.stage.key(ENTER);
    desk.stage.settle();
    assert!(!desk.is_private(), "the row was not for this one");
    assert!(!desk.machine.asked().iter().any(|asked| asked.starts_with("join")));
    desk.click(80., TILES + 48. + 12. + 13. + 54. + 37. + 18.);
    assert!(desk.is_private(), "it is there to be pressed");
}

/// One that is known stays known when it is out of reach, and nobody can write its password then.
#[test]
fn a_network_out_of_reach_asks_for_no_password() {
    let machine = laptop();
    // It is the first row.
    let bay = machine.network("Bay", 95, 0x100, true);
    let desk = Desk::open(Scene::default(), machine);
    desk.show();
    desk.tile(WIFI, true);
    desk.machine.joins(Joins::Fails(NO_SECRETS));
    desk.click(80., TILES + 48. + 12. + 13. + 54. + 18.);
    desk.stage.desk.until("its password is asked for", |_| desk.is_private());
    desk.machine.becomes(&bay, "Quay");
    desk.stage.desk.until("that is over", |_| !desk.is_private());
}

/// Everything is smaller where a menu would have no room under the rows.
#[test]
fn on_a_low_display_with_larger_text_there_is_room_for_a_menu() {
    let settings = format!("{DARK}\nfonts.scale = 1.5");
    let desk = Desk::open(Scene { outputs: &["1024x600"], settings: &settings, ..Scene::default() }, laptop());
    desk.show();
    let [_, _, wide, _] = rect(&desk.stage);
    let share = wide as f64 / 402.;
    assert!(share < 1.2, "{share}");
    desk.click((19. + 157.) * share, (TILES + 24.) * share);
    let [_, top, _, high] = rect(&desk.stage);
    assert!(top + high <= 600, "it goes on under the display");
    golden!("2F", "quick-low", desk.stage.desk.capture(1));
}

#[test]
fn a_menu_is_no_higher_than_the_display_and_fades_where_it_goes_on() {
    let machine = laptop();
    for number in 1..=20 {
        machine.network(&format!("Pier {number}"), 40 - number, 0, false);
    }
    let scene = Scene { outputs: &["1280x720"], settings: UNTURNED, ..Scene::default() };
    let desk = Desk::open(scene, machine);
    desk.show();
    desk.tile(WIFI, true);
    let ends = |stage: &Stage| {
        let [_, top, _, high] = rect(stage);
        assert!(top + high <= 720, "it goes on under the display");
    };
    ends(&desk.stage);
    let mut pictures = vec![desk.part(1, 690)];
    // Past the eight that it shows to the row for all of them, and from there to the last one.
    for downs in [9, 14] {
        for _ in 0..downs {
            desk.stage.key(DOWN);
        }
        desk.stage.settle();
        ends(&desk.stage);
        pictures.push(desk.part(1, 690));
        if downs == 9 {
            desk.stage.key(ENTER);
        }
    }
    golden!("2F", "quick-high", Image::row(&pictures));
}

#[test]
fn from_the_right_with_larger_text_it_looks_right() {
    let settings = format!("{DARK}\nfonts.scale = 1.25");
    let scene = Scene { settings: &settings, language: "ar_EG.UTF-8", ..Scene::default() };
    let desk = Desk::open(scene, laptop());
    desk.show();
    let mut pictures = vec![desk.part(1, 900)];
    let [left, top, ..] = rect(&desk.stage);
    // The arrow of the first tile, which is at the right.
    let em = |length: f64| length * 1.25;
    desk.stage.point(left as f64 + em(402. - 19. - 157.), top as f64 + em(TILES + 24.));
    desk.stage.click(LEFT);
    desk.stage.settle();
    pictures.push(desk.part(1, 900));
    golden!("2F", "quick-rtl", Image::row(&pictures));
}

#[test]
fn the_speaker_changes_shape_in_the_bar_and_beside_the_slider() {
    let held = Held::new();
    let desk = Desk::open(Scene { environment: &[&held.variable()], ..Scene::default() }, laptop());
    desk.show();
    let [x, y, ..] = rect(&desk.stage).map(|side| side as u32);
    desk.stage.point(f64::from(x + 35), f64::from(y + 83));
    let frame = |millis| {
        held.hold(millis);
        desk.stage.desk.advance(ms(60));
        let image = desk.stage.desk.capture(1);
        [image.part((1600, 0, 320, 32)), image.part((x + 27, y + 75, 16, 16))]
    };
    let before = frame(0);
    for pressed in [true, false] {
        desk.stage.desk.control(&Command::Button { code: LEFT, pressed });
    }
    desk.stage.desk.advance(ms(60));
    let middle = frame(60);
    let after = frame(500);
    for (i, place) in ["bar", "slider"].into_iter().enumerate() {
        assert!(before[i] != after[i], "mute changes the {place} icon");
        assert!(before[i] != middle[i] && middle[i] != after[i], "the {place} icon has an intermediate shape");
    }
}

#[test]
fn the_sliders_follow_the_pointer_the_wheel_and_the_keys() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    let [left, top, ..] = rect(&desk.stage).map(|side| side as f64);
    let white = |y| desk.filled(y);
    let before = white(83.);
    // Beside the handle of the volume, which jumps there and follows from then on.
    desk.stage.point(left + 218., top + 83.);
    desk.stage.button(true);
    let half = white(83.);
    assert!(half < before);
    desk.stage.point(left + 280., top + 300.);
    assert!(white(83.) > half, "it follows, also when the pointer is elsewhere");
    let mut pictures = vec![desk.part(1, 420)];
    desk.stage.button(false);
    let there = white(83.);
    desk.stage.point(left + 100., top + 83.);
    assert_eq!(white(83.), there, "nobody holds it any more");
    // The other one is the light of the display.
    desk.stage.point(left + 370., top + 123.);
    desk.stage.click(LEFT);
    desk.stage.key(LEFT_KEY);
    desk.stage.settle();
    pictures.push(desk.part(1, 420));
    golden!("2F", "quick-sliders", Image::row(&pictures));
}

/// With more than the usual volume allowed, the usual one is still easy to find.
#[test]
fn a_slider_that_goes_past_full_stays_there_for_a_while() {
    let settings = format!("{DARK}\nsound.maximum = 150");
    let desk = Desk::open(Scene { settings: &settings, ..Scene::default() }, laptop());
    desk.show();
    // The line goes from 61 to 361 or so, and two thirds of it are the usual volume.
    let at = |x: f64| {
        desk.click(x, 83.);
        desk.filled(83.)
    };
    let [before, first, last, after] = [256., 265., 273., 283.].map(at);
    assert!(before < first && first == last && last < after, "{before} {first} {last} {after}");
}

#[test]
fn a_light_that_may_not_change_is_shown_as_bright_as_it_is() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    let before = desk.filled(123.);
    std::fs::write(desk.light.join("refuses"), "").unwrap();
    desk.click(120., 123.);
    assert_eq!(desk.filled(123.), before);
    std::fs::remove_file(desk.light.join("refuses")).unwrap();
    desk.click(120., 123.);
    assert!(desk.filled(123.) < before);
}

#[test]
fn it_is_gone_through_with_the_keyboard() {
    let desk = Desk::open(Scene::default(), laptop());
    desk.show();
    // The battery, screenshot, lock and power button.
    for key in [TAB, RIGHT, RIGHT, RIGHT, ENTER] {
        desk.stage.key(key);
    }
    desk.stage.settle();
    let with_menu = rect(&desk.stage)[3];
    assert!(with_menu > 396);
    let mut pictures = vec![desk.part(1, 720)];
    desk.stage.key(DOWN);
    desk.stage.key(ENTER);
    let asks = |report: &Report| report.surfaces.iter().any(|surface| surface.name == "end-session" && surface.open);
    desk.stage.desk.until("it closes for the question", |report| !quick(report).open && asks(report));
    desk.stage.settle();
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("that closes", |report| !asks(report));
    desk.stage.settle();
    desk.show();
    assert_eq!(rect(&desk.stage)[3], 396, "it opens without the menu it had");
    // Down to the tiles, and to the menu of the first one.
    for key in [TAB, DOWN, DOWN, DOWN] {
        desk.stage.key(key);
    }
    pictures.push(desk.part(1, 720));
    desk.stage.key(SPACE);
    desk.stage.settle();
    pictures.push(desk.part(1, 720));
    golden!("2F", "quick-keyboard", Image::row(&pictures));
    // The menu first, and then all of it.
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    assert!(quick(&desk.stage.desk.report()).open);
    assert_eq!(rect(&desk.stage)[3], 396);
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("it closes", |report| !quick(report).open);
}

#[test]
fn a_click_on_the_icons_opens_it_there_and_the_bar_shows_the_machine() {
    let settings = format!("{DARK}\nbar.displays = \"all\"");
    let scene = Scene { outputs: &["1920x1080", "1920x1080"], settings: &settings, ..Scene::default() };
    let desk = Desk::open(scene, laptop());
    desk.stage.desk.control(&Command::Settings { toml: settings.clone() });
    desk.stage.settle();
    let bar = |output| desk.stage.desk.capture(output).part((1600, 0, 320, 32));
    desk.machine.joins(Joins::Works);
    let mut pictures = vec![bar(1)];
    desk.stage.point(1920. + 1880., 16.);
    desk.stage.click(LEFT);
    desk.stage.desk.until("the quick settings open", |report| quick(report).open);
    desk.stage.point(300., 700.);
    desk.stage.settle();
    assert_eq!(quick(&desk.stage.desk.report()).output, 2);
    assert!(bar(1) == pictures[0], "it is open elsewhere");
    pictures.push(bar(2));
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    desk.machine.battery(9., 2, 12);
    desk.machine.profiles("power-saver", &["power-saver", "balanced"]);
    desk.machine.radio(0, 1, true, false);
    desk.machine.radio(1, 2, true, false);
    desk.stage.settle();
    pictures.push(bar(1));
    golden!("2F", "status", Image::row(&pictures));
}

/// The tile, its menu with a slider, and the keys with what is shown for them.
#[test]
fn the_keys_get_brighter_from_the_tile_the_slider_and_their_keys() {
    let machine = laptop();
    machine.keys(11, 22);
    let desk = Desk::open(Scene { machine: &["osd=60"], ..Scene::default() }, machine);
    desk.show();
    let keys = AIRPLANE;
    desk.tile(keys, false);
    assert_eq!(desk.machine.next(), "keys 0");
    desk.tile(keys, false);
    assert_eq!(desk.machine.next(), "keys 11", "as bright as they were");
    desk.tile(keys, true);
    let slider = TILES + 4. * 60. + 12. + 13. + 54. + 18.;
    // The end of it.
    desk.click(19. + 13. + 6. + 317., slider);
    assert_eq!(desk.machine.next(), "keys 22");
    let mut pictures = vec![desk.part(1, 720)];
    desk.stage.key(ESCAPE);
    desk.stage.key(ESCAPE);
    desk.stage.desk.until("it closes", |report| !quick(report).open);
    // `KEY_KBDILLUMDOWN` and `KEY_KBDILLUMTOGGLE` of `linux/input-event-codes.h`.
    desk.stage.key(229);
    assert_eq!(desk.machine.next(), "keys 21");
    desk.stage.key(228);
    assert_eq!(desk.machine.next(), "keys 0");
    desk.stage.key(228);
    assert_eq!(desk.machine.next(), "keys 21");
    desk.stage.settle();
    pictures.push(desk.stage.desk.capture(1).part((750, 360, 420, 720)));
    golden!("2F", "quick-keys", Image::row(&pictures));
}

#[test]
fn the_menu_that_ends_the_session_has_the_picture_of_the_user() {
    let home = tempfile::tempdir().unwrap();
    let green = image::RgbaImage::from_pixel(8, 8, image::Rgba([0x2e, 0xc2, 0x7e, 255]));
    green.save_with_format(home.path().join(".face"), image::ImageFormat::Png).unwrap();
    let home = format!("HOME={}", home.path().display());
    let desk = Desk::open(Scene { environment: &[&home], ..Scene::default() }, laptop());
    desk.show();
    desk.click(364., 38.);
    let [left, top, ..] = rect(&desk.stage);
    // The middle of the circle beside the title.
    let middle = (left as u32 + 19 + 13 + 21, top as u32 + 57 + 12 + 13 + 21);
    desk.stage
        .desk
        .until("the picture is read", |_| desk.stage.desk.capture(1).at(middle.0, middle.1) == [0x2e, 0xc2, 0x7e, 255]);
}

#[test]
fn the_power_menu_has_the_machine_sleep_and_asks_before_the_session_ends() {
    let desk = Desk::open(Scene::default(), laptop());
    // The first row, and the last one under the rule, with three before it.
    let row = |under: f64| {
        desk.show();
        desk.click(364., 38.);
        desk.click(80., 57. + 12. + 13. + 54. + under + 18.);
        desk.stage.desk.until("they close", |report| !quick(report).open);
        desk.stage.settle();
    };
    row(0.);
    assert_eq!(desk.machine.next(), "suspend");
    row(3. * 37. + 19.);
    let asks = |report: &Report| report.surfaces.iter().any(|surface| surface.name == "end-session" && surface.open);
    desk.stage.desk.until("it is asked", asks);
}

#[test]
fn the_button_before_the_lock_opens_the_settings() {
    let desk = Desk::open(Scene { apps: SETTINGS, ..Scene::default() }, laptop());
    desk.show();
    desk.click(264., 38.);
    desk.stage.desk.until("they close", |report| !quick(report).open);
    let started = desk.stage.folder().join(SETTINGS[0].0);
    desk.stage.desk.until("the app has started", |_| started.exists());
}

#[test]
fn the_button_beside_it_locks() {
    let desk = Desk::open(Scene::default(), laptop());
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("mode"), "works").unwrap();
    let lock = [program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
    desk.stage.desk.control(&Command::LockProgram(lock.into()));
    desk.show();
    let [left, top, ..] = rect(&desk.stage);
    desk.stage.point(left as f64 + 316., top as f64 + 38.);
    desk.stage.click(LEFT);
    desk.stage.desk.until("it is locked and they are closed", |report| report.locked.0 && !quick(report).open);
}

/// A menu opens, turns round halfway, and opens again.
#[test]
fn a_menu_moves_and_can_be_turned_round() {
    let held = Held::new();
    let desk = Desk::open(Scene { environment: &[&held.variable()], ..Scene::default() }, laptop());
    desk.show();
    held.hold(0);
    let [x, y, ..] = rect(&desk.stage).map(|side| side as u32);
    // The shell draws with every frame for as long as anything moves, so there is no end to wait for.
    let at = |milliseconds: u32| {
        held.hold(milliseconds);
        desk.stage.desk.advance(ms(60));
        desk.stage.desk.capture(1).part((x - 12, y - 12, 420, 640))
    };
    let click = || {
        let arrow = (f64::from(x) + 19. + 157., f64::from(y) + TILES + 60. + 24.);
        desk.stage.desk.control(&Command::Pointer { x: arrow.0, y: arrow.1 });
        desk.stage.desk.advance(ms(60));
        for pressed in [true, false] {
            desk.stage.desk.control(&Command::Button { code: LEFT, pressed });
        }
        // The spring begins at the time that there is.
        desk.stage.desk.advance(ms(60));
    };
    let mut pictures = vec![at(1000)];
    click();
    pictures.extend([1050, 1120].map(&at));
    click();
    pictures.extend([1150, 1220].map(&at));
    click();
    pictures.push(at(3000));
    golden!("2F", "quick-motion", Image::row(&pictures));
}

/// The circle at a network that is being joined goes round.
#[test]
fn a_network_that_is_being_joined_turns() {
    let held = Held::new();
    let desk = Desk::open(Scene { environment: &[&held.variable()], ..Scene::default() }, laptop());
    desk.show();
    held.hold(0);
    desk.machine.joins(Joins::Hangs);
    let [x, y, ..] = rect(&desk.stage).map(|side| side as f64);
    // It draws with every frame from then on, so there is no end to wait for.
    let press = |place: [f64; 2]| {
        desk.stage.desk.control(&Command::Pointer { x: x + place[0], y: y + place[1] });
        desk.stage.desk.advance(ms(60));
        for pressed in [true, false] {
            desk.stage.desk.control(&Command::Button { code: LEFT, pressed });
        }
        desk.stage.desk.advance(ms(60));
    };
    let at = |milliseconds: u32| {
        held.hold(milliseconds);
        desk.stage.desk.advance(ms(60));
        desk.part(1, 720)
    };
    press([19. + 157., TILES + 24.]);
    at(3000);
    press([80., TILES + 48. + 12. + 13. + 54. + 18.]);
    desk.stage.desk.control(&Command::Pointer { x: 300., y: 700. });
    let joins = || desk.machine.asked().iter().any(|asked| asked == "join Harbour");
    desk.stage.desk.until("it is asked for", |_| joins());
    // It goes round once a second. What comes with it, as the words, is there at a time of its own.
    let mut last = at(6000);
    let is_all = (7..40).any(|second| {
        let again = at(second * 1000);
        std::mem::replace(&mut last, again) == last
    });
    assert!(is_all, "more than the circle moves");
    assert!(at(40_250) != last, "the circle stands still");
}

/// It opens on the next frames, with what the machine has said while it was closed.
#[test]
fn it_opens_at_once() {
    let desk = Desk::open(Scene::default(), laptop());
    let before = desk.stage.desk.capture(1);
    let is_there = |picture: &Image| picture.at(1700, 300) != before.at(1700, 300);
    let open = || drop(desk.stage.desk.control(&Command::Toggle { name: "quick-settings".into() }));
    let frames = desk.stage.desk.latency(1, open, is_there);
    budget!("2F", "quick-latency", frames);
}

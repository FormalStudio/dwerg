//! What comes from outside of the shell: apps that find something, the user's files and the games of Steam.

use std::{
    collections::HashMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use async_io::{Timer, block_on};
use dwerg_test::Image;
use zbus::{Connection, connection::Builder, interface, zvariant::Value};

use super::*;
use crate::quick::laptop;

/// Finds two things for any text and shows them, each once it may.
struct Finds {
    app: &'static str,
    may: Arc<AtomicBool>,
    may_show: Arc<AtomicBool>,
    asked: mpsc::Sender<String>,
}

async fn once(may: &AtomicBool) {
    while !may.load(Ordering::Relaxed) {
        Timer::after(Duration::from_millis(5)).await;
    }
}

#[interface(name = "org.gnome.Shell.SearchProvider2")]
impl Finds {
    async fn get_initial_result_set(&self, words: Vec<String>) -> Vec<String> {
        self.asked.send(format!("{} finds {}", self.app, words.join(" "))).unwrap();
        once(&self.may).await;
        vec!["1".into(), "2".into()]
    }

    fn get_subsearch_result_set(&self, before: Vec<String>, _words: Vec<String>) -> Vec<String> {
        before
    }

    fn get_result_metas(&self, ids: Vec<String>) -> Vec<HashMap<&'static str, Value<'static>>> {
        let said = |id: String| {
            HashMap::from([
                ("name", Value::from(format!("{} report {id}", self.app))),
                ("description", Value::from("Changed yesterday, with the figures of the last quarter of the year")),
                ("id", Value::from(id)),
            ])
        };
        ids.into_iter().map(said).collect()
    }

    async fn activate_result(&self, id: String, words: Vec<String>, _time: u32) {
        self.asked.send(format!("{} shows {id} of {}", self.app, words.join(" "))).unwrap();
        once(&self.may_show).await;
    }

    fn launch_search(&self, _words: Vec<String>, _time: u32) {}
}

fn provider(address: &str, finds: Finds) -> Connection {
    let name = format!("org.example.{}", finds.app);
    let begin = async { Builder::address(address)?.name(name)?.serve_at("/search", finds)?.build().await };
    block_on(begin).unwrap()
}

/// Has the search ask these apps from the next time that the overview opens.
fn install(stage: &Stage, apps: &[&str]) {
    let folder = stage.folder().join("gnome-shell/search-providers");
    fs::create_dir_all(&folder).unwrap();
    for app in apps {
        let text = format!(
            "[Shell Search Provider]\nDesktopId=org.example.{app}.desktop\nBusName=org.example.{app}\n\
             ObjectPath=/search\nVersion=2\n"
        );
        fs::write(folder.join(format!("{app}.ini")), text).unwrap();
    }
}

/// The first and the last line that differ.
fn changed(one: &Image, other: &Image) -> (u32, u32) {
    let row = one.width as usize * 4;
    let lines = one.pixels.chunks(row).zip(other.pixels.chunks(row)).enumerate();
    let differ: Vec<_> = lines.filter(|(_, (one, other))| one != other).map(|(at, _)| at as u32).collect();
    (differ[0], *differ.last().unwrap())
}

const APPS: [(&str, &str); 3] =
    [("Report", "x-office-document"), ("Paper", "accessories-text-editor"), ("Slow", "x-office-calendar")];

#[test]
fn a_slow_app_adds_to_the_end_and_moves_nothing() {
    let machine = laptop();
    let (asked, hears) = mpsc::channel();
    let may = [true, false].map(|may| Arc::new(AtomicBool::new(may)));
    let runs = |app, may: &Arc<AtomicBool>| {
        let may_show = Arc::new(AtomicBool::new(true));
        provider(&machine.address, Finds { app, may: may.clone(), may_show, asked: asked.clone() })
    };
    let _runs = [runs("Paper", &may[0]), runs("Slow", &may[1])];
    let bus = format!("DBUS_SESSION_BUS_ADDRESS={}", machine.address);
    let off = "appearance.style = \"dark\"\noverview.providers = ['-org.example.Slow', '-org.example.Paper']";
    let results = |stage: &Stage| crop(&stage.desk.capture(1), 44, 556);
    let stage = Scene {
        settings: off,
        apps: &APPS,
        windows: &["Paper", "Notes"],
        // A busy machine needs longer to come to rest than an app may take.
        environment: &[&bus, "XDG_DATA_DIRS=/nonexistent", "STAGE_ANSWERS=600000"],
        ..Scene::default()
    }
    .open();
    install(&stage, &["Paper", "Slow"]);

    stage.overview(1);
    query(&stage, "report");
    let alone = results(&stage);
    assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Empty), "both are off");
    stage.key(ESCAPE);
    stage.overview(0);

    // The slow one is the first of the two for the user. The pin is what the shell draws of the new settings.
    stage.follow(
        "appearance.style = \"dark\"\ndock.pinned = ['org.example.Report']\noverview.providers = ['org.example.Slow']",
    );
    stage.overview(1);
    query(&stage, "report");
    let soon = results(&stage);
    let mut both = [hears.recv().unwrap(), hears.recv().unwrap()];
    both.sort();
    assert_eq!(both, ["Paper finds report", "Slow finds report"]);
    let before = stage.drawn();
    may[1].store(true, Ordering::Relaxed);
    stage.desk.until("the slow one is there", |_| stage.drawn() != before);
    stage.rest(|_| true);
    let late = results(&stage);
    let (first, last) = changed(&alone, &soon);
    let below = changed(&soon, &late).0;
    assert!(first > 146 && below > last, "the first are from {first} to {last}, and the late ones from {below}");

    stage.key(DOWN);
    stage.key(ENTER);
    assert_eq!(hears.recv_timeout(Duration::from_secs(10)).unwrap(), "Paper shows 1 of report");
    let in_front =
        |report: &dwerg_test::Report| report.windows.last().is_some_and(|(_, id, _)| id == "org.example.Paper");
    stage.desk.until("its window is in front", in_front);
    golden!("3C", "search-providers", late);
}

/// The app of the window that was used last.
fn used(stage: &Stage) -> String {
    stage.desk.report().windows.pop().unwrap().1
}

/// Chooses a result of an app that has a window at the back, does something before the app has answered, and says what is
/// so once the app's window would have come to the front.
fn while_it_answers(does: impl FnOnce(&Stage), so: impl FnOnce(&Stage)) {
    let machine = laptop();
    let (asked, hears) = mpsc::channel();
    let [may, may_show] = [true, false].map(|may| Arc::new(AtomicBool::new(may)));
    let _runs = provider(&machine.address, Finds { app: "Paper", may, may_show: may_show.clone(), asked });
    let bus = format!("DBUS_SESSION_BUS_ADDRESS={}", machine.address);
    let stage = Scene {
        apps: &APPS[1..2],
        windows: &["Paper", "Files", "Notes"],
        environment: &[&bus, "XDG_DATA_DIRS=/nonexistent", "STAGE_ANSWERS=600000"],
        ..Scene::default()
    }
    .open();
    install(&stage, &["Paper"]);
    stage.overview(1);
    query(&stage, "report");
    stage.key(ENTER);
    let heard = [(); 2].map(|()| hears.recv_timeout(Duration::from_secs(10)).unwrap());
    assert_eq!(heard, ["Paper finds report", "Paper shows 1 of report"]);
    assert_eq!(used(&stage), "org.example.Notes", "the app has not answered yet");
    does(&stage);
    may_show.store(true, Ordering::Relaxed);
    // An app has 300 ms to open a window of its own.
    std::thread::sleep(Duration::from_secs(2));
    stage.rest(|_| true);
    so(&stage);
}

#[test]
fn a_result_leaves_the_focus_with_the_window_that_the_user_went_to_meanwhile() {
    let switch = |stage: &Stage| {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.press(TAB);
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
        stage.rest(|_| true);
        assert_eq!(used(stage), "org.example.Files");
    };
    while_it_answers(switch, |stage| assert_eq!(used(stage), "org.example.Files"));
}

#[test]
fn a_result_does_not_end_a_switch_that_began_meanwhile() {
    let hold = |stage: &Stage| {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.key(TAB);
    };
    while_it_answers(hold, |stage| {
        assert_eq!(used(stage), "org.example.Notes", "Alt is still held");
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
        assert_eq!(used(stage), "org.example.Files");
    });
}

#[test]
fn a_result_does_not_close_the_overview_that_the_user_opened_meanwhile() {
    let open = std::cell::OnceCell::new();
    let opens = |stage: &Stage| {
        let desktop = stage.desk.capture(1);
        stage.overview(1);
        let overview = stage.desk.capture(1);
        assert!(overview != desktop);
        open.set(overview).ok().unwrap();
    };
    while_it_answers(opens, |stage| {
        assert_eq!(used(stage), "org.example.Notes");
        assert!(Some(&stage.desk.capture(1)) == open.get(), "the overview is not as it was");
    });
}

/// A folder with programs that leave what they were given.
fn programs(names: &[&str]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    for name in names {
        let file = folder.path().join(name);
        let said = folder.path().join(format!("{name}.said"));
        fs::write(&file, format!("#!/bin/sh\necho \"$@\" > \"{}\"\n", said.display())).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    folder
}

fn said(stage: &Stage, folder: &Path, name: &str) -> String {
    let file = folder.join(format!("{name}.said"));
    let text = || fs::read_to_string(&file).unwrap_or_default();
    stage.desk.until("the program has run", |_| text().ends_with('\n'));
    text().trim().into()
}

#[test]
fn a_file_and_a_game_are_found_by_their_names() {
    let programs = programs(&["gio", "steam"]);
    let path = format!("PATH={}:{}", programs.path().display(), std::env::var("PATH").unwrap());
    let stage = Scene { windows: &[], environment: &[&path, "XDG_DATA_DIRS=/nonexistent"], ..Scene::default() }.open();
    let home = stage.folder().join("home");
    let (plan, games) = (home.join("Documents/Garden plan.odt"), stage.folder().join("Steam/steamapps"));
    fs::create_dir_all(plan.parent().unwrap()).unwrap();
    fs::write(&plan, "").unwrap();
    fs::create_dir_all(&games).unwrap();
    let game = r#""AppState" { "appid" "620" "name" "Garden Portal" "StateFlags" "4" "installdir" "Portal" }"#;
    fs::write(games.join("appmanifest_620.acf"), game).unwrap();

    stage.overview(1);
    query(&stage, "garden plan");
    stage.key(ENTER);
    assert_eq!(said(&stage, programs.path(), "gio"), format!("open {}", plan.display()));

    stage.overview(1);
    query(&stage, "garden portal");
    stage.key(ENTER);
    assert_eq!(said(&stage, programs.path(), "steam"), "steam://rungameid/620");

    // The grid is for apps. Both are there with the same picture as a desktop without the game.
    stage.overview(2);
    let with = stage.desk.capture(1);
    stage.overview(0);
    fs::remove_file(games.join("appmanifest_620.acf")).unwrap();
    stage.overview(2);
    assert!(with == stage.desk.capture(1), "the game is in the grid");
}

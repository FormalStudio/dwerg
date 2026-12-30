//! Search providers on a bus of the test's own, a home folder with games, and one with files.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod fake;

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use async_io::{Timer, block_on};
use dwerg_services::{
    apps::{Apps, Session},
    files, games,
    search::{self, Answers, Found, Provider, Question, Search},
};
use fake::Fake;
use zbus::{Connection, connection::Builder, interface, zvariant::Value};

/// A provider that finds as many things as the first word has letters, after a while. For two letters it finds nothing.
struct Finds {
    app: &'static str,
    takes: Duration,
    asked: Sender<String>,
}

type Said = HashMap<&'static str, Value<'static>>;

#[interface(name = "org.gnome.Shell.SearchProvider2")]
impl Finds {
    async fn get_initial_result_set(&self, words: Vec<String>) -> Vec<String> {
        self.asked.try_send(format!("{} initial {}", self.app, words.join(" "))).unwrap();
        Timer::after(self.takes).await;
        let finds = if words[0].len() < 3 { 0 } else { words[0].len() };
        (0..finds).map(|at| format!("{}{at}", words[0])).collect()
    }

    async fn get_subsearch_result_set(&self, before: Vec<String>, words: Vec<String>) -> Vec<String> {
        self.asked.try_send(format!("{} sub {} of {}", self.app, words.join(" "), before.len())).unwrap();
        before.into_iter().take(1).collect()
    }

    async fn get_result_metas(&self, ids: Vec<String>) -> Vec<Said> {
        self.asked.try_send(format!("{} metas {}", self.app, ids.join(" "))).unwrap();
        let said = |id: String| {
            let name = Value::from(format!("The {id}"));
            HashMap::from([("id", Value::from(id)), ("name", name), ("clipboardText", Value::from("copied"))])
        };
        ids.into_iter().map(said).chain([HashMap::from([("id", Value::from("without a name"))])]).collect()
    }

    async fn activate_result(&self, id: String, words: Vec<String>, time: u32) {
        self.asked.try_send(format!("{} activate {id} {} {time}", self.app, words.join(" "))).unwrap();
    }

    async fn launch_search(&self, words: Vec<String>, time: u32) {
        self.asked.try_send(format!("{} launch {} {time}", self.app, words.join(" "))).unwrap();
    }
}

struct Stage {
    folder: tempfile::TempDir,
    machine: Fake,
    asked: Receiver<String>,
    _runs: Vec<Connection>,
}

fn file(app: &str, more: &str) -> String {
    let path = format!("/{}/Search", app.replace('.', "/"));
    format!("[Shell Search Provider]\nDesktopId={app}.desktop\nBusName={app}\nObjectPath={path}\n{more}")
}

/// Providers by their app and how long each takes.
async fn stage(providers: &[(&'static str, Duration)]) -> Stage {
    let folder = tempfile::tempdir().unwrap();
    let machine = Fake::start();
    let (tells, asked) = async_channel::unbounded();
    let mut runs = Vec::new();
    for (app, takes) in providers {
        fs::write(folder.path().join(format!("{app}.ini")), file(app, "Version=2\n")).unwrap();
        let finds = Finds { app: app.rsplit('.').next().unwrap(), takes: *takes, asked: tells.clone() };
        let path = format!("/{}/Search", app.replace('.', "/"));
        let bus = Builder::address(&*machine.address).unwrap().name(*app).unwrap().serve_at(path, finds).unwrap();
        runs.push(bus.build().await.unwrap());
    }
    Stage { folder, machine, asked, _runs: runs }
}

impl Stage {
    async fn search(&self) -> (Search, Vec<Provider>) {
        let bus = Builder::address(&*self.machine.address).unwrap().build().await.unwrap();
        (Search::on(bus), search::read(&[self.folder.path().to_owned()]))
    }

    fn heard(&self) -> Vec<String> {
        std::iter::from_fn(|| self.asked.try_recv().ok()).collect()
    }
}

fn ask(search: &Search, of: &[Provider], text: &str) -> Answers<(String, Found)> {
    Answers::new(of.iter().map(|of| {
        let (answer, app) = (search.ask(of, text), of.app.clone());
        Box::pin(async move { Some((app, answer.await?)) }) as Question<_>
    }))
}

fn names(found: &[(String, Found)]) -> Vec<(&str, usize, usize)> {
    found.iter().map(|(app, found)| (&**app, found.hits.len(), found.others)).collect()
}

const FAST: Duration = Duration::ZERO;
const NEVER: Duration = Duration::from_secs(600);

#[test]
fn quick_answers_come_together_in_the_users_order_and_a_slow_one_after_them() {
    block_on(async {
        let slow = Duration::from_millis(700);
        let stage = stage(&[("org.a.Slow", slow), ("org.b.Notes", FAST), ("org.c.Hangs", NEVER)]).await;
        let (search, all) = stage.search().await;
        // The user's order has the slow one first.
        let began = Instant::now();
        let mut answers = ask(&search, &all, "cheeses");
        assert_eq!(names(&answers.next().await.unwrap()), [("org.b.Notes", 5, 2)]);
        assert!(began.elapsed() < slow, "nobody waits for the slow one");
        assert!(answers.is_open());
        assert_eq!(names(&answers.next().await.unwrap()), [("org.a.Slow", 5, 2)]);
        assert_eq!(answers.next().await, None, "the one that hangs is left out");
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());

        let mut both = ask(&search, &all[1..2], "tea");
        let first = both.next().await.unwrap();
        let hit = &first[0].1.hits[0];
        assert_eq!((&*hit.id, &*hit.name, hit.copies.as_deref()), ("tea0", "The tea0", Some("copied")));
        assert_eq!(both.next().await, None);
    });
}

#[test]
fn answers_that_come_soon_are_in_the_order_of_the_questions() {
    block_on(async {
        let stage = stage(&[("org.a.Later", Duration::from_millis(30)), ("org.b.Sooner", FAST)]).await;
        let (search, all) = stage.search().await;
        let first = ask(&search, &all, "tea").next().await.unwrap();
        assert_eq!(names(&first), [("org.a.Later", 3, 0), ("org.b.Sooner", 3, 0)]);
        let none = ask(&search, &[], "tea").next().await;
        assert_eq!(none, Some(vec![]), "there is an answer also when nobody is asked");
    });
}

#[test]
fn another_text_takes_the_question_back_and_more_of_it_asks_within_what_was_found() {
    block_on(async {
        let stage = stage(&[("org.a.Notes", Duration::from_millis(400))]).await;
        let (search, all) = stage.search().await;
        let mut old = ask(&search, &all, "tea");
        assert_eq!(old.next().await, Some(vec![]), "it is still on its way");
        assert_eq!(stage.heard(), ["Notes initial tea"]);
        drop(old);
        // One that is replaced within a moment is never asked.
        drop(ask(&search, &all, "cof"));
        let mut new = ask(&search, &all, "coffee");
        new.next().await;
        assert_eq!(names(&new.next().await.unwrap()), [("org.a.Notes", 5, 1)]);
        let metas = "Notes metas coffee0 coffee1 coffee2 coffee3 coffee4";
        assert_eq!(stage.heard(), ["Notes initial coffee", metas], "nothing more is asked of the old text");

        let mut more = ask(&search, &all, "coffee black");
        assert_eq!(names(&more.next().await.unwrap()), [("org.a.Notes", 1, 0)]);
        assert_eq!(stage.heard(), ["Notes sub coffee black of 6", "Notes metas coffee0"]);
        search.forget();
        ask(&search, &all, "coffee black x").next().await;
        assert_eq!(stage.heard(), ["Notes initial coffee black x"]);
    });
}

#[test]
fn a_provider_that_finds_nothing_for_two_letters_is_asked_again_for_three() {
    block_on(async {
        let stage = stage(&[("org.a.Notes", FAST)]).await;
        let (search, all) = stage.search().await;
        assert_eq!(ask(&search, &all, "ca").next().await, Some(vec![]));
        assert_eq!(stage.heard(), ["Notes initial ca"]);
        assert_eq!(names(&ask(&search, &all, "cat").next().await.unwrap()), [("org.a.Notes", 3, 0)]);
        assert_eq!(stage.heard(), ["Notes initial cat", "Notes metas cat0 cat1 cat2"]);
    });
}

#[test]
fn a_choice_and_the_whole_search_go_to_the_app() {
    block_on(async {
        let stage = stage(&[("org.a.Notes", FAST)]).await;
        let (search, all) = stage.search().await;
        search.activate(&all[0], "tea1", " green  tea").await.unwrap();
        search.launch(&all[0], "green tea").await.unwrap();
        assert_eq!(stage.heard(), ["Notes activate tea1 green tea 0", "Notes launch green tea 0"]);
    });
}

#[test]
fn files_say_who_can_be_asked() {
    let folder = tempfile::tempdir().unwrap();
    let [own, shared] = ["own", "shared"].map(|name| folder.path().join(name));
    let write = |folder: &Path, name: &str, text: &str| {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(name), text).unwrap();
    };
    write(&shared, "a.ini", &file("org.a.Old", "Version=1\n"));
    write(&shared, "b.ini", &file("org.b.Notes", "Version=2\nDefaultDisabled=true\n"));
    write(&shared, "c.ini", &file("org.c.Shared", "Version=2\n"));
    write(&own, "c.ini", &file("org.c.Own", "Version=2\n"));
    write(&own, "d.txt", &file("org.d.Other", "Version=2\n"));
    write(&own, "e.ini", "[Shell Search Provider]\nVersion=2\n");
    let found = search::read(&[own, shared, folder.path().join("none")]);
    let found: Vec<_> = found.iter().map(|one| (&*one.app, one.on)).collect();
    assert_eq!(found, [("org.b.Notes", false), ("org.c.Own", true)]);
}

fn write(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn manifest(number: u32, name: &str, flags: u32) -> String {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{number}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\
         \t\"UserConfig\"\n\t{{\n\t\t\"name\"\t\t\"wrong\"\n\t}}\n}}\n"
    )
}

#[test]
fn the_games_of_steam_and_heroic_are_apps_with_their_pictures() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let steam = home.join(".local/share/Steam");
    let other = home.join("Games \"fast\"");
    let folders = format!(
        "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\"{}\"\n\t}} // a comment\n\t\"1\"\n\t{{\n\t\t\"path\"\t\"{}\"\n\
         \t\t\"apps\" {{ \"30\" \"100\" }}\n\t}}\n}}\n",
        steam.display(),
        other.display().to_string().replace('"', "\\\"")
    );
    write(&steam.join("steamapps/libraryfolders.vdf"), &folders);
    write(&steam.join("steamapps/appmanifest_10.acf"), &manifest(10, "Half \\\"Life\\\"", 4));
    write(&steam.join("steamapps/appmanifest_11.acf"), &manifest(11, "Half There", 1026));
    write(&steam.join("steamapps/appmanifest_12.acf"), &manifest(12, "Proton 9.0", 4));
    write(&steam.join("steamapps/appmanifest_13.acf"), "\"AppState\" { \"appid\" \"13");
    write(&steam.join("steamapps/appmanifest_20.acf"), &manifest(20, "Portal", 6));
    write(&other.join("steamapps/appmanifest_30.acf"), &manifest(30, "Celeste", 4));
    let cache = steam.join("appcache/librarycache");
    write(&cache.join("10/header.jpg"), "");
    write(&cache.join("10/0123/library_600x900.jpg"), "");
    write(&home.join(".local/share/icons/hicolor/32x32/apps/steam_icon_30.png"), "");
    let heroic = home.join(".config/heroic");
    let epic = r#"{"Fig": {"title": "Fig & Friends", "is_dlc": false}, "Hat": {"title": "A Hat", "is_dlc": true}}"#;
    write(&heroic.join("legendaryConfig/legendary/installed.json"), epic);
    write(&heroic.join("icons/Fig.png"), "");
    write(&heroic.join("gog_store/installed.json"), r#"{"installed": [{"appName": "14", "is_dlc": false}]}"#);
    write(&heroic.join("store_cache/gog_library.json"), r#"{"games": [{"app_name": "14", "title": "Old Quest"}]}"#);
    let own =
        r#"{"games": [{"app_name": "x", "title": "Mine", "is_installed": true}, {"app_name": "y", "title": "Not"}]}"#;
    write(&heroic.join("sideload_apps/library.json"), own);

    let variable = |name: &str| (name == "HOME").then(|| home.display().to_string());
    let found = games::read(&games::Places::new(variable));
    let mut said: Vec<_> = found.iter().map(|game| (&*game.name, &*game.id, game.exec.join(" "))).collect();
    said.sort();
    let url = |rest: &str| format!("gio open heroic://launch?appName={rest}");
    assert_eq!(
        said,
        [
            ("Celeste", "steam_app_30", "steam steam://rungameid/30".to_owned()),
            ("Fig & Friends", "heroic_Fig", url("Fig&runner=legendary")),
            ("Half \"Life\"", "steam_app_10", "steam steam://rungameid/10".to_owned()),
            ("Mine", "heroic_x", url("x&runner=sideload")),
            ("Old Quest", "heroic_14", url("14&runner=gog")),
            ("Portal", "steam_app_20", "steam steam://rungameid/20".to_owned()),
        ]
    );
    let icon = |id: &str| found.iter().find(|game| game.id == id).unwrap().icon.clone();
    assert_eq!(icon("steam_app_10"), cache.join("10/0123/library_600x900.jpg").display().to_string());
    assert_eq!(icon("steam_app_30"), "steam_icon_30");
    assert_eq!(icon("heroic_Fig"), heroic.join("icons/Fig.png").display().to_string());

    // Steam makes a desktop file for a game when the user asks it to, and so does Heroic.
    let folder = home.join("applications");
    let entry = |name: &str, exec: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n");
    write(&folder.join("Portal.desktop"), &entry("My Portal", "steam steam://rungameid/20"));
    write(&folder.join("Fig.desktop"), &entry("My Fig", "xdg-open \"heroic://launch?appName=Fig&runner=legendary\""));
    write(&folder.join("Quest.desktop"), &entry("My Quest", "xdg-open heroic://launch/gog/14"));
    let mut apps = Apps::read(&[folder], &Session::default());
    for _ in 0..2 {
        apps.set_games(&found);
        let names: Vec<_> = apps.iter().map(|app| &*app.name).collect();
        assert_eq!(names, ["My Fig", "My Portal", "My Quest", "Mine", "Half \"Life\"", "Celeste"]);
    }
    assert_eq!(apps.of_window("steam_app_10").unwrap().name, "Half \"Life\"");
    assert_eq!(apps.of_window("steam_app_20").unwrap().name, "My Portal");
    apps.set_games(&[]);
    assert_eq!(apps.iter().count(), 3);
}

#[test]
fn files_are_found_by_their_names_and_the_search_can_be_ended() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    for file in [
        "Documents/2026/tax report.pdf",
        "Documents/tax report.odt",
        "report/notes.txt",
        ".cache/report.txt",
        "code/node_modules/report/index.js",
        "code/target/report.o",
        "code/target/CACHEDIR.TAG",
    ] {
        write(&home.join(file), "");
    }
    std::os::unix::fs::symlink(home, home.join("again")).unwrap();
    let rank = |name: &str| name.contains("report").then(|| if name == "report" { 9 } else { 1 });
    let ends = AtomicBool::new(false);
    let found = files::find(home, 9, rank, &ends);
    let names: Vec<_> = found.iter().map(|file| &*file.name).collect();
    assert_eq!(names, ["report", "tax report.odt", "tax report.pdf"]);
    assert_eq!(found[2].path, home.join("Documents/2026/tax report.pdf"));
    assert_eq!(files::find(home, 1, rank, &ends).len(), 1);

    let wait = files::Wait::default();
    let ends = wait.ends();
    drop(wait);
    assert_eq!(files::find(home, 9, rank, &ends), []);
}

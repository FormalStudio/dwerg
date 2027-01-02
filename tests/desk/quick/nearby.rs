//! AirDrop and Quick Share in the real shell, over a PolyDrop of the test's own.

use std::{fs, os::unix::fs::PermissionsExt};

use async_io::block_on;
use dwerg_test::Report;

use super::{
    polydrop::{File, PolyDrop},
    *,
};

/// The tile after all others, alone in its row, which makes the popup this much higher.
const TILE: u32 = 8;
const ROW: i64 = 60;
const HIGH: i64 = 396;
/// The middle of the first row in the menu of that tile, and how far it is to the next.
const FIRST: f64 = TILES + 4. * 60. + 48. + 12. + 13. + 54. + 18.;
const NEXT: f64 = 37.;

fn open(scene: Scene) -> (Desk, PolyDrop) {
    let environment: Vec<_> = scene.environment.iter().copied().chain(["STAGE_AGENTS=1"]).collect();
    let desk = Desk::open(Scene { environment: &environment, apps: SETTINGS, ..scene }, laptop());
    let bus = zbus::connection::Builder::address(&*desk.machine.address).unwrap();
    let polydrop = block_on(async { PolyDrop::new(bus.build().await.unwrap()).await });
    (desk, polydrop)
}

fn is_high(desk: &Desk, high: i64) {
    desk.stage.desk.until("the popup is as high as that", |_| (rect(&desk.stage)[3] - high).abs() <= 1);
    desk.stage.settle();
}

#[test]
fn the_tile_shows_the_computer_for_a_while_and_hides_it() {
    let mut wrong = Vec::new();
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        let (desk, polydrop) = open(Scene { settings, ..Scene::default() });
        desk.show();
        is_high(&desk, HIGH);
        block_on(polydrop.runs());
        is_high(&desk, HIGH + ROW);
        assert!(polydrop.is_quiet(), "it is there, and nobody has asked for more");
        let mut pictures = vec![desk.part(1, 720)];
        let hidden = desk.part(1, HIGH + ROW);
        let is_drawn = |what: &str, is: &dyn Fn(&Image) -> bool| {
            desk.stage.desk.until(what, |_| is(&desk.part(1, HIGH + ROW)));
            desk.stage.settle();
        };
        desk.tile(TILE, false);
        assert_eq!(block_on(polydrop.all()), ["visible airdrop 600", "visible quickshare 600"]);
        is_drawn("the tile is on", &|now| *now != hidden);
        desk.tile(TILE, true);
        desk.stage.desk.until("its menu is open", |_| rect(&desk.stage)[3] > HIGH + ROW + 100);
        desk.stage.settle();
        pictures.push(desk.part(1, 720));
        desk.click(100., FIRST + NEXT);
        assert_eq!(block_on(polydrop.asked()), "visible quickshare 0");
        desk.click(100., FIRST + NEXT);
        assert_eq!(block_on(polydrop.asked()), "visible quickshare 600");
        desk.tile(TILE, true);
        is_high(&desk, HIGH + ROW);
        desk.tile(TILE, false);
        block_on(polydrop.is_hidden());
        is_drawn("the tile is off", &|now| *now == hidden);
        wrong.extend(golden::check("2F", &format!("nearby-{scheme}"), &Image::row(&pictures)).err());

        block_on(polydrop.bus.release_name(polydrop::NAME)).unwrap();
        is_high(&desk, HIGH);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_cannot_be_shown_is_in_its_menu_with_the_way_to_the_settings() {
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("dwerg-settings");
    fs::write(&program, "#!/bin/sh\nprintf '%s' \"$@\" > \"$XDG_DATA_HOME/argument\"\n").unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("PATH={}:/usr/bin:/bin", bin.path().display());
    let (desk, polydrop) = open(Scene { settings: UNTURNED, environment: &[&path], ..Scene::default() });
    block_on(polydrop.is(|mock| mock.is_on = [false; 2]));
    block_on(polydrop.runs());
    desk.show();
    is_high(&desk, HIGH + ROW);
    // There is nothing to turn on, so it says why.
    desk.tile(TILE, false);
    desk.stage.desk.until("its menu is open", |_| rect(&desk.stage)[3] > HIGH + ROW + 100);
    desk.stage.settle();
    golden!("2F", "nearby-off", desk.part(1, 720));
    assert!(polydrop.is_quiet());
    desk.click(100., FIRST);
    let argument = desk.stage.folder().join("argument");
    desk.stage.desk.until("the popup is closed and the settings are at its group", |report| {
        !quick(report).open && fs::read_to_string(&argument).is_ok_and(|argument| argument == "nearby-sharing")
    });
}

fn asks(report: &Report) -> bool {
    report.surfaces.iter().any(|surface| surface.name == "ask" && surface.picture.is_some() && surface.open)
}

/// The end of a name says what kind of file it is, so it has to come through all that shortens it.
#[test]
fn a_long_name_is_asked_about_with_its_ending() {
    let (desk, polydrop) = open(Scene::default());
    let stage = &desk.stage;
    block_on(polydrop.runs());
    let asked = |id: &'static str, name: &str| {
        block_on(polydrop.comes(File { files: vec![name.into()], ..File::new(id) }));
        crate::ask::wait(stage, "ask", true);
        let report = stage.desk.report();
        let place = report.surfaces.iter().find(|one| one.name == "ask").unwrap().rect.unwrap();
        let picture = stage.desk.capture(1).part(place.map(|side| side as u32).into());
        stage.key(ESCAPE);
        assert_eq!(block_on(polydrop.asked()), format!("reject {id}"));
        crate::ask::wait(stage, "ask", false);
        picture
    };
    let (start, middle) = ("The whole coastline, ", "and all of it again, ".repeat(20));
    let long = asked("long", &format!("{start}{middle}seen from the sea.jpg"));
    assert!(long == asked("short", "The whole coastline, \u{2026} een from the sea.jpg"), "its end is not there");
    assert!(long != asked("other", &format!("{start}{middle}seen from the sea.pdf")), "its ending is not there");
}

/// Nobody in front of a locked computer sees who sends what to it, or takes it.
#[test]
fn a_locked_screen_shows_no_file_and_takes_none() {
    let (desk, polydrop) = open(Scene::default());
    let stage = &desk.stage;
    block_on(polydrop.runs());
    block_on(polydrop.comes(File::new("before")));
    crate::ask::wait(stage, "ask", true);

    stage.desk.control(&Command::Lock(true));
    assert_eq!(block_on(polydrop.all()), ["reject before", "visible airdrop 0", "visible quickshare 0"]);
    stage.desk.until("the question is gone", |report| !asks(report));
    block_on(polydrop.comes(File::new("locked")));
    assert_eq!(block_on(polydrop.asked()), "reject locked");
    stage.key(ENTER);
    assert!(!asks(&stage.desk.report()));
    assert!(polydrop.is_quiet());

    stage.desk.control(&Command::Lock(false));
    stage.settle();
    assert!(!asks(&stage.desk.report()), "a file of the locked time is asked about");
    block_on(polydrop.comes(File::new("after")));
    crate::ask::wait(stage, "ask", true);
    stage.key(ENTER);
    assert_eq!(block_on(polydrop.asked()), "accept after");
    crate::ask::wait(stage, "ask", false);
}

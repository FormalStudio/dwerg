//! The drives that can be taken out, with a UDisks of the test's own.

use dwerg_test::golden;

use super::reader::Daemon;
use crate::stage::{DOWN, ENTER, LEFT, Scene, Stage};

#[path = "../../../crates/dwerg-services/tests/udisks/mod.rs"]
pub mod udisks;
use udisks::Disks;

fn menu(stage: &Stage, open: bool) {
    let is_open = |stage: &Stage| stage.desk.report().surfaces.iter().any(|s| s.name == "drives" && s.open);
    stage.desk.until("the menu", |_| is_open(stage) == open);
    stage.settle();
}

#[test]
fn a_stick_is_in_the_bar_until_it_can_be_taken_out() {
    let (_bus, address) = Daemon::start();
    let disks = Disks::start(&address);
    let environment = format!("DBUS_SYSTEM_BUS_ADDRESS={address}");
    let stage = Scene {
        outputs: &["1280x720"],
        settings: "appearance.style = \"dark\"\nbar.right = [\"drives\", \"status\"]",
        environment: &[&environment],
        machine: &["drives=goes"],
        ..Scene::default()
    }
    .open();
    stage.settle();
    let none = stage.bar(1, 32);
    disks.stick();
    stage.desk.until("the stick is in the bar", |_| stage.bar(1, 32) != none);
    stage.settle();
    let there = stage.bar(1, 32);
    let differs = (0..1280).filter(|x| (0..32).any(|y| none.at(*x, y) != there.at(*x, y))).collect::<Vec<_>>();
    let x = f64::from(differs[0] + differs[differs.len() - 1]) / 2.;
    stage.point(x, 16.);
    stage.click(LEFT);
    menu(&stage, true);
    golden!("shell", "drives", stage.desk.capture(1));

    // The last row lets go of it.
    let eject = || {
        for _ in 0..3 {
            stage.key(DOWN);
        }
        stage.key(ENTER);
    };
    disks.keep_busy(true);
    eject();
    menu(&stage, true);
    golden!("shell", "drives-busy", stage.desk.capture(1));
    disks.keep_busy(false);
    eject();
    stage.desk.until("it is out", |_| disks.heard().last().is_some_and(|last| last == "eject Stick"));
    stage.settle();
    stage.point(640., 600.);
    stage.settle();
    assert!(stage.bar(1, 32) == none);

    // Of one with the system on it there is the folder alone, which a second press leaves chosen.
    disks.system();
    stage.desk.until("the system's stick is in the bar", |_| stage.bar(1, 32) != none);
    stage.settle();
    stage.point(x, 16.);
    stage.click(LEFT);
    menu(&stage, true);
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    menu(&stage, false);
    stage.settle();
    assert_eq!(disks.heard(), [""; 0]);
}

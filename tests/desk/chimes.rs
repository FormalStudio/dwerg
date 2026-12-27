//! The desktop's own sounds, with a program that notes what it is to play. Nothing is ever heard.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Instant,
};

use dwerg_comp::control::Command;
use zbus::Connection;

use crate::{
    notices::{Bus, Hints, send},
    quick::{Desk as Laptop, laptop, rect},
    stage::*,
    windows::ms,
};

const MUTE: u32 = 113;
const DOWN_KEY: u32 = 114;
const UP_KEY: u32 = 115;
const MIC_MUTE: u32 = 248;
const VOLUME: &str = "freedesktop/stereo/audio-volume-change.oga";
const BELL: &str = "freedesktop/stereo/bell.oga";

/// The program and the themes, in a folder of the test.
struct Player(tempfile::TempDir);

impl Player {
    fn new() -> Self {
        let there = Self(tempfile::tempdir().unwrap());
        for file in [VOLUME, BELL, "freedesktop/stereo/message.oga", "sea/stereo/bell.oga"] {
            let file = there.at("sounds").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        let script = "#!/bin/sh\ncd \"${0%/*}\"\necho \"$$ $*\" >> said\nwhile [ -e held ]; do sleep 0.02; done\n";
        std::fs::write(there.at("player"), script).unwrap();
        std::fs::set_permissions(there.at("player"), PermissionsExt::from_mode(0o755)).unwrap();
        there
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn environment(&self) -> String {
        format!("STAGE_CHIMES={}", self.0.path().display())
    }

    /// All that was played, by the files of the themes, once the last of it is over.
    fn played(&self) -> Vec<String> {
        let said = std::fs::read_to_string(self.at("said")).unwrap_or_default();
        let sounds = self.at("sounds");
        let lines = said.lines().map(|line| {
            let (number, line) = line.split_once(' ').unwrap();
            let begin = Instant::now();
            while !self.at("held").exists() && Path::new("/proc").join(number).exists() {
                assert!(begin.elapsed().as_secs() < 30, "nobody waits for the player");
                std::thread::sleep(ms(5));
            }
            let file = Path::new(line.strip_prefix("--media-role=Notification ").unwrap());
            file.strip_prefix(&sounds).unwrap_or(file).to_str().unwrap().to_owned()
        });
        lines.collect()
    }

    /// Waits for this many, which are all that there are.
    fn plays(&self, stage: &Stage, sounds: &[&str]) {
        let begin = Instant::now();
        loop {
            stage.settle();
            let heard = self.played();
            if heard.len() >= sounds.len() || begin.elapsed().as_secs() >= 30 {
                assert_eq!(heard, sounds);
                return;
            }
        }
    }
}

#[test]
fn a_volume_key_is_heard_when_it_has_changed_something_that_can_be() {
    let player = Player::new();
    let stage = Scene {
        machine: &["speakers=90", "microphone=50", "app=paused"],
        environment: &[&player.environment()],
        ..Scene::default()
    }
    .open();
    let press = |key, sounds: usize| {
        stage.press(key);
        player.plays(&stage, &vec![VOLUME; sounds]);
    };
    press(UP_KEY, 1);
    press(UP_KEY, 2);
    press(UP_KEY, 2);
    press(DOWN_KEY, 3);
    press(MUTE, 3);
    press(DOWN_KEY, 3);
    press(MUTE, 4);
    press(MIC_MUTE, 4);
    // Behind the lock the keys do the same.
    stage.desk.control(&Command::Lock(true));
    stage.desk.settle();
    press(DOWN_KEY, 5);
}

#[test]
fn an_app_that_is_playing_already_tells_the_volume() {
    let player = Player::new();
    let stage =
        Scene { machine: &["speakers=90", "app=playing"], environment: &[&player.environment()], ..Scene::default() }
            .open();
    stage.press(DOWN_KEY);
    player.plays(&stage, &[]);
}

#[test]
fn one_sound_at_a_time_and_none_when_they_are_off() {
    let player = Player::new();
    std::fs::write(player.at("held"), "").unwrap();
    let stage = Scene {
        settings: "appearance.event-sounds = true",
        machine: &["speakers=90"],
        environment: &[&player.environment()],
        ..Scene::default()
    }
    .open();
    stage.press(DOWN_KEY);
    player.plays(&stage, &[VOLUME]);
    stage.press(DOWN_KEY);
    player.plays(&stage, &[VOLUME]);
    std::fs::remove_file(player.at("held")).unwrap();
    player.plays(&stage, &[VOLUME]);
    stage.press(DOWN_KEY);
    player.plays(&stage, &[VOLUME; 2]);
    stage.follow("appearance.event-sounds = false\nappearance.style = \"dark\"");
    stage.press(DOWN_KEY);
    player.plays(&stage, &[VOLUME; 2]);
}

#[test]
fn a_slider_is_heard_when_it_is_let_go() {
    let player = Player::new();
    let desk = Laptop::open(Scene { environment: &[&player.environment()], ..Scene::default() }, laptop());
    desk.show();
    let stage = &desk.stage;
    let [left, top, ..] = rect(stage).map(|side| side as f64);
    stage.point(left + 218., top + 83.);
    stage.button(true);
    stage.point(left + 280., top + 83.);
    player.plays(stage, &[]);
    stage.button(false);
    player.plays(stage, &[VOLUME]);
    // It is where it was.
    stage.click(LEFT);
    player.plays(stage, &[VOLUME]);
    stage.key(LEFT_KEY);
    player.plays(stage, &[VOLUME; 2]);
    // The light of the display makes no sound.
    stage.point(left + 120., top + 123.);
    stage.click(LEFT);
    player.plays(stage, &[VOLUME; 2]);
}

/// The shell with a bus that an app sends on.
fn with_bus(player: &Player, settings: &str) -> (Bus, Stage, Connection) {
    let bus = Bus::start();
    let address = format!("STAGE_SESSION_BUS={}", bus.address);
    let environment = [&*address, "STAGE_BANNER=60000", &player.environment()];
    let stage = Scene { environment: &environment, settings, ..Scene::default() }.open();
    let app = bus.app();
    (bus, stage, app)
}

fn named(sound: &str) -> Hints<'_> {
    Hints::from([("sound-name", sound.into())])
}

#[test]
fn a_notification_brings_the_sound_that_it_asks_for_with_its_banner() {
    let player = Player::new();
    let (_bus, stage, app) = with_bus(&player, "appearance.sounds = \"sea\"");
    let sends = |title, hints| send(&app, "Mail", title, "", &[], hints);
    let file = player.at("own.wav");
    std::fs::write(&file, "").unwrap();
    let file = file.to_str().unwrap();

    let mut quiet = named("message-new-email");
    quiet.insert("suppress-sound", true.into());
    let first = sends("One", quiet);
    player.plays(&stage, &[]);
    close(&app, first);
    let first = sends("Two", named("message-new-email"));
    let message = "freedesktop/stereo/message.oga";
    player.plays(&stage, &[message]);
    // The next one waits for the banner, and its sound with it.
    let second = sends("Three", named("bell"));
    player.plays(&stage, &[message]);
    close(&app, first);
    player.plays(&stage, &[message, "sea/stereo/bell.oga"]);
    close(&app, second);
    let mut both = named("bell");
    both.insert("sound-file", file.into());
    sends("Four", both);
    player.plays(&stage, &[message, "sea/stereo/bell.oga", file]);
}

/// Closes one, as its app does.
fn close(app: &Connection, number: u32) {
    let name = "org.freedesktop.Notifications";
    let path = "/org/freedesktop/Notifications";
    async_io::block_on(app.call_method(Some(name), path, Some(name), "CloseNotification", &number)).unwrap();
}

#[test]
fn a_notification_without_a_banner_is_not_heard() {
    let player = Player::new();
    let (_bus, stage, app) = with_bus(&player, "notifications.do-not-disturb = true");
    let sends = |title, hints| send(&app, "Mail", title, "", &[], hints);
    sends("One", named("bell"));
    player.plays(&stage, &[]);
    stage.follow("notifications.do-not-disturb = false\nappearance.style = \"dark\"");
    stage.desk.control(&Command::Lock(true));
    stage.desk.settle();
    sends("Two", named("bell"));
    player.plays(&stage, &[]);
    stage.desk.control(&Command::Lock(false));
    player.plays(&stage, &[BELL]);
}

#[test]
fn a_notification_that_is_another_one_now_is_heard_again() {
    let player = Player::new();
    let (_bus, stage, app) = with_bus(&player, "");
    let number = send(&app, "Mail", "One", "", &[], named("bell"));
    player.plays(&stage, &[BELL]);
    replace(&app, number, named("bell"));
    player.plays(&stage, &[BELL; 2]);
    replace(&app, number, Hints::new());
    player.plays(&stage, &[BELL; 2]);
}

fn replace(app: &Connection, number: u32, hints: Hints) {
    let said = ("Mail", number, "", "Two", "", &[] as &[&str], hints, -1_i32);
    let name = "org.freedesktop.Notifications";
    let path = "/org/freedesktop/Notifications";
    async_io::block_on(app.call_method(Some(name), path, Some(name), "Notify", &said)).unwrap();
}

#[test]
fn a_replacement_while_locked_waits_for_unlock_to_ring() {
    let player = Player::new();
    let (_bus, stage, app) = with_bus(&player, "");
    let number = send(&app, "Mail", "One", "", &[], named("bell"));
    player.plays(&stage, &[BELL]);
    stage.desk.control(&Command::Lock(true));
    stage.desk.settle();
    replace(&app, number, named("bell"));
    player.plays(&stage, &[BELL]);
    stage.desk.control(&Command::Lock(false));
    player.plays(&stage, &[BELL; 2]);
}

#[test]
fn sharing_keeps_the_banner_but_silences_it_and_its_replacement() {
    let player = Player::new();
    let (_bus, stage, app) = with_bus(&player, "");
    let number = crate::sharing::during_cast(&stage, || {
        let number = send(&app, "Mail", "One", "", &[], named("bell"));
        stage.rest(|r| {
            r.surfaces.iter().any(|s| s.role == u32::from(dwerg_test::Role::Banner) && s.open && s.picture.is_some())
        });
        player.plays(&stage, &[]);
        replace(&app, number, named("bell"));
        player.plays(&stage, &[]);
        number
    });
    player.plays(&stage, &[]);
    close(&app, number);
    send(&app, "Mail", "Three", "", &[], named("message"));
    player.plays(&stage, &["freedesktop/stereo/message.oga"]);
}

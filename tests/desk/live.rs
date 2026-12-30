//! Progress as the shell receives it on a private session bus.
use crate::{
    notices::{Bus, Hints},
    stage::{LEFT, Scene, Stage, changed},
};
use async_io::{Timer, block_on};
use dwerg_comp::control::Command;
use dwerg_test::{Image, Role, budget, golden, program};
use futures_lite::{StreamExt, future::or};
use std::{sync::mpsc, time::Duration};
use zbus::{Connection, MatchRule, MessageStream, message::Type, zvariant::OwnedObjectPath};

const SERVER: &str = "org.kde.JobViewServer";
const JOB: &str = "org.kde.JobViewV3";
const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DARK: &str = "appearance.style = \"dark\"\nmotion.reduced = true";

struct Desk {
    stage: Stage,
    app: Connection,
    bus: Bus,
}

impl Desk {
    fn open(settings: &str, output: &str) -> Self {
        let bus = Bus::start();
        let address = format!("STAGE_SESSION_BUS={}", bus.address);
        let stage = Scene {
            settings,
            outputs: &[output],
            environment: &[&address],
            apps: &[("Files", "org.gnome.Nautilus"), ("Browser", "org.gnome.Epiphany")],
            ..Scene::default()
        }
        .open();
        let app = bus.app();
        stage.rest(|_| true);
        Self { stage, app, bus }
    }

    fn bar(&self) -> Image {
        self.stage.rest(|_| true);
        self.stage.desk.capture(1).part((0, 0, 300, 32))
    }

    fn rows(&self) -> String {
        block_on(self.app.call_method(Some(NAME), "/org/dwerg/Live", Some("org.dwerg.Live"), "Rows", &()))
            .unwrap()
            .body()
            .deserialize()
            .unwrap()
    }

    fn launcher(&self, progress: f64, visible: Option<bool>) {
        let mut fields = Hints::from([("progress", progress.into())]);
        if let Some(visible) = visible {
            fields.insert("progress-visible", visible.into());
        }
        block_on(self.app.emit_signal(
            None::<()>,
            "/com/canonical/unity/launcherentry/files",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &("application://org.example.Files.desktop", fields),
        ))
        .unwrap();
    }

    fn open_detail(&self, before: &Image, after: &Image) -> [f64; 4] {
        let [x, _, _, _] = changed(before, after);
        self.stage.desk.control(&Command::Pointer { x: x as f64 + 9., y: 15. });
        self.stage.click(LEFT);
        self.stage.rest(|r| r.surfaces.iter().any(|s| s.name == "live" && s.open && s.rect.is_some()));
        self.stage.desk.report().surfaces.into_iter().find(|s| s.name == "live").unwrap().rect.unwrap()
    }
}

fn notify(app: &Connection, id: u32, title: &str, mut hints: Hints) -> u32 {
    hints.entry("desktop-entry").or_insert("org.example.Files".into());
    let name = hints
        .get("desktop-entry")
        .and_then(|value| <&str>::try_from(value).ok())
        .and_then(|id| id.rsplit('.').next())
        .unwrap_or("Files");
    let name = name.to_owned();
    let said = (name, id, "", title, "Harbour photos", ["pause", "Pause", "cancel", "Cancel"].as_slice(), hints, 0_i32);
    block_on(app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &said)).unwrap().body().deserialize().unwrap()
}

fn activity<'a>(n: i32) -> Hints<'a> {
    Hints::from([("x-dwerg-live", "task".into()), ("value", n.into())])
}

#[test]
fn launcher_progress_changes_and_leaves_without_a_banner() {
    let desk = Desk::open(DARK, "1920x1080");
    let empty = desk.bar();
    let commits =
        || desk.stage.desk.report().surfaces.iter().find(|s| s.role == u32::from(Role::Panel)).unwrap().commits;
    desk.launcher(0.432, Some(true));
    let first = desk.bar();
    assert!(first.pixels != empty.pixels);
    let at = commits();
    desk.launcher(0.434, None);
    assert!(desk.bar().pixels == first.pixels);
    budget!("3K", "rounded", (commits() - at) as u32);
    desk.launcher(0.82, None);
    let next = desk.bar();
    assert!(next.pixels != first.pixels);
    budget!("3K", "visible", (commits() - at) as u32);
    desk.launcher(1., Some(false));
    assert!(desk.bar().pixels == empty.pixels);
    golden!("live", "launcher", Image::row(&[empty, first, next]));
}

#[test]
fn a_job_replaces_launcher_progress_and_receives_pause_and_cancel() {
    let desk = Desk::open(DARK, "1920x1080");
    let empty = desk.bar();
    let rule = MatchRule::builder().msg_type(Type::Signal).interface(JOB).unwrap().build();
    let mut signals = block_on(MessageStream::for_match_rule(rule, &desk.app, None)).unwrap();
    let request = ("org.example.Files", 3_i32, Hints::new());
    let path: OwnedObjectPath = block_on(desk.app.call_method(
        Some(SERVER),
        "/JobViewServer",
        Some("org.kde.JobViewServerV2"),
        "requestView",
        &request,
    ))
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    let update = |n: u32, paused: bool| {
        let fields = Hints::from([
            ("percent", n.into()),
            ("title", "Copying 48 photos".into()),
            ("infoMessage", "To Lighthouse".into()),
            ("suspended", paused.into()),
        ]);
        block_on(desk.app.call_method(Some(SERVER), path.as_str(), Some(JOB), "update", &(fields,))).unwrap();
    };
    update(12, false);
    let first = desk.bar();
    assert!(first.pixels != empty.pixels);
    update(43, false);
    desk.launcher(0.63, Some(true));
    let next = desk.bar();
    assert!(first.pixels != next.pixels);
    assert_eq!(desk.rows().matches("Fraction").count(), 1);
    desk.launcher(1., Some(false));
    let [x, y, w, h] = desk.open_detail(&empty, &next);
    let popup = || desk.stage.desk.capture(1).part((0, 0, 480, 250));
    let mut pictures = vec![popup()];
    for (pos, want) in [(0.25, "suspendRequested"), (0.75, "cancelRequested")] {
        desk.stage.point(x + w * pos, y + h - 35.);
        desk.stage.click(LEFT);
        let heard = block_on(or(signals.next(), async {
            Timer::after(Duration::from_secs(5)).await;
            None
        }))
        .unwrap()
        .unwrap();
        assert_eq!(heard.header().member().unwrap().as_str(), want);
        if pos < 0.5 {
            update(43, true);
            desk.stage.rest(|_| true);
            pictures.push(popup());
        }
    }
    block_on(desk.app.call_method(Some(SERVER), path.as_str(), Some(JOB), "terminate", &(1_u32, "", Hints::new())))
        .unwrap();
    desk.stage.desk.control(&Command::Pointer { x: 820., y: 700. });
    assert!(desk.bar().pixels == empty.pixels);
    budget!("3K", "closed", desk.stage.desk.report().surfaces.iter().filter(|s| s.name == "live").count() as u32);
    golden!("live", "copy", Image::row(&pictures));
}

#[test]
fn a_value_needs_time_and_a_volume_script_stays_out() {
    let desk = Desk::open(DARK, "1920x1080");
    let empty = desk.bar();
    let value = |n: i32| Hints::from([("value", n.into())]);
    let volume = |n| {
        let mut hints = value(n);
        hints.insert("x-canonical-private-synchronous", "volume".into());
        notify(&desk.app, 0, "Volume", hints)
    };
    volume(10);
    let id = notify(&desk.app, 0, "Downloading photos", value(12));
    assert!(desk.bar().pixels == empty.pixels);
    std::thread::sleep(Duration::from_secs(2));
    volume(45);
    assert!(desk.bar().pixels == empty.pixels);
    assert_eq!(notify(&desk.app, id, "Downloading photos", value(43)), id);
    let half = desk.bar();
    assert!(half.pixels != empty.pixels);
    notify(&desk.app, id, "Downloading photos", value(82));
    let next = desk.bar();
    assert!(next.pixels != half.pixels);
    notify(&desk.app, id, "Downloaded 48 photos", value(100));
    let done = desk.bar();
    assert!(done.pixels != next.pixels);
    std::thread::sleep(Duration::from_secs(4));
    assert!(desk.bar().pixels == empty.pixels);
    golden!("live", "value", Image::row(&[half, next, done]));
}

#[test]
fn a_second_app_can_lead_and_the_other_rows_scroll() {
    for (style, output) in [("dark", "1512x982+notch=184x32"), ("light", "1920x1080")] {
        let desk = Desk::open(&format!("appearance.style = \"{style}\"\nmotion.reduced = true"), output);
        let empty = desk.bar();
        let before = desk.stage.bar(1, 32);
        let mut bars = Vec::new();
        for n in 1..=9 {
            let mut fields = activity(n * 9);
            if n == 2 || n == 9 {
                fields.insert("desktop-entry", "org.example.Browser".into());
                fields.insert("x-dwerg-live", "delivery".into());
                fields.insert("x-dwerg-live-step", (3_u32, 5_u32).into());
            }
            notify(&desk.app, 0, &format!("Album {n}"), fields);
            if [1, 2, 3, 9].contains(&n) {
                bars.push(desk.bar());
                let [x, _, w, _] = changed(&before, &desk.stage.bar(1, 32));
                assert!(x + w < 300, "the clock stays where it was");
            }
        }
        assert!(desk.rows().contains("\"more\":6"));
        let [x, y, w, _] = desk.open_detail(&empty, bars.last().unwrap());
        golden!("live", &format!("bar-{style}"), Image::row(&bars));
        golden!("live", &format!("list-{style}"), desk.stage.desk.capture(1).part((0, 0, 500, 480)));
        desk.stage.point(x + w / 2., y + 202.);
        desk.stage.click(LEFT);
        let rows: serde_json::Value = serde_json::from_str(&desk.rows()).unwrap();
        assert_eq!(rows["rows"][0]["progress"]["Fraction"], 0.72);
        let list = || desk.stage.desk.capture(1).part((x as u32 + 20, y as u32 + 218, 340, 145));
        let first = list();
        desk.stage.desk.control(&Command::Wheel { x: 0, y: 480 });
        desk.stage.rest(|_| true);
        assert!(first != list(), "the rows scroll");
    }
}

#[test]
fn the_lock_gets_only_what_the_setting_allows() {
    let desk = Desk::open(&format!("{DARK}\nlive.lock-screen = \"names\""), "1920x1080");
    let mut private = activity(65);
    private.insert("x-dwerg-live-private", true.into());
    notify(&desk.app, 0, "Family album", private);
    notify(&desk.app, 0, "Downloading photos", activity(43));
    desk.stage.rest(|_| true);
    let names = desk.rows();
    assert!(names.contains("Files") && !names.contains("album") && !names.contains("photos"), "{names}");
    let home = desk.stage.folder();
    std::fs::create_dir(home.join("dwerg")).unwrap();
    std::fs::write(home.join("dwerg/settings.toml"), "lock.fingerprint = false").unwrap();
    desk.stage.desk.control(&Command::LockProgram(vec![
        "env".into(),
        format!("DBUS_SESSION_BUS_ADDRESS={}", desk.bus.address),
        format!("XDG_CONFIG_HOME={}", home.display()),
        program("dwerg-shell").display().to_string(),
        "--lock".into(),
    ]));
    desk.stage.desk.control(&Command::AskLock);
    desk.stage.rest(|r| {
        r.lock.is_some() && r.surfaces.iter().any(|s| s.role == u32::from(Role::Lock) && s.picture.is_some())
    });
    let picture = || desk.stage.desk.capture(1).part((720, 600, 480, 230));
    let first = picture();
    desk.stage.edit_settings("names", "all");
    desk.stage.rest(|_| true);
    let all = desk.rows();
    assert!(all.contains("Downloading photos") && !all.contains("Family album"), "{all}");
    let second = picture();
    assert!(first.pixels != second.pixels);
    desk.stage.edit_settings("all", "none");
    desk.stage.rest(|_| true);
    assert!(!desk.rows().contains("Fraction"));
    let off = picture();
    assert!(second.pixels != off.pixels);
    golden!("live", "lock", Image::row(&[first, second, off]));
}

#[test]
fn an_app_can_be_silenced_and_a_departed_sender_leaves_no_ring() {
    let desk = Desk::open(&format!("{DARK}\napps.\":Files\".live = false"), "1920x1080");
    let before = desk.bar();
    notify(&desk.app, 0, "Hidden", activity(43));
    assert!(desk.bar().pixels == before.pixels);
    let other = desk.bus.app();
    let mut hints = activity(43);
    hints.insert("desktop-entry", "org.example.Browser".into());
    notify(&other, 0, "Downloading photos", hints);
    assert!(desk.bar().pixels != before.pixels);
    drop(other);
    assert!(desk.bar().pixels == before.pixels);
}

#[test]
fn the_clock_and_now_playing_keep_their_space() {
    use crate::now_playing::players::{Bus as Music, PLAYING};
    for (name, output) in [("music", "1024x768"), ("notch", "960x640+notch=184x32"), ("little", "640x480+notch=192x32")]
    {
        let bus = Bus::start();
        let music = Music::start();
        let _song = block_on(music.play("player", PLAYING));
        let music_address = format!("DBUS_SESSION_BUS_ADDRESS={}", music.address);
        let address = format!("STAGE_SESSION_BUS={}", bus.address);
        let stage = Scene {
            settings: DARK,
            outputs: &[output],
            environment: &[&address, &music_address],
            machine: &["players=still"],
            ..Scene::default()
        }
        .open();
        let app = bus.app();
        stage.rest(|_| true);
        let before = stage.bar(1, 37);
        for n in 1..=3 {
            notify(&app, 0, "Copying photos", activity(15 * n));
        }
        stage.rest(|_| true);
        let after = stage.bar(1, 37);
        let start = (before.width / 2).saturating_sub(100);
        let rest = (start, 0, before.width - start, 37);
        assert!(before.part(rest) == after.part(rest), "{output}");
        golden!("live", name, after);
    }
}

#[test]
fn a_standing_activity_is_asleep_and_the_store_is_bounded() {
    use dwerg_test::probe;
    let desk = Desk::open(DARK, "1280x720");
    let shell = desk.stage.desk.report().shell.unwrap();
    let first = notify(&desk.app, 0, "Copying photos", activity(10));
    desk.stage.rest(|_| true);
    let at = probe::memory(shell);
    let frames =
        || desk.stage.desk.report().surfaces.iter().find(|s| s.role == u32::from(Role::Panel)).unwrap().commits;
    let before = frames();
    notify(&desk.app, first, "Copying photos", activity(43));
    let mut count = 0;
    while frames() == before && count < 5 {
        desk.stage.desk.frame();
        count += 1;
    }
    budget!("3K", "latency", count);
    desk.stage.rest(|_| true);
    for n in 1..32 {
        let mut fields = activity(n);
        fields.insert("desktop-entry", format!("org.example.App{}", n / 8).into());
        notify(&desk.app, 0, "Copying photos", fields);
    }
    desk.stage.rest(|_| true);
    assert!(desk.rows().contains("\"more\":29"));
    budget!("3K", "memory", (probe::memory(shell) - at).max(0.) * 1024.);
    let woken = probe::wakeups(&[shell]);
    budget!("3K", "standing", woken.values().sum::<u64>() as u32);
}

#[test]
fn one_clock_needs_one_commit_a_second_or_one_a_minute() {
    use std::time::SystemTime;
    let desk = Desk::open(DARK, "1280x720");
    let started = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as i64;
    let timer = |at: i64| Hints::from([("x-dwerg-live", "timer".into()), ("x-dwerg-live-since", at.into())]);
    let id = notify(&desk.app, 0, "Tea", timer(started));
    let commits =
        || desk.stage.desk.report().surfaces.iter().find(|s| s.role == u32::from(Role::Panel)).unwrap().commits;
    for (at, want) in [(started, 1), (started - 3_600_000, 0)] {
        notify(&desk.app, id, "Tea", timer(at));
        desk.stage.rest(|_| true);
        let before = commits();
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            desk.stage.desk.frame();
        }
        let cost = commits() - before;
        assert_eq!(cost, want);
        if want == 1 {
            budget!("3K", "timer", cost as u32);
        }
    }
}

#[test]
fn the_command_keeps_its_status_and_foreground_process_group() {
    use std::{os::unix::process::CommandExt, process::Command as Run};
    let desk = Desk::open(DARK, "1280x720");
    let empty = desk.bar();
    let mut run = Run::new(program("dwerg-session"));
    run.env("DBUS_SESSION_BUS_ADDRESS", &desk.bus.address).args(["live", "--", "false"]);
    assert_eq!(run.status().unwrap().code(), Some(1));
    let failure = desk.bar();
    assert!(failure.pixels != empty.pixels);
    golden!("live", "failed", failure);
    // The container's background shell ignores SIGINT. Restore the terminal disposition in the child.
    let interrupt = "import os, signal
assert os.getpgrp() == os.getppid()
signal.signal(signal.SIGINT, signal.SIG_DFL)
os.kill(os.getpid(), signal.SIGINT)";
    let status = Run::new(program("dwerg-session"))
        .args(["live", "--", "python3", "-c", interrupt])
        .env("DBUS_SESSION_BUS_ADDRESS", &desk.bus.address)
        .process_group(0)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(130));
}

#[test]
fn a_burst_ends_at_the_last_value_and_the_owner_can_withdraw_it() {
    let desk = Desk::open(DARK, "1280x720");
    let before = desk.bar();
    let id = notify(&desk.app, 0, "Building", activity(0));
    for n in 1..=1000 {
        assert_eq!(notify(&desk.app, id, "Building", activity(n % 97)), id);
    }
    desk.stage.rest(|_| true);
    assert!(desk.rows().contains("\"Fraction\":0.3"), "{}", desk.rows());
    block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(id,))).unwrap();
    assert!(desk.bar().pixels == before.pixels);
}

#[test]
fn the_clock_forms_open_on_click_and_hide_without_stopping_the_activity() {
    use std::time::SystemTime;
    let mut shots = Vec::new();
    for (kind, title, buttons) in [
        ("timer", "Tea", ["pause", "Pause", "stop", "Stop"]),
        ("recording", "Screen Recording", ["stop", "Stop", "", ""]),
        ("call", "Ana Prieto", ["mute", "Mute", "hang-up", "Hang Up"]),
    ] {
        let desk = Desk::open(DARK, "1280x720");
        let before = desk.bar();
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as i64;
        let (key, at) = if kind == "timer" {
            ("x-dwerg-live-until", now + 3_750_000)
        } else {
            ("x-dwerg-live-since", now - 3_750_000)
        };
        let fields = Hints::from([
            ("desktop-entry", "org.example.Files".into()),
            ("x-dwerg-live", kind.into()),
            (key, at.into()),
        ]);
        let buttons = &buttons[..if kind == "recording" { 2 } else { 4 }];
        let body = ("Files", 0_u32, "", title, "", buttons, fields, 0_i32);
        block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body)).unwrap();
        let [x, _, _, _] = changed(&before, &desk.bar());
        desk.stage.desk.control(&Command::Pointer { x: x as f64 + 9., y: 15. });
        std::thread::sleep(Duration::from_millis(800));
        desk.stage.rest(|_| true);
        let report = desk.stage.desk.report();
        assert!(!report.surfaces.iter().any(|s| s.name == "live" && s.open), "hover must leave the app focused");
        assert!(
            report
                .surfaces
                .iter()
                .any(|s| s.name == "live-title" && s.picture.is_some() && s.role == u32::from(Role::BarItem))
        );
        if kind == "recording" {
            golden!("live", "tooltip", desk.stage.desk.capture(1).part((0, 0, 320, 100)));
        }
        desk.stage.click(LEFT);
        desk.stage.rest(|r| r.surfaces.iter().any(|s| s.name == "live" && s.open && s.rect.is_some()));
        let [x, y, w, _] =
            desk.stage.desk.report().surfaces.into_iter().find(|s| s.name == "live").unwrap().rect.unwrap();
        shots.push(desk.stage.desk.capture(1).part((0, 0, 460, 250)));
        desk.stage.point(x + w - 34., y + 40.);
        desk.stage.click(LEFT);
        desk.stage.point(x + w / 4., y + 94.);
        desk.stage.click(LEFT);
        assert!(desk.bar() == before && !desk.rows().contains("Files"));
    }
    golden!("live", "clocks", Image::row(&shots));
}

fn once(desk: &Desk, name: &str, id: u32, hints: Hints) -> u32 {
    let app = desk.bus.app();
    let said = (name, id, "", "Backup", "", Vec::<&str>::new(), hints, 0_i32);
    let id =
        block_on(app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &said)).unwrap().body().deserialize().unwrap();
    block_on(app.close()).unwrap();
    id
}

fn one_shots(name: &str) {
    let desk = Desk::open(DARK, "1280x720");
    let value = |n: i32| Hints::from([("value", n.into())]);
    let mut id = 0;
    let mut ids = Vec::new();
    for n in [10, 20, 30, 40, 50] {
        id = once(&desk, name, id, value(n));
        ids.push(id);
        std::thread::sleep(Duration::from_millis(1200));
    }
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    assert!(desk.rows().contains("\"Fraction\":0.5"), "{}", desk.rows());
}

#[test]
fn value_of_notify_send_keeps_its_number() {
    one_shots("notify-send");
}

#[test]
fn value_of_a_named_script_keeps_its_number() {
    one_shots("Backup");
}

#[test]
fn a_slow_script_keeps_its_number_past_the_grace_period() {
    let desk = Desk::open(DARK, "1280x720");
    let value = |n: i32| Hints::from([("value", n.into())]);
    let first = once(&desk, "Backup", 0, value(10));
    let mut ids = vec![first];
    for n in [20, 30, 40] {
        // The bus executor expires the record on real time, independent of the compositor clock.
        std::thread::sleep(Duration::from_secs(11));
        assert!(!desk.rows().contains("Backup"));
        ids.push(once(&desk, "Backup", first, value(n)));
        desk.stage.rest(|_| true);
        let rows = desk.rows();
        assert!(rows.contains(&format!("\"Fraction\":0.{}", n / 10)), "step {n} is a live activity: {rows}");
    }
    assert_eq!(ids, [first; 4]);
    std::thread::sleep(Duration::from_secs(11));
    let banner = || desk.stage.desk.report().surfaces.iter().any(|s| s.role == u32::from(Role::Banner) && s.open);
    assert!(!desk.rows().contains("Backup") && !banner());
    assert_eq!(once(&desk, "Backup", first, value(100)), first);
    desk.stage.rest(|_| true);
    assert!(banner(), "a long script finished without a banner");
}

#[test]
fn an_expired_replay_cannot_lend_its_number_to_another_app() {
    let desk = Desk::open(DARK, "1280x720");
    // As on a fresh shell, the first number is still free when a script brings its old number back.
    for id in [1, u32::MAX] {
        assert_eq!(once(&desk, "Backup", id, activity(43)), id);
    }
    desk.stage.rest(|_| true);
    assert_eq!(desk.rows().matches("Fraction").count(), 2);
    std::thread::sleep(Duration::from_secs(11));
    assert!(!desk.rows().contains("Backup"));
    let other = once(&desk, "Other", 0, Hints::new());
    assert!(![0, 1, u32::MAX].contains(&other), "issued a reserved number {other}");
    assert_eq!(once(&desk, "Backup", 1, activity(54)), 1);
}

#[test]
fn a_named_script_stays_after_its_message() {
    let desk = Desk::open(DARK, "1280x720");
    for name in ["notify-send", "Backup"] {
        once(&desk, name, 0, Hints::from([("x-dwerg-live", "task".into())]));
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(desk.rows().contains("Backup") && desk.rows().contains("notify-send"), "{}", desk.rows());
    std::thread::sleep(Duration::from_millis(9300));
    desk.stage.rest(|_| true);
    assert!(!desk.rows().contains("Backup") && !desk.rows().contains("notify-send"), "{}", desk.rows());
}

fn terminal(bus: &Bus) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let start = "import os, signal, sys
signal.signal(signal.SIGINT, signal.SIG_DFL)
signal.signal(signal.SIGQUIT, signal.SIG_DFL)
os.execv(sys.argv[1], sys.argv[1:])";
    let mut run = std::process::Command::new("python3");
    run.args(["-c", start])
        .arg(program("dwerg-session"))
        .args(["live", "--"])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .process_group(0);
    run
}

fn signal_group(signal: &str) {
    use std::{
        io::{BufRead, BufReader},
        process::{Command as Run, Stdio},
    };
    let desk = Desk::open(DARK, "1280x720");
    let empty = desk.bar();
    let child = "import signal, sys, time
def end(*_):
    time.sleep(1)
    sys.exit(0)
signal.signal(getattr(signal, sys.argv[1]), end)
print('ready', flush=True)
time.sleep(20)";
    let mut run = terminal(&desk.bus).args(["python3", "-c", child, signal]).stdout(Stdio::piped()).spawn().unwrap();
    let mut ready = String::new();
    BufReader::new(run.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready, "ready\n");
    assert!(desk.bar().pixels != empty.pixels);
    let at = std::time::Instant::now();
    assert!(Run::new("kill").args(["-s", &signal[3..], "--", &format!("-{}", run.id())]).status().unwrap().success());
    let status = run.wait().unwrap();
    assert_eq!(status.code(), Some(0), "the command's own status");
    assert!(at.elapsed() >= Duration::from_secs(1), "the child finished cleaning up");
}

#[test]
fn ctrl_c_as_a_terminal_sends_it() {
    signal_group("SIGINT");
}

#[test]
fn quit_as_a_terminal_sends_it() {
    signal_group("SIGQUIT");
}

#[test]
fn a_stalled_shell_does_not_hold_up_the_command() {
    use std::process::Command as Run;
    let desk = Desk::open(DARK, "1280x720");
    let shell = desk.stage.desk.report().shell.unwrap().to_string();
    assert!(Run::new("kill").args(["-STOP", &shell]).status().unwrap().success());
    let code = run_without_shell(terminal(&desk.bus));
    assert!(Run::new("kill").args(["-CONT", &shell]).status().unwrap().success());
    assert_eq!(code, Some(42), "the command waited for the first notification");
}

#[test]
fn a_stalled_bus_does_not_hold_up_the_command() {
    let bus = Bus::start();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("silent");
    let _silent = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let mut wrapper = terminal(&bus);
    wrapper.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", path.display()));
    assert_eq!(run_without_shell(wrapper), Some(42), "the command waited for the bus handshake");
}

fn run_without_shell(mut wrapper: std::process::Command) -> Option<i32> {
    let mut run = wrapper.args(["sh", "-c", "exit 42"]).spawn().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while run.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let ended = run.try_wait().unwrap();
    if ended.is_none() {
        run.kill().unwrap();
        run.wait().unwrap();
    }
    ended.and_then(|status| status.code())
}

struct Calls {
    heard: mpsc::Sender<(String, String)>,
    stall_completion: bool,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Calls {
    #[allow(clippy::too_many_arguments, reason = "the arguments of org.freedesktop.Notifications.Notify")]
    async fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        body: &str,
        actions: Vec<String>,
        hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        timeout: i32,
    ) -> u32 {
        let fields = format!("{app} {replaces} {icon} {title} {body} {actions:?} {hints:?} {timeout}");
        self.heard.send((title.to_owned(), fields)).unwrap();
        if self.stall_completion && replaces != 0 {
            Timer::after(Duration::from_secs(4)).await;
        }
        1
    }
}

fn listen(bus: &Bus, stall_completion: bool) -> (Connection, mpsc::Receiver<(String, String)>) {
    let (heard, calls) = mpsc::channel();
    let server = zbus::connection::Builder::address(&*bus.address)
        .unwrap()
        .serve_at(PATH, Calls { heard, stall_completion })
        .unwrap()
        .name(NAME)
        .unwrap();
    (block_on(server.build()).unwrap(), calls)
}

#[test]
fn a_stalled_completion_preserves_the_command_status() {
    use std::{process::Command as Run, time::Instant};
    for interrupt in [false, true] {
        let bus = Bus::start();
        let (_server, calls) = listen(&bus, true);
        let mut run = terminal(&bus).args(["sh", "-c", "exit 42"]).spawn().unwrap();
        for _ in 0..2 {
            calls.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let started = Instant::now();
        if interrupt {
            assert!(Run::new("kill").args(["-s", "INT", "--", &format!("-{}", run.id())]).status().unwrap().success());
        }
        let status = run.wait().unwrap();
        assert_eq!(status.code(), Some(42));
        assert!(started.elapsed() < Duration::from_secs(2), "waited for the stalled completion notice");
    }
}

#[test]
fn only_the_program_name_or_the_chosen_title_leaves_the_terminal() {
    use std::process::Command as Run;
    let bus = Bus::start();
    let (_server, calls) = listen(&bus, false);
    let marker = "REDACTION_TEST_MARKER";
    for (program_path, chosen, title, outcome, code) in
        [("/bin/true", None, "true", "finished", 0), ("/bin/false", Some("Build photos"), "Build photos", "failed", 1)]
    {
        let mut run = Run::new(program("dwerg-session"));
        run.env("DBUS_SESSION_BUS_ADDRESS", &bus.address).env("RUST_LOG", "debug").arg("live");
        if let Some(text) = chosen {
            run.args(["--title", text]);
        }
        let output = run.args(["--", program_path, &format!("--password={marker}")]).output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(marker));
        assert!(!String::from_utf8_lossy(&output.stdout).contains(marker));
        for expected in [title.to_owned(), format!("{title} {outcome}")] {
            let (summary, fields) = calls.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(!fields.contains(marker), "the notification included a command argument");
            assert_eq!(summary, expected);
        }
    }
}

#[test]
fn a_value_with_the_default_expiration_can_become_an_activity() {
    let desk = Desk::open(DARK, "1280x720");
    let mut id = 0_u32;
    for value in [10_i32, 43] {
        let hints = Hints::from([("value", value.into())]);
        let body = ("Backup", id, "", "Copying", "", Vec::<&str>::new(), hints, -1_i32);
        id = block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body))
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
        if value == 10 {
            std::thread::sleep(Duration::from_millis(2100));
        }
    }
    desk.stage.rest(|_| true);
    assert!(desk.rows().contains("\"Fraction\":0.43"));
}

#[test]
fn a_ninth_job_gets_a_path_and_stays_out_of_the_bar() {
    let desk = Desk::open(DARK, "1280x720");
    for n in 1..=9 {
        let request = ("org.example.Files", 3_i32, Hints::new());
        let path: OwnedObjectPath = block_on(desk.app.call_method(
            Some(SERVER),
            "/JobViewServer",
            Some("org.kde.JobViewServerV2"),
            "requestView",
            &request,
        ))
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
        for percent in [10_u32, 30, 43] {
            let fields = Hints::from([("percent", percent.into()), ("title", format!("Task {n}").into())]);
            block_on(desk.app.call_method(Some(SERVER), path.as_str(), Some(JOB), "update", &(fields,))).unwrap();
        }
    }
    desk.stage.rest(|_| true);
    assert!(desk.rows().contains("\"more\":5"), "{}", desk.rows());
}

#[test]
fn an_unknown_sender_cannot_assume_a_desktop_entry() {
    let desk = Desk::open(DARK, "1280x720");
    let hints = Hints::from([("x-dwerg-live", "task".into()), ("desktop-entry", "org.example.Files".into())]);
    let body = ("Backup", 0_u32, "", "Copying", "", Vec::<&str>::new(), hints, 0_i32);
    block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body)).unwrap();
    desk.stage.rest(|_| true);
    let rows = desk.rows();
    assert!(!rows.contains("Files") && rows.contains("Backup"), "{rows}");
}

#[test]
fn unknown_work_has_no_fraction() {
    let desk = Desk::open(DARK, "1280x720");
    let empty = desk.bar();
    let id = notify(&desk.app, 0, "Preparing", Hints::from([("x-dwerg-live", "task".into())]));
    let [x, y, ..] = desk.open_detail(&empty, &desk.bar());
    let shot = || desk.stage.desk.capture(1).part((x as u32, y as u32, 384, 184));
    let unknown = shot();
    notify(&desk.app, id, "Preparing", activity(25));
    desk.stage.rest(|_| true);
    assert!(unknown.part((18, 82, 346, 8)) != shot().part((18, 82, 346, 8)), "no quarter-full track for unknown work");
    golden!("live", "unknown", unknown);
}

#[test]
fn delivery_has_an_expected_time_independent_of_the_step() {
    let desk = Desk::open(DARK, "1280x720");
    let empty = desk.bar();
    let id = notify(&desk.app, 0, "Preparing", activity(0));
    let [x, y, ..] = desk.open_detail(&empty, &desk.bar());
    let shot = || desk.stage.desk.capture(1).part((x as u32, y as u32, 384, 184));
    let delivery = |until: i64| {
        let hints = Hints::from([
            ("x-dwerg-live", "delivery".into()),
            ("x-dwerg-live-step", (3_u32, 5_u32).into()),
            ("x-dwerg-live-until", until.into()),
        ]);
        notify(&desk.app, id, "Out for delivery", hints);
        desk.stage.rest(|_| true);
        shot()
    };
    let early = delivery(1_800_000_000_000);
    let later = delivery(1_800_003_600_000);
    assert!(early != later, "arrival changes while step 3 stays the same");
    golden!("live", "estimates", Image::row(&[early, later]));
}

#[test]
fn the_compositor_moves_both_measures_in_one_commit() {
    let desk = Desk::open("appearance.style = \"dark\"", "1280x720");
    let empty = desk.bar();
    let id = notify(&desk.app, 0, "Copying", activity(10));
    let first = desk.bar();
    let [x, y, ..] = desk.open_detail(&empty, &first);
    desk.stage.point(x + 54., y + 50.);
    desk.stage.rest(|_| true);
    let commits = || {
        let report = desk.stage.desk.report();
        [
            report.surfaces.iter().find(|s| s.role == u32::from(Role::Panel)).unwrap().commits,
            report.surfaces.iter().find(|s| s.name == "live").unwrap().commits,
        ]
    };
    let [bar, detail] = commits();
    let [left, ..] = changed(&empty, &first);
    let measures = || {
        let frame = desk.stage.desk.capture(1);
        (frame.part((left as u32, 5, 23, 22)), frame.part((x as u32 + 17, y as u32 + 81, 350, 6)))
    };
    let before = measures();
    notify(&desk.app, id, "Copying", activity(90));
    desk.stage.desk.until("one update", |r| r.surfaces.iter().any(|s| s.name == "live" && s.commits > detail));
    desk.stage.desk.advance(Duration::from_millis(50));
    let middle = measures();
    desk.stage.rest(|_| true);
    let after = measures();
    assert_eq!(commits(), [bar + 1, detail + 1]);
    assert!(before.0 != middle.0 && middle.0 != after.0, "the compositor drew an intermediate ring");
    assert!(before.1 != middle.1 && middle.1 != after.1, "the compositor drew an intermediate progress bar");
    golden!("live", "motion", desk.stage.desk.capture(1).part((0, 0, 460, 250)));
}

#[test]
fn three_native_activities_survive_the_shell_and_a_dead_sender_leaves_one_line() {
    use nd_system::{Activity, ActivityKind, ActivityProgress, AppIdentity, System};
    use std::process::{Command as Run, Stdio};
    if std::env::var_os("DWERG_LIVE_SOURCE").is_some() {
        nd_system::set_app_identity(AppIdentity {
            id: "org.example.Backup".into(),
            name: "backup".into(),
            display_name: "Backup".into(),
        });
        let system = System::native();
        for (name, value) in [("Photos", 0.43), ("Documents", 0.62), ("Albums", 0.85)] {
            let item = Activity::new(name, ActivityKind::Task, name).progress(ActivityProgress::Fraction(value));
            block_on(system.activities().set(item)).unwrap();
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        for name in ["Documents", "Albums"] {
            block_on(system.activities().end(nd_system::ActivityId(name.into()), nd_system::ActivityEnd::Cancelled))
                .unwrap();
        }
        std::io::stdin().read_line(&mut line).unwrap();
        return;
    }
    use std::io::Write;
    let desk = Desk::open(&format!("{DARK}\nlive.lock-screen = \"all\""), "1280x720");
    let mut child = Run::new(std::env::current_exe().unwrap())
        .args(["--exact", "live::three_native_activities_survive_the_shell_and_a_dead_sender_leaves_one_line"])
        .env("DWERG_LIVE_SOURCE", "1")
        .env("DBUS_SESSION_BUS_ADDRESS", &desk.bus.address)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let three = || {
        let rows = desk.rows();
        ["Photos", "Documents", "Albums"].iter().all(|title| rows.contains(title))
    };
    desk.stage.desk.until("three activities", |_| three());
    let pid = desk.stage.desk.report().shell.unwrap();
    assert!(Run::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    desk.stage.desk.until("the shell starts again", |r| {
        r.shell.is_some_and(|new| new != pid)
            && r.surfaces.iter().any(|s| s.role == u32::from(Role::Panel) && s.picture.is_some())
    });
    let _ready = desk.bus.app();
    desk.stage.desk.until("the sender replays the activities without another set", |_| three());
    writeln!(child.stdin.as_mut().unwrap(), "finish two").unwrap();
    desk.stage.rest(|_| desk.rows().matches("Fraction").count() == 1);
    assert!(desk.rows().contains("\"Fraction\":0.43"));
    std::thread::sleep(Duration::from_millis(5100));
    child.kill().unwrap();
    child.wait().unwrap();
    desk.stage.rest(|_| !desk.rows().contains("Photos"));
    desk.stage.desk.control(&Command::Toggle { name: "calendar".into() });
    desk.stage.rest(|r| r.surfaces.iter().any(|s| s.name == "calendar" && s.open));
    let [x, y, ..] =
        desk.stage.desk.report().surfaces.into_iter().find(|s| s.name == "calendar").unwrap().rect.unwrap();
    golden!("live", "stopped", desk.stage.desk.capture(1).part((x as u32, y as u32, 340, 172)));
}

#[test]
fn the_bar_gives_way_at_once_then_grows_back_even_while_idle() {
    let desk = Desk::open(&format!("{DARK}\nbar.center = []\nbar.right = []"), "400x580");
    let empty = desk.bar();
    notify(&desk.app, 0, "One", activity(43));
    let full = desk.bar();
    assert!(full != empty);
    let more: Vec<_> = (0..5).map(|_| notify(&desk.app, 0, "Two", activity(43))).collect();
    assert!(desk.bar() != full);
    for id in more {
        block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(id,))).unwrap();
    }
    let held = desk.bar();
    assert!(held != full && held != empty, "wait to expand even when another activity has ended");
    std::thread::sleep(Duration::from_secs(2));
    assert!(desk.bar() == full, "grow without another notification or pointer event");
}

#[test]
fn overflow_completions_release_numbers_and_leave_other_apps_room() {
    let desk = Desk::open(DARK, "1280x720");
    let other = desk.bus.app();
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(NAME)
        .unwrap()
        .member("NotificationClosed")
        .unwrap()
        .build();
    let mut closed = block_on(MessageStream::for_match_rule(rule, &other, Some(2048))).unwrap();
    let send = |id: u32, state: &str| -> zbus::Result<u32> {
        let hints = Hints::from([("x-dwerg-live", "task".into()), ("x-dwerg-live-state", state.into())]);
        let body = ("Files", id, "", "Copy", "", Vec::<String>::new(), hints, 0_i32);
        block_on(desk.app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body))?.body().deserialize()
    };
    for _ in 0..8 {
        send(0, "running").unwrap();
    }
    let mut first = Vec::new();
    let mut completed = 0;
    for n in 0..1025 {
        // Both a ninth activity that ends and a completion without a start overflow.
        let id = if n % 2 == 0 { send(0, "running") } else { Ok(0) };
        let Ok(done) = id.and_then(|id| send(id, "done")) else { break };
        completed += 1;
        if n < 2 {
            first.push(done);
        }
        // The list keeps ten per app. Look before even the per-sender registry limit can intervene.
        if n == 31 {
            block_on(or(
                async {
                    while !first.is_empty() {
                        let signal = closed.next().await.unwrap().unwrap();
                        let (id, reason) = signal.body().deserialize::<(u32, u32)>().unwrap();
                        if reason == 1 {
                            first.retain(|number| *number != id);
                        }
                    }
                },
                async {
                    Timer::after(Duration::from_secs(3)).await;
                },
            ));
        }
    }
    let id = crate::notices::send(&other, "Mail", "Arrived", "", &[], Hints::new());
    assert_ne!(id, 0);
    assert_eq!(completed, 1025);
    assert!(first.is_empty(), "evicted completions still registered: {first:?}");
}

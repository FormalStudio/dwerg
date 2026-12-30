//! The question before the session ends, in the real shell, over a machine that is a table of the test's own.

use std::{thread::sleep, time::Duration};

use dwerg_comp::control::Command;
use dwerg_test::{Image, Report, golden, program};

use crate::{
    quick::{DARK, Desk, LIGHT, laptop},
    stage::*,
    windows::ms,
};

/// The time of the dialog stands still, at its beginning.
const STILL: &str = "ends=still";
/// GNOME's flag for a session that is not to end.
const LOG_OUT: u32 = 1;
const APPS: &[(&str, &str)] =
    &[("Letters", "text-editor"), ("Discs", "folder"), ("Paint", "applications-graphics"), ("Notes", "text-editor")];
type Busy<'a> = (&'a str, &'a str, u32);
const LETTER: Busy = ("org.example.Letters", "Dear Ida, and two other letters are not saved", LOG_OUT);
const DISC: Busy = ("org.example.Discs", "Writes a disc", LOG_OUT);
/// Longer than the button takes nothing.
const READ: Duration = Duration::from_millis(510);

fn is_open(report: &Report) -> bool {
    report.surfaces.iter().any(|surface| surface.name == "end-session" && surface.open)
}

fn place(stage: &Stage) -> Rect {
    rect(&stage.desk.report()).unwrap()
}

fn rect(report: &Report) -> Option<Rect> {
    let dialog = report.surfaces.iter().find(|surface| surface.name == "end-session")?;
    dialog.rect.map(|rect| rect.map(|side| side.round() as i64))
}

fn height(report: &Report) -> i64 {
    rect(report).map_or(0, |rect| rect[3])
}

/// Whether the session is still what it was, also after the time that the last picture of it takes.
fn goes_on(stage: &Stage) -> bool {
    stage.desk.advance(ms(700));
    !stage.desk.report().holding_session
}

/// Presses the button that has the keyboard, and says how the session ends by that.
fn ends(desk: &Desk) -> Vec<String> {
    desk.stage.press(ENTER);
    ended(desk)
}

fn ended(desk: &Desk) -> Vec<String> {
    let report = desk.stage.desk.until("the session is on its way out", |report| report.holding_session);
    report.actions.into_iter().filter(|action| action.starts_with("end ")).collect()
}

/// Asks about it as a key does, and waits for the dialog.
fn ask(desk: &Desk, how: &str) {
    desk.stage.desk.control(&Command::Toggle { name: how.into() });
    desk.stage.desk.until("the dialog opens", is_open);
    desk.stage.settle();
}

fn closes(desk: &Desk) {
    desk.stage.desk.until("the dialog closes", |report| !is_open(report));
    desk.stage.settle();
}

/// The middle of the display, with the dialog and the shadow round it. This much of it is as high as any of them.
fn picture(desk: &Desk, scale: f64) -> Image {
    let all = desk.stage.desk.capture(1);
    let [wide, high] = [460., 480.].map(|side| (side * scale) as u32);
    all.part(((all.width - wide) / 2, (all.height - high) / 2, wide, high))
}

/// The dialog alone, and with apps that would lose something.
fn both(desk: &Desk, scale: f64) -> Image {
    ask(desk, "power-off");
    let mut pictures = vec![picture(desk, scale)];
    desk.stage.key(ESCAPE);
    closes(desk);
    desk.machine.busy(Some(&[LETTER, DISC]));
    ask(desk, "power-off");
    pictures.push(picture(desk, scale));
    Image::row(&pictures)
}

fn app_request(desk: &Desk) -> impl Fn() -> zbus::Result<zbus::Message> + use<> {
    let bus = async_io::block_on(zbus::connection::Builder::address(&*desk.machine.address).unwrap().build()).unwrap();
    let args = (
        "ask-log-out",
        Vec::<zbus::zvariant::Value<'_>>::new(),
        std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new(),
    );
    move || {
        async_io::block_on(bus.call_method(
            Some("org.dwerg.Shell"),
            "/org/dwerg/Shell",
            Some("org.freedesktop.Application"),
            "ActivateAction",
            &args,
        ))
    }
}

fn refused(result: zbus::Result<zbus::Message>) {
    let Err(zbus::Error::MethodError(name, _, _)) = result else { panic!("expected a refusal, got {result:?}") };
    assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.Failed");
}

#[test]
fn an_app_cannot_replace_power_off_during_the_check_for_unsaved_work() {
    let desk = Desk::open(Scene { machine: &[STILL], ..Scene::default() }, laptop());
    let asked = app_request(&desk);
    desk.machine.busy(None);
    desk.stage.desk.control(&Command::Toggle { name: "power-off".into() });
    assert_eq!(desk.machine.next(), "who is busy");
    assert!(!is_open(&desk.stage.desk.report()));
    refused(asked());
    desk.stage.desk.until("Power Off opens", is_open);
    desk.stage.settle();
    refused(asked());
    desk.machine.busy(Some(&[]));
    sleep(READ);
    desk.stage.key(RIGHT);
    assert_eq!(ends(&desk), ["end PowerOff"]);
}

#[test]
fn an_app_can_ask_to_log_out_but_escape_keeps_the_session() {
    let desk = Desk::open(Scene { machine: &["ends=1"], ..Scene::default() }, laptop());
    let asked = app_request(&desk);
    desk.stage.desk.until("the shell accepts the request", |_| asked().is_ok());
    desk.stage.desk.until("Log Out opens", is_open);
    assert!(asked().is_err(), "another app request must not close the dialog");
    sleep(ms(2500));
    desk.stage.settle();
    assert!(is_open(&desk.stage.desk.report()), "only the user can confirm an app request");
    assert!(goes_on(&desk.stage));
    desk.stage.key(ESCAPE);
    closes(&desk);
    assert!(goes_on(&desk.stage));
    refused(asked());
    ask(&desk, "restart");
    refused(asked());
    desk.stage.key(ESCAPE);
    closes(&desk);
}

#[test]
fn it_looks_right_in_both_schemes_at_both_scales() {
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        for scale in [1, 2] {
            let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
            let scene = Scene { outputs: &[&output], settings, apps: APPS, machine: &[STILL], ..Scene::default() };
            let desk = Desk::open(scene, laptop());
            ask(&desk, "power-off");
            near("the dialog", place(&desk.stage), gnome("end-session", ".modal-dialog.end-session-dialog")[0]);
            desk.stage.key(ESCAPE);
            closes(&desk);
            golden!("2F", &format!("end-{scheme}-{scale}"), both(&desk, f64::from(scale)));
        }
    }
}

#[test]
fn it_opens_at_one_and_a_half() {
    let scene = Scene { outputs: &["2880x1620*1.5"], apps: APPS, machine: &[STILL], ..Scene::default() };
    let desk = Desk::open(scene, laptop());
    golden!("2F", "end-one-and-a-half", both(&desk, 1.5));
}

#[test]
fn from_the_right_with_larger_text_it_looks_right() {
    let settings = format!("{DARK}\nfonts.scale = 1.25");
    let language = "ar_EG.UTF-8";
    let scene = Scene { settings: &settings, language, apps: APPS, machine: &[STILL], ..Scene::default() };
    let desk = Desk::open(scene, laptop());
    golden!("2F", "end-rtl", both(&desk, 1.));
}

/// The display is low and there are many of them: the list has the room that is left, and the buttons theirs.
#[test]
fn a_long_list_scrolls_and_fades() {
    let desk = Desk::open(Scene { outputs: &["800x480"], apps: APPS, machine: &[STILL], ..Scene::default() }, laptop());
    let paint = ("org.example.Paint", "", LOG_OUT);
    let unknown =
        ("no.such.app", "Has its own reasons, which are longer than there is any room for in two lines of it", 1);
    let more = ("org.example.Notes", "Shopping", LOG_OUT);
    desk.machine.busy(Some(&[LETTER, DISC, paint, unknown, more]));
    ask(&desk, "restart");
    let [_, top, _, height] = place(&desk.stage);
    assert!(top >= 24 && top + height <= 480 - 24, "{top} {height}");
    let mut pictures = vec![picture(&desk, 1.)];
    for _ in 0..2 {
        desk.stage.key(DOWN);
    }
    pictures.push(picture(&desk, 1.));
    for _ in 0..8 {
        desk.stage.key(DOWN);
    }
    pictures.push(picture(&desk, 1.));
    golden!("2F", "end-many", Image::row(&pictures));
}

#[test]
fn it_goes_on_by_itself_when_nobody_would_lose_anything() {
    for (how, is) in [("restart", "end Restart"), ("log-out", "end LogOut")] {
        let desk = Desk::open(Scene { machine: &["ends=2"], ..Scene::default() }, laptop());
        desk.stage.desk.control(&Command::Toggle { name: how.into() });
        assert_eq!(ended(&desk), [is], "once");
    }
}

#[test]
fn it_waits_for_good_when_an_app_would_lose_something() {
    let desk = Desk::open(Scene { apps: APPS, machine: &["ends=1"], ..Scene::default() }, laptop());
    desk.machine.busy(Some(&[LETTER]));
    ask(&desk, "log-out");
    sleep(ms(2500));
    desk.stage.settle();
    assert!(is_open(&desk.stage.desk.report()));
    assert!(goes_on(&desk.stage));
    // The user can still have it so.
    desk.stage.key(RIGHT);
    assert_eq!(ends(&desk), ["end LogOut"]);
    let told = desk.machine.told_apps();
    assert!(!told.is_empty() && told.iter().all(|told| told == "Asks"), "{told:?}");
}

/// What was asked about is not what would happen now, so it is asked again and nothing is lost.
#[test]
fn an_app_that_is_busy_only_since_then_is_another_question() {
    let desk = Desk::open(Scene { apps: APPS, machine: &["ends=3"], ..Scene::default() }, laptop());
    // Waiting until all rests could take longer than the dialog does.
    desk.stage.desk.control(&Command::Toggle { name: "power-off".into() });
    let before = height(&desk.stage.desk.until("the dialog opens", is_open));
    desk.machine.busy(Some(&[LETTER]));
    desk.stage.desk.until("it has the app in it", |report| height(report) > before);
    desk.stage.settle();
    assert!(goes_on(&desk.stage));
    // By the button it is the same, and one that the user has seen does not come up again.
    desk.machine.busy(Some(&[LETTER, DISC]));
    sleep(READ);
    desk.stage.key(RIGHT);
    let [.., with_one] = place(&desk.stage);
    desk.stage.key(ENTER);
    desk.stage.desk.until("it has the other one too", |report| height(report) > with_one);
    desk.stage.settle();
    assert!(goes_on(&desk.stage));
    desk.machine.busy(Some(&[DISC]));
    sleep(READ);
    desk.stage.key(RIGHT);
    assert_eq!(ends(&desk), ["end PowerOff"]);
}

#[test]
fn enter_and_escape_and_asking_once_more_take_it_back() {
    const CTRL: u32 = 29;
    const DELETE: u32 = 111;
    let desk = Desk::open(Scene { machine: &[STILL], ..Scene::default() }, laptop());
    let keys = || {
        for (code, pressed) in [CTRL, ALT, DELETE].map(|code| (code, true)) {
            desk.stage.desk.control(&Command::Key { code, pressed });
        }
        for (code, pressed) in [DELETE, ALT, CTRL].map(|code| (code, false)) {
            desk.stage.desk.control(&Command::Key { code, pressed });
        }
    };
    // While a dialog is open the compositor keeps such a key from it, so this comes from a program.
    let asks = || drop(desk.stage.desk.control(&Command::Toggle { name: "log-out".into() }));
    let ways: [&dyn Fn(); 3] = [&|| desk.stage.key(ENTER), &|| desk.stage.key(ESCAPE), &asks];
    for takes_back in ways {
        keys();
        desk.stage.desk.until("the dialog opens", is_open);
        desk.stage.settle();
        sleep(READ);
        assert_eq!(desk.machine.told_apps(), ["Asks"]);
        takes_back();
        closes(&desk);
        let begun = std::time::Instant::now();
        let mut told = Vec::new();
        while told.is_empty() {
            assert!(begun.elapsed() < Duration::from_secs(20), "the apps do not hear that the session stays");
            sleep(ms(5));
            told = desk.machine.told_apps();
        }
        assert_eq!(told, ["Stays"]);
    }
    assert!(goes_on(&desk.stage));
}

/// Whoever writes when it opens would end the session with the next key.
#[test]
fn its_button_takes_nothing_until_it_can_have_been_read() {
    let desk = Desk::open(Scene { machine: &[STILL, "reads=600"], ..Scene::default() }, laptop());
    ask(&desk, "power-off");
    desk.stage.key(RIGHT);
    desk.stage.key(ENTER);
    desk.stage.settle();
    assert!(is_open(&desk.stage.desk.report()));
    assert!(goes_on(&desk.stage));
}

/// The apps are asked first, and a no can come before they have all answered.
#[test]
fn a_no_is_also_for_what_was_about_to_be_asked() {
    let desk = Desk::open(Scene { machine: &[STILL], ..Scene::default() }, laptop());
    ask(&desk, "log-out");
    // Nobody says anything, which is waited for a second.
    desk.machine.busy(None);
    desk.stage.desk.control(&Command::Toggle { name: "power-off".into() });
    assert_eq!(desk.machine.next(), "who is busy");
    desk.stage.key(ESCAPE);
    closes(&desk);
    sleep(ms(1500));
    desk.stage.settle();
    assert!(!is_open(&desk.stage.desk.report()));
}

/// Gives it a program for the lock, for as long as its folder is there.
fn can_lock(desk: &Desk) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("mode"), "works").unwrap();
    let lock = [program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
    desk.stage.desk.control(&Command::LockProgram(lock.into()));
    folder
}

/// The apps are asked once more before the end, and the lock can come while they are.
#[test]
fn what_was_about_to_happen_does_not_happen_behind_the_lock() {
    let desk = Desk::open(Scene { machine: &[STILL], ..Scene::default() }, laptop());
    let _folder = can_lock(&desk);
    // Nobody says anything, which is waited for a second each time.
    desk.machine.busy(None);
    ask(&desk, "power-off");
    sleep(READ);
    desk.stage.key(RIGHT);
    desk.stage.press(ENTER);
    desk.stage.desk.control(&Command::Lock(true));
    desk.stage.desk.until("it is locked", |report| report.locked.0);
    sleep(ms(2000));
    assert!(goes_on(&desk.stage));
    desk.stage.desk.control(&Command::Lock(false));
    desk.stage.desk.until("it is open again", |report| !report.locked.0);
    assert!(is_open(&desk.stage.desk.report()), "it asks still");
}

/// Nobody can say no behind the lock.
#[test]
fn its_time_only_runs_while_it_can_be_seen() {
    let desk = Desk::open(Scene { machine: &["ends=3"], ..Scene::default() }, laptop());
    let _folder = can_lock(&desk);
    // Not as long as it takes on a slow machine until everything rests.
    desk.stage.desk.control(&Command::Toggle { name: "power-off".into() });
    desk.stage.desk.until("the dialog opens", is_open);
    desk.stage.desk.control(&Command::Lock(true));
    desk.stage.desk.until("it is locked", |report| report.locked.0);
    sleep(ms(4000));
    assert!(goes_on(&desk.stage));
}

/// It comes, is turned round halfway, and goes.
#[test]
fn it_fades_and_can_be_turned_round() {
    let desk = Desk::open(Scene { machine: &[STILL], ..Scene::default() }, laptop());
    // The first picture of it is there.
    ask(&desk, "power-off");
    desk.stage.key(ESCAPE);
    closes(&desk);
    let toggle = || desk.stage.desk.control(&Command::Toggle { name: "power-off".into() });
    let look = |milliseconds| {
        desk.stage.desk.advance(ms(milliseconds));
        desk.stage.desk.capture(1).part((730, 400, 460, 280))
    };
    desk.stage.after_a_refresh();
    toggle();
    desk.stage.frame_by_frame_until("the dialog opens", is_open);
    let mut pictures: Vec<_> = [20, 32, 32].map(look).into();
    toggle();
    desk.stage.frame_by_frame_until("the dialog closes", |report| !is_open(report));
    pictures.extend([4, 16, 32].map(look));
    golden!("2F", "end-motion", Image::row(&pictures));
}

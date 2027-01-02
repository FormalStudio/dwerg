//! What a keyring, a network or GTK asks for, in the real shell, and the popup that runs a command.

use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control::Command;
use dwerg_test::{Report, golden};
use zbus::{fdo::DBusProxy, zvariant::OwnedValue};

use crate::{
    now_playing::players::Bus,
    stage::{ALT, ENTER, ESCAPE, Scene, Stage, TAB},
};

pub(super) const HANDLER: &str = "org.gtk.MountOperationHandler";
const LONG: Duration = Duration::from_secs(30);
const F2: u32 = 60;
/// The keys of `asdf`.
const WRITTEN: [u32; 4] = [30, 31, 32, 33];

type Said = (u32, HashMap<String, OwnedValue>);

fn is_open(report: &Report, name: &str) -> bool {
    report.surfaces.iter().any(|surface| surface.name == name && surface.picture.is_some() && surface.open)
}

pub(super) fn wait(stage: &Stage, name: &str, open: bool) {
    stage.rest(|report| is_open(report, name) == open);
    stage.settle();
    // As long as nothing has to be pressed before the dialog takes anything.
    std::thread::sleep(Duration::from_millis(510));
}

/// Asks as an app of GTK does.
pub(super) fn asks<B>(bus: &Bus, method: &'static str, body: B) -> Receiver<Said>
where
    B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType + Send + 'static,
{
    let app = block_on(bus.connect());
    let (tells, told) = channel();
    std::thread::spawn(move || {
        let interface = Some("org.Gtk.MountOperationHandler");
        let said = app.call_method(Some(HANDLER), "/org/gtk/MountOperationHandler", interface, method, &body);
        tells.send(block_on(said).unwrap().body().deserialize().unwrap()).ok();
    });
    told
}

#[test]
fn what_an_agent_asks_is_shown_and_answered_in_the_shell() {
    let bus = Bus::start();
    let environment = [
        format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address),
        format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address),
        "STAGE_AGENTS=1".to_owned(),
    ];
    let environment: Vec<_> = environment.iter().map(|variable| &**variable).collect();
    let stage = Scene { outputs: &["1000x800"], environment: &environment, ..Scene::default() }.open();
    let names = block_on(async { DBusProxy::new(&bus.connect().await).await.unwrap() });
    for name in [HANDLER, "org.gnome.keyring.SystemPrompter", "org.gnome.keyring.PrivatePrompter"] {
        stage.desk.until(name, |_| block_on(names.name_has_owner(name.try_into().unwrap())).unwrap());
    }
    let text = "Unlock “Work”\nIt is encrypted.";
    let password = |id: &'static str| asks(&bus, "AskPassword", (id, text, "", "", "", 1u32 | 8));

    let said = password("one");
    wait(&stage, "ask", true);
    let another = password("two");
    WRITTEN.into_iter().for_each(|key| stage.key(key));
    // Show Password, Never, Until Logout, Forever. Go back to the field before confirming.
    for key in [TAB, TAB, TAB, TAB, 57] {
        stage.key(key);
    }
    stage.desk.control(&Command::Key { code: 42, pressed: true });
    for _ in 0..4 {
        stage.key(TAB);
    }
    stage.desk.control(&Command::Key { code: 42, pressed: false });
    stage.key(ENTER);
    let (result, answer) = said.recv_timeout(LONG).unwrap();
    assert_eq!((result, <&str>::try_from(&answer["password"]).unwrap()), (0, "asdf"));
    assert_eq!(u32::try_from(&answer["password_save"]).unwrap(), 2);

    // The next one waits for its turn, and has nothing of the one before.
    wait(&stage, "ask", true);
    stage.key(ESCAPE);
    assert_eq!(another.recv_timeout(LONG).unwrap().0, 1);
    wait(&stage, "ask", false);

    // Three buttons and a list of programs, without anything to write: Enter alone answers nothing.
    let choices = vec!["Unmount Anyway", "Wait", "Cancel"];
    let me = i32::try_from(std::process::id()).unwrap();
    let said = asks(&bus, "ShowProcesses", ("three", "It is busy\nClose these.", "", vec![me], choices));
    wait(&stage, "ask", true);
    stage.key(ENTER);
    assert!(said.try_recv().is_err());
    stage.key(TAB);
    stage.key(TAB);
    stage.key(ENTER);
    let (result, answer) = said.recv_timeout(LONG).unwrap();
    assert_eq!((result, i32::try_from(&answer["choice"]).unwrap()), (0, 1));
    wait(&stage, "ask", false);
}

#[test]
fn a_command_is_written_and_run() {
    let stage = Scene { apps: &[("Asdf", "text-editor")], ..Scene::default() }.open();
    let opens = || {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.press(F2);
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
        wait(&stage, "run", true);
    };
    opens();
    // There is no such program, so it stays and says so.
    WRITTEN[..3].iter().for_each(|key| stage.key(*key));
    stage.key(ENTER);
    wait(&stage, "run", true);
    // The app's name does. Tab writes the rest of it.
    stage.key(TAB);
    stage.key(ENTER);
    stage.starts("Asdf");
    wait(&stage, "run", false);
    opens();
    stage.key(ESCAPE);
    wait(&stage, "run", false);
}

fn picture(stage: &Stage, surface: &str, name: &str, scheme: &str) {
    stage.settle();
    let report = stage.desk.report();
    let [x, y, w, h] = report.surfaces.iter().find(|one| one.name == surface).unwrap().rect.unwrap();
    if name == "confirm" {
        let [left, top, width, height] = report.places[0].1;
        assert!((x - left - (width - w) / 2.).abs() <= 1.);
        assert!((y - top - (height - h) / 2.).abs() <= 1.);
    }
    let bounds = (x as u32 - 24, y as u32 - 24, w as u32 + 48, h as u32 + 48);
    golden!("dialogs", &format!("{name}-{scheme}"), stage.desk.capture(1).part(bounds));
}

fn scene(scheme: &str, environment: &[&str], contrast: bool) -> Stage {
    Scene {
        outputs: &["1000x800"],
        settings: &format!("appearance.style = '{scheme}'\naccessibility.high-contrast = {contrast}"),
        environment,
        apps: &[("Asdf", "text-editor"), ("Notes", "text-editor"), ("Files", "folder")],
        ..Scene::default()
    }
    .open()
}

fn prompt(scheme: &str, case: &str) {
    let environment = format!("STAGE_DIALOG={case}");
    let stage = scene(scheme, &[&environment], false);
    wait(&stage, "ask", true);
    let write = || WRITTEN.into_iter().for_each(|key| stage.press(key));
    match case {
        "unlock" | "mount" | "pin" | "enterprise" => write(),
        "wrong" => {
            let height = || stage.desk.report().surfaces.iter().find(|one| one.name == "ask").unwrap().rect.unwrap()[3];
            let initial = height();
            write();
            stage.key(ENTER);
            std::thread::sleep(Duration::from_millis(350));
            stage.settle();
            assert!(is_open(&stage.desk.report(), "ask"), "a slow reply closed the keyring");
            std::fs::write(stage.folder().join("retry"), "").unwrap();
            stage.rest(|r| r.surfaces.iter().any(|s| s.name == "ask" && s.rect.is_some_and(|rect| rect[3] > initial)));
            wait(&stage, "ask", true);
            assert!(height() > initial);
        }
        "wifi" => {
            let shared = || crate::protocols::capture::screencopy(&stage.desk, (1000, 800)).part((300, 180, 400, 440));
            let entry = || stage.desk.capture(1).part((330, 350, 340, 70));
            let before = shared();
            write();
            stage.key(ENTER);
            assert!(is_open(&stage.desk.report(), "ask"), "four characters are not a WPA key");
            assert!(!stage.started("answered"));
            write();
            stage.key(TAB);
            stage.key(TAB);
            let masked = entry();
            stage.key(57);
            assert!(masked != entry(), "Show Password had no effect on the entry");
            assert!(before == shared(), "a revealed password reached the recorder");
            stage.key(57);
            stage.desk.control(&Command::Key { code: 42, pressed: true });
            for _ in 0..2 {
                stage.key(TAB);
            }
            stage.desk.control(&Command::Key { code: 42, pressed: false });
        }
        "number" => {
            stage.press(2);
            stage.press(3);
        }
        "new" | "vpn" => {
            write();
            stage.key(ENTER);
            write();
            if case == "new" {
                stage.press(30);
                stage.key(ENTER);
                assert!(is_open(&stage.desk.report(), "ask"));
                assert!(!stage.started("answered"));
                stage.key(14);
            }
        }
        _ => {}
    }
    picture(&stage, "ask", case, scheme);
    match case {
        "display" => stage.press(ESCAPE),
        "busy" | "choose" => {
            stage.key(TAB);
            stage.key(TAB);
            stage.press(ENTER);
        }
        "wrong" => {
            write();
            stage.press(ENTER);
        }
        _ => stage.press(ENTER),
    }
    stage.starts("answered");
    if matches!(case, "unlock" | "wrong") {
        wait(&stage, "ask", false);
    }
}

fn contrast(scheme: &str, case: &str) {
    let stage = scene(scheme, &[&format!("STAGE_DIALOG={case}")], true);
    wait(&stage, "ask", true);
    picture(&stage, "ask", &format!("contrast-{case}"), scheme);
}

fn commands(scheme: &str) {
    let stage = scene(scheme, &[], false);
    let open = || {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.press(F2);
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
        wait(&stage, "run", true);
    };
    open();
    for key in &WRITTEN[..3] {
        stage.press(*key);
    }
    picture(&stage, "run", "run", scheme);
    stage.key(ENTER);
    picture(&stage, "run", "not-found", scheme);
    stage.key(TAB);
    stage.key(ENTER);
    stage.starts("Asdf");
    wait(&stage, "run", false);
    open();
    let empty = stage.desk.capture(1);
    stage.key(crate::stage::UP);
    assert!(empty != stage.desk.capture(1));
    stage.key(crate::stage::DOWN);
    assert!(empty == stage.desk.capture(1));
    stage.press(ESCAPE);
    wait(&stage, "run", false);
}

macro_rules! dialogs {
    ($scheme:ident, $($case:ident),+) => {
        mod $scheme {
            $(
                #[test]
                fn $case() {
                    super::prompt(stringify!($scheme), stringify!($case));
                }
            )+

            #[test]
            fn run() {
                super::commands(stringify!($scheme));
            }

            #[test]
            fn contrast_wifi() {
                super::contrast(stringify!($scheme), "wifi");
            }

            #[test]
            fn contrast_mount() {
                super::contrast(stringify!($scheme), "mount");
            }
        }
    };
}

macro_rules! both {
    ($($case:ident),+) => {
        dialogs!(light, $($case),+);
        dialogs!(dark, $($case),+);
    };
}

both!(
    unlock, wrong, new, confirm, wifi, enterprise, vpn, mount, busy, choose, file, quickshare, airdrop, service,
    display, code, pin, number, allow
);

#[test]
fn the_queue_still_asks_after_the_login_display_goes_away() {
    let bus = Bus::start();
    let address = format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address);
    let system = format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address);
    let environment = &[&*address, &*system, "STAGE_AGENTS=1"];
    let stage = Scene { outputs: &["1000x800"], environment, ..Scene::default() }.open();
    let names = block_on(async { DBusProxy::new(&bus.connect().await).await.unwrap() });
    stage.desk.until(HANDLER, |_| block_on(names.name_has_owner(HANDLER.try_into().unwrap())).unwrap());
    let shell = stage.desk.report().shell.unwrap();
    stage.desk.control(&Command::Disconnect { output: 1 });
    stage.desk.control(&Command::Connect { output: "1000x800".into() });
    stage.rest(|report| report.surfaces.iter().any(|s| s.picture.is_some()));
    assert_eq!(stage.desk.report().shell, Some(shell));
    let answer = asks(&bus, "AskPassword", ("one", "Unlock", "", "", "", 1u32));
    stage.desk.until("the password dialog", |report| {
        assert!(answer.try_recv().is_err(), "the queue refused the request");
        is_open(report, "ask")
    });
    wait(&stage, "ask", true);
    stage.key(ESCAPE);
    assert_eq!(answer.recv_timeout(LONG).unwrap().0, 1);
}

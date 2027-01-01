//! Power, the device name and installing updates on a private machine.
#[path = "dock.rs"]
mod dock;
use super::*;
use async_io::block_on;
use dwerg_services::{
    machine::{Ask, Known, Machine},
    power_care::{ChargeLimit, Helper, Hibernation, PowerCare, Profile, follow_profiles},
    updates::{Found, Places, Updates},
};
use dwerg_settings_app::{Request, UpdateStatus};
use std::sync::mpsc::{self, Sender};
use zbus::{Connection, connection::Builder, interface};

fn connect(bus: &fprintd::Fprintd) -> Connection {
    block_on(Builder::address(bus.address.as_str()).unwrap().build()).unwrap()
}

fn wait_for(app: &mut Settings<'_>, what: &str, ready: impl Fn(&mut Settings<'_>) -> bool) {
    app.wait(what, |app| {
        nd::system::run_pending(app.cx);
        app.cx.run_until_idle();
        ready(app)
    });
}

#[nd::test]
fn unavailable_controls_are_absent_from_the_page_and_search(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "power.lid = 'hibernate'\n");
    app.model.update(app.cx, |model, cx| {
        model.offer_power(None, ChargeLimit::Unsupported, Hibernation::default(), cx);
        model.offer_updates(None, Found::default(), UpdateStatus::Idle, cx);
    });
    app.page(Page::Power);
    assert_eq!(app.need("power.lid").value.as_deref(), Some("Suspend"));
    assert!(app.node("power.hibernate-after").is_none());
    assert!(app.node("power.charge-limit").is_none());
    assert!(app.node("mode-balanced").is_none());
    app.pick("power.lid", 1);
    app.pick("power.button", 1);
    app.settle();
    let value: Table = app.file().parse().unwrap();
    assert_eq!(value["power"]["lid"].as_str(), Some("lock"));
    assert_eq!(value["power"]["button"].as_str(), Some("ask"));
    app.page(Page::About);
    assert!(!app.text().contains("Software Updates"));
    for (query, key) in [
        ("charge limit", "power.charge-limit"),
        ("hibernate after", "power.hibernate-after"),
        ("updates", "updates.check"),
    ] {
        app.search(query);
        assert!(app.node(key).is_none());
    }
}

struct Profiles(String);
#[interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Profiles {
    #[zbus(property)]
    fn active_profile(&self) -> &str {
        &self.0
    }

    #[zbus(property)]
    fn set_active_profile(&mut self, profile: String) {
        self.0 = profile;
    }

    #[zbus(property)]
    fn profiles(&self) -> Vec<std::collections::HashMap<&str, zbus::zvariant::Value<'static>>> {
        Profile::ALL.map(|profile| std::collections::HashMap::from([("Profile", profile.to_wire().into())])).into()
    }
}

#[nd::test]
fn power_mode_and_the_quick_tile_share_the_profile_service(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let bus = fprintd::Fprintd::start("", 0, &[]);
    let (send, received) = mpsc::channel();
    let server = connect(&bus);
    block_on(server.object_server().at("/org/freedesktop/UPower/PowerProfiles", Profiles("balanced".into()))).unwrap();
    block_on(server.request_name("org.freedesktop.UPower.PowerProfiles")).unwrap();
    let machine = Machine::new(app._folder.path().into(), Some(connect(&bus)));
    let requests = app.model.update(app.cx, |model, _| model.requests());
    let mut tile = Known::default();
    let listener = connect(&bus);
    let (stop, closed) = async_channel::bounded::<()>(1);
    let worker = std::thread::spawn(move || {
        block_on(futures_lite::future::or(
            async { follow_profiles(&listener, |state| send.send(Told::Profiles(state)).unwrap()).await.unwrap() },
            async {
                let _ = closed.recv().await;
            },
        ));
    });
    let update = || received.recv_timeout(Duration::from_secs(3)).unwrap();
    let initial = update();
    tile.hear(initial.clone());
    app.model.update(app.cx, |model, cx| model.hear(News::Told(initial), cx));
    app.page(Page::Power);
    for mode in [Profile::Performance, Profile::Balanced, Profile::PowerSaver] {
        app.click(&format!("mode-{}", mode.to_wire()));
        let Request::Ask(number, ask) = requests.try_recv().unwrap() else { panic!("no profile request") };
        assert!(ask == Ask::Profile(mode));
        let answer = block_on(machine.run(ask));
        assert!(answer.is_ok());
        let next = update();
        tile.hear(next.clone());
        assert_eq!(tile.profiles.as_ref().unwrap().active, mode);
        app.model.update(app.cx, |model, cx| {
            model.hear(News::Done(number, answer), cx);
            model.hear(News::Told(next), cx);
        });
        assert_eq!(app.model.read(app.cx).machine().known().profiles, tile.profiles);
    }
    block_on(machine.run(Ask::Profile(Profile::Balanced))).unwrap();
    let next = update();
    app.model.update(app.cx, |model, cx| model.hear(News::Told(next), cx));
    app.cx.run_until_idle();
    drop(stop);
    worker.join().unwrap();
    assert_eq!(app.need("mode-balanced").checked, Some(true));
    assert_eq!(app.need("mode-power-saver").checked, Some(false));
    assert!(app.file().is_empty());
}

fn helper(root: &std::path::Path, code: &str) -> Helper {
    let program = root.join("helper");
    fs::write(&program, format!("#!/bin/sh\n{code}\n")).unwrap();
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(&program, mode).unwrap();
    Helper { program, elevate: None }
}

#[nd::test]
fn charge_level_sleep_and_retry_reach_the_power_service(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let bus = fprintd::Fprintd::start("", 0, &[]);
    let root = app._folder.path().to_owned();
    let battery = root.join("sys/class/power_supply/BAT0");
    fs::create_dir_all(&battery).unwrap();
    fs::write(battery.join("type"), "Battery").unwrap();
    fs::write(battery.join("charge_control_end_threshold"), "100").unwrap();
    let power = PowerCare::new(connect(&bus), root.clone(), helper(&root, "exit 126"));
    let limit = block_on(power.charge_limit());
    let sleep = Hibernation { hibernate: true, after_suspend: true, hybrid: false };
    app.model.update(app.cx, |model, cx| model.offer_power(Some(power), limit, sleep, cx));
    app.page(Page::Power);
    app.click("power.charge-limit");
    wait_for(&mut app, "polkit refused", |a| a.node("power.charge-limit-retry").is_some());
    assert!(app.file().is_empty());
    helper(&root, r#"echo "$1 $2" >> "$(dirname "$0")/calls""#);
    app.click("power.charge-limit-retry");
    wait_for(&mut app, "charge limit", |a| a.node("charge-level").is_some());
    app.settle();
    app.write("charge-level", "75");
    wait_for(&mut app, "75%", |a| a.file().contains("charge-limit = 75"));
    app.click("power.charge-limit");
    wait_for(&mut app, "full", |a| a.file().contains("charge-limit = 100"));
    app.pick("power.hibernate-after", 13);
    wait_for(&mut app, "two hours", |a| a.file().contains("hibernate-after = 7200"));
    app.pick("power.button", 1);
    app.pick("power.lid", 1);
    app.settle();
    assert_eq!(app.file().matches("\"hibernate\"").count(), 2);
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "charge-limit 80\ncharge-limit 75\ncharge-limit 100\nhibernate-after 7200\n"
    );
    app.model.update(app.cx, |model, cx| model.offer_power(None, ChargeLimit::Fixed { at: 85, on: false }, sleep, cx));
    app.click("power.charge-limit");
    app.settle();
    assert!(app.file().contains("charge-limit = 85"));
    assert!(app.node("charge-level").is_none());
}

struct Host(Sender<(String, bool)>);

#[interface(name = "org.freedesktop.hostname1")]
impl Host {
    fn set_pretty_hostname(&self, name: String, interactive: bool) -> zbus::fdo::Result<()> {
        self.0.send((name.clone(), interactive)).unwrap();
        if name == "Refuse" { Err(zbus::fdo::Error::AccessDenied("denied".into())) } else { Ok(()) }
    }
}

#[nd::test]
fn the_device_name_uses_the_pretty_name_and_asks_interactively(cx: &mut TestApp) {
    let bus = fprintd::Fprintd::start("", 0, &[]);
    let server = connect(&bus);
    let (send, received) = mpsc::channel();
    block_on(server.object_server().at("/org/freedesktop/hostname1", Host(send))).unwrap();
    block_on(server.request_name("org.freedesktop.hostname1")).unwrap();
    let mut app = Settings::open(cx, "");
    app.offer_maintenance();
    let host = dwerg_setup::HostService::new(&connect(&bus));
    app.window
        .root()
        .update(app.cx, |view, cx| view.offer_system(Default::default(), "Notebook".into(), Some(host), cx));
    app.page(Page::About);
    app.type_in("device-name", "Refuse");
    app.click("save-device-name");
    wait_for(&mut app, "a refusal", |a| a.text().contains("Couldn’t rename"));
    assert_eq!(received.recv_timeout(Duration::from_secs(2)).unwrap(), ("Refuse".into(), true));
    app.type_in("device-name", "Work Station");
    let field = app.need("device-name");
    app.cx.emit(field.id, TextSubmitted { text: "Work Station".into() });
    wait_for(&mut app, "a saved name", |a| a.node("save-device-name").is_none());
    assert_eq!(received.recv_timeout(Duration::from_secs(2)).unwrap(), ("Work Station".into(), true));
    assert_eq!(app.need("device-name").value.as_deref(), Some("Work Station"));
    assert!(app.file().is_empty());
}

struct Login(Sender<bool>);
#[interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    fn reboot(&self, interactive: bool) {
        self.0.send(interactive).unwrap();
    }
}

fn update_service(bus: &fprintd::Fprintd, root: &std::path::Path, fails: bool) -> Updates {
    let places = Places { root: root.into(), state: Some(root.join("updates.json")), fetches: "/bin/true".into() };
    let store = dwerg_store::fake::store(dwerg_store::fake::Behaviour { step: Duration::from_millis(20), fails });
    Updates::new(store, connect(bus), places)
}

#[nd::test]
fn about_counts_only_installable_updates_and_never_prints_program_errors(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let store = dwerg_store::fake::store(Default::default());
    block_on(store.load());
    let mut update = store.updates().pop().unwrap();
    update.together = false;
    update.from = Some("8.39.3".into());
    update.to.clone_from(&update.from);
    let diagnostic = "unrecognized subcommand 'managed'";
    let error = dwerg_store::Error::Spec(diagnostic.into());
    let mut found = Found {
        refused: vec![(update.offer.clone(), error.clone())],
        software: Some(vec![update]),
        checked: Some(1_798_394_400),
        ..Default::default()
    };
    app.model.update(app.cx, |model, cx| model.offer_updates(None, found.clone(), UpdateStatus::Idle, cx));
    app.page(Page::About);
    assert!(app.text().contains("1 update can’t be installed"));
    assert!(app.text().contains("FormalSpec") && !app.text().contains(diagnostic));
    app.need("check-updates");
    app.need("updates.check");
    assert!(app.node("update-all").is_none());
    app.click("update-details");
    let row = app.need("software-0");
    let help = row.iter().filter(|n| n.role == Role::Text).map(|n| n.name.as_str()).collect::<Vec<_>>();
    assert_eq!(&help[1..], ["App · Version 8.39.3", "FormalSpec didn’t approve this change."]);
    assert!(!app.text().contains(diagnostic));
    found.refused[0].1 = dwerg_store::Error::OldFormalSpec;
    found.failed.push(("Software".into(), error));
    app.model.update(app.cx, |model, cx| model.offer_updates(None, found.clone(), UpdateStatus::Idle, cx));
    app.cx.run_until_idle();
    assert!(app.text().contains("Couldn’t check Software") && !app.text().contains(diagnostic));
    assert!(app.text().contains("Update FormalSpec first"));
    found.refused.clear();
    app.model.update(app.cx, |model, cx| model.offer_updates(None, found, UpdateStatus::Idle, cx));
    app.cx.run_until_idle();
    assert!(app.text().contains("1 update available") && !app.text().contains(diagnostic));
    assert!(app.text().contains("Version 8.39.3") && !app.text().contains("8.39.3 →"));
    app.click("update-details");
    app.go_to("updates.check");
    app.need("updates.check");
}

#[nd::test]
fn check_notes_install_and_reopen_while_updating(cx: &mut TestApp) {
    let bus = fprintd::Fprintd::start("", 0, &[]);
    let server = connect(&bus);
    let (send, installed) = mpsc::channel();
    let mut app = Settings::open(cx, "");
    let root = app._folder.path();
    let file = root.join("dock.cab");
    fs::write(&file, "dock").unwrap();
    block_on(server.object_server().at(
        "/",
        dock::Dock {
            uri: format!("file://{}", file.display()),
            installed: send,
            ready: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            restart: false,
        },
    ))
    .unwrap();
    block_on(server.request_name("org.freedesktop.fwupd")).unwrap();
    let service = update_service(&bus, root, false);
    let found = block_on(service.look());
    app.model.update(app.cx, |model, cx| model.offer_updates(Some(service), found, UpdateStatus::Idle, cx));
    app.page(Page::About);
    app.click("update-details");
    app.click("check-updates");
    wait_for(&mut app, "a network check", |a| a.text().contains("Last checked") && a.need("update-all").enabled);
    assert!(app.text().contains("1.0 → 2.0"));
    assert!(app.text().contains("Firefox"));
    app.click("notes-dock");
    assert!(app.text().contains("Improves charging."));
    assert!(app.text().contains("Faster wake."));
    assert!(!app.text().contains("<em>"));
    assert!(overflowing_page_is_a_stop(&mut app, "release-notes"));
    app.go_to("about");
    app.pick("updates.check", 1);
    app.settle();
    assert!(app.file().contains("weekly"));
    app.click("update-all");
    wait_for(&mut app, "progress", |a| a.node("update-progress").is_some());
    app.cx.close_window(app.window.id());
    app.cx.run_until_idle();
    assert_eq!(app.cx.window_ids().count(), 0);
    app.window = dwerg_settings_app::open(app.cx, app.model.clone(), Page::About);
    app.cx.run_until_idle();
    app.need("update-progress");
    assert!(app.node("update-all").is_none());
    wait_for(&mut app, "firmware waits for restart", |a| a.node("restart-updates").is_some());
    assert_eq!(installed.recv_timeout(Duration::from_secs(2)).unwrap(), "dock");
    assert!(app.node("update-all").is_none());
}

#[nd::test]
fn restart_to_finish_asks_the_private_login_service(cx: &mut TestApp) {
    // The restart service connects to the system bus. Bind the entire test process to a private one.
    let Ok(guid) = std::env::var("DWERG_TEST_LOGIN_GUID") else {
        let bus = fprintd::Fprintd::start("", 0, &[]);
        let server = connect(&bus);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "maintenance::restart_to_finish_asks_the_private_login_service"])
            .env("DBUS_SYSTEM_BUS_ADDRESS", &bus.address)
            .env("DWERG_TEST_LOGIN_GUID", server.server_guid().as_str())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let server = block_on(dwerg_services::bus::system()).unwrap();
    assert_eq!(server.server_guid().as_str(), guid);
    let (reboot, restarted) = mpsc::channel();
    block_on(server.object_server().at("/org/freedesktop/login1", Login(reboot))).unwrap();
    block_on(server.request_name("org.freedesktop.login1")).unwrap();
    let mut app = Settings::open(cx, "");
    let found = Found { software: Some(Vec::new()), restart: true, ..Default::default() };
    app.model.update(app.cx, |model, cx| model.offer_updates(None, found, UpdateStatus::Idle, cx));
    app.page(Page::About);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("restart-updates");
    assert!(!restarted.recv_timeout(Duration::from_secs(3)).unwrap());
}

#[nd::test]
fn a_package_failure_says_what_failed_and_retries_the_install(cx: &mut TestApp) {
    let bus = fprintd::Fprintd::start("", 0, &[]);
    let mut app = Settings::open(cx, "");
    let service = update_service(&bus, app._folder.path(), true);
    let found = block_on(service.look());
    app.model.update(app.cx, |model, cx| model.offer_updates(Some(service), found, UpdateStatus::Idle, cx));
    app.page(Page::About);
    for _ in 0..2 {
        app.click("update-all");
        assert!(app.node("update-activity").is_some());
        wait_for(&mut app, "package failure", |a| a.text().contains("Try Again"));
        assert!(app.text().contains("Couldn’t update") && app.text().contains("no connection"));
    }
}

#[nd::test]
fn review_a_failed_update_shows_beside_a_restart(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let store = dwerg_store::fake::store(Default::default());
    block_on(store.load());
    let found = Found { software: Some(store.updates()), restart: true, ..Default::default() };
    let failed = "Couldn’t update Thunderbolt Dock: connect the power supply first.";
    app.model.update(app.cx, |model, cx| {
        model.offer_updates(None, found, UpdateStatus::Failed(failed.into()), cx);
    });
    app.page(Page::About);
    assert!(app.text().contains("Restart required"));
    assert!(app.text().contains(failed), "the failure is not on the page");
}

#[nd::test]
fn review_a_source_that_failed_shows_beside_the_updates_of_the_others(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let store = dwerg_store::fake::store(Default::default());
    block_on(store.load());
    let firmware = ("fwupd".to_owned(), dwerg_store::Error::Failed { program: "fwupd".into(), said: "exit 1".into() });
    let flathub = ("Flathub".to_owned(), dwerg_store::Error::Offline("no route".into()));
    let failed = vec![flathub, firmware.clone(), firmware];
    let found = Found { software: Some(store.updates()), failed, offline: true, ..Default::default() };
    app.model.update(app.cx, |model, cx| model.offer_updates(None, found, UpdateStatus::Idle, cx));
    app.page(Page::About);
    let closed = app.text().contains("Couldn’t check") || app.text().contains("No network");
    assert!(app.text().contains("Flathub") && app.text().contains("no connection"));
    let firmware = "The firmware service (fwupd) couldn’t check for updates.";
    assert_eq!(app.need("install-row").iter().filter(|n| n.name == firmware).count(), 1);
    assert_eq!(app.text().matches("fwupd").count(), 1);
    assert!(!app.text().contains("no route") && !app.text().contains("exit 1"));
    app.click("update-details");
    assert!(app.text().contains("Flathub"), "nobody says which source failed");
    assert!(closed, "the closed summary says nothing of it");
    walk_tabs(&mut app, Page::About);
}

#[test]
fn show_at_login_belongs_only_to_login() {
    let groups = homes(Page::Privacy);
    let titles = groups
        .iter()
        .filter_map(|(title, rows)| rows.iter().any(|row| row.key == "privacy.show-at-login").then_some(*title));
    assert_eq!(titles.collect::<Vec<_>>(), ["Login"]);
}

#[nd::test]
fn search_reveals_the_moved_power_mode_and_update_list(cx: &mut TestApp) {
    use dwerg_services::power_care::{Profile, ProfilesState};
    let mut app = Settings::open(cx, "");
    let store = dwerg_store::fake::store(Default::default());
    block_on(store.load());
    let found = Found { software: Some(store.updates()), ..Default::default() };
    app.model.update(app.cx, |model, cx| {
        let profiles = ProfilesState { active: Profile::Balanced, available: Profile::ALL.to_vec() };
        model.hear(News::Told(Told::Profiles(Some(profiles))), cx);
        model.offer_updates(None, found, UpdateStatus::Idle, cx);
    });
    app.search("power mode");
    app.click("open-power");
    assert_eq!(app.marked().as_deref(), Some("mode-balanced"));
    app.search("software updates");
    app.click("open-about");
    app.need("software-0");
    app.need("updates.check");
    walk_tabs(&mut app, Page::About);
}

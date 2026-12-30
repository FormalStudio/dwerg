//! The limit of the battery and hibernation, against stand-ins for UPower and logind, and files in place of the kernel's.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_services::power_care::{
    self, ChargeLimit, Error, Helper, Hibernation, Keeper, PowerCare, Sleep, Wants,
    helper::{self, Change},
};
use dwerg_settings::{Origin, Settings};
use futures_lite::future::or;
use zbus::{Connection, interface, zvariant::OwnedObjectPath};

mod players;
use players::Bus;

const BATTERY: &str = "/org/freedesktop/UPower/devices/battery_BAT0";
const POLICY: &str = include_str!("../../../packaging/power/org.dwerg.power.policy");

struct UPower;

#[interface(name = "org.freedesktop.UPower")]
impl UPower {
    fn enumerate_devices(&self) -> Vec<OwnedObjectPath> {
        ["/org/freedesktop/UPower/devices/mouse", BATTERY].map(|path| path.try_into().unwrap()).into()
    }
}

struct Device {
    supplies: bool,
    supported: bool,
    on: Arc<AtomicBool>,
}

#[interface(name = "org.freedesktop.UPower.Device")]
impl Device {
    #[zbus(property, name = "Type")]
    fn kind(&self) -> u32 {
        2
    }

    #[zbus(property)]
    fn power_supply(&self) -> bool {
        self.supplies
    }

    #[zbus(property)]
    fn charge_threshold_supported(&self) -> bool {
        self.supported
    }

    #[zbus(property)]
    fn charge_threshold_enabled(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    #[zbus(property)]
    fn charge_end_threshold(&self) -> u32 {
        85
    }

    fn enable_charge_threshold(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }
}

/// UPower with a mouse and a battery, and the switch of the battery's limit.
async fn upower(bus: &Bus, supported: bool) -> (Connection, Arc<AtomicBool>) {
    let on = Arc::new(AtomicBool::new(false));
    let there = bus.connect().await;
    let server = there.object_server();
    server.at("/org/freedesktop/UPower", UPower).await.unwrap();
    let mouse = Device { supplies: false, supported: true, on: Arc::default() };
    server.at("/org/freedesktop/UPower/devices/mouse", mouse).await.unwrap();
    server.at(BATTERY, Device { supplies: true, supported, on: on.clone() }).await.unwrap();
    there.request_name("org.freedesktop.UPower").await.unwrap();
    (there, on)
}

#[derive(Clone)]
struct Logind {
    can: [&'static str; 3],
    asked: Arc<Mutex<Vec<&'static str>>>,
}

#[interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn can_hibernate(&self) -> &str {
        self.can[0]
    }

    fn can_hybrid_sleep(&self) -> &str {
        self.can[1]
    }

    fn can_suspend_then_hibernate(&self) -> &str {
        self.can[2]
    }

    fn suspend(&self, _interactive: bool) {
        self.asked.lock().unwrap().push("suspend");
    }

    fn hibernate(&self, _interactive: bool) {
        self.asked.lock().unwrap().push("hibernate");
    }

    fn hybrid_sleep(&self, _interactive: bool) {
        self.asked.lock().unwrap().push("hybrid");
    }

    fn suspend_then_hibernate(&self, _interactive: bool) {
        self.asked.lock().unwrap().push("then hibernate");
    }
}

async fn logind(bus: &Bus, can: [&'static str; 3]) -> (Connection, Logind) {
    let logind = Logind { can, asked: Arc::default() };
    let there = bus.connect().await;
    there.object_server().at("/org/freedesktop/login1", logind.clone()).await.unwrap();
    there.request_name("org.freedesktop.login1").await.unwrap();
    (there, logind)
}

fn put(root: &Path, file: &str, text: &str) {
    let file = root.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn read(root: &Path, file: &str) -> String {
    fs::read_to_string(root.join(file)).unwrap_or_default().trim().to_owned()
}

const END: &str = "sys/class/power_supply/BAT0/charge_control_end_threshold";
const START: &str = "sys/class/power_supply/BAT0/charge_control_start_threshold";
const DELAY: &str = "etc/systemd/sleep.conf.d/50-dwerg.conf";

/// A laptop whose kernel has a limit, with a charger and a mouse.
fn laptop(root: &Path) {
    put(root, "sys/class/power_supply/AC/type", "Mains\n");
    put(root, "sys/class/power_supply/BAT0/type", "Battery\n");
    put(root, END, "100\n");
    put(root, "sys/class/power_supply/mouse/type", "Battery\n");
    put(root, "sys/class/power_supply/mouse/scope", "Device\n");
    put(root, "sys/class/power_supply/mouse/charge_control_end_threshold", "77\n");
}

/// A helper that writes down what it is asked, and does it with these files.
fn stand_in(root: &Path) -> Helper {
    let program = root.join("helper");
    let root = root.display();
    let text = format!(
        "#!/bin/sh\necho \"$@\" >>{root}/asked\n[ ! -e {root}/refuses ] || exit 126\ncase $1 in\n\
         charge-limit) echo $2 >{root}/{END} ;;\n\
         *) mkdir -p {root}/etc/systemd/sleep.conf.d && echo HibernateDelaySec=$2 >{root}/{DELAY} ;;\nesac\n"
    );
    fs::write(&program, text).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    Helper { program, elevate: None }
}

#[test]
fn a_battery_that_upower_can_stop_is_upowers() {
    block_on(async {
        let bus = Bus::start();
        let (_there, on) = upower(&bus, true).await;
        let root = bus.folder.path().join("root");
        laptop(&root);
        let care = PowerCare::new(bus.connect().await, root.clone(), stand_in(&root));
        assert_eq!(care.charge_limit().await, ChargeLimit::Fixed { at: 85, on: false });
        care.set_charge_limit(80).await.unwrap();
        assert!(on.load(Ordering::Relaxed));
        assert_eq!(care.charge_limit().await, ChargeLimit::Fixed { at: 85, on: true });
        care.set_charge_limit(100).await.unwrap();
        assert!(!on.load(Ordering::Relaxed));
        assert_eq!(read(&root, "asked"), "", "the kernel's files are left alone");
    });
}

#[test]
fn one_that_only_the_kernel_can_stop_is_the_helpers_and_others_are_unsupported() {
    block_on(async {
        let bus = Bus::start();
        let (_there, _) = upower(&bus, false).await;
        let root = bus.folder.path().join("root");
        laptop(&root);
        let care = PowerCare::new(bus.connect().await, root.clone(), stand_in(&root));
        assert_eq!(care.charge_limit().await, ChargeLimit::Any { now: 100 });
        care.set_charge_limit(80).await.unwrap();
        assert_eq!(care.charge_limit().await, ChargeLimit::Any { now: 80 });
        assert_eq!(read(&root, "asked"), "charge-limit 80");
        put(&root, "refuses", "");
        assert!(matches!(care.set_charge_limit(70).await, Err(Error::Refused)));
        fs::remove_file(root.join(END)).unwrap();
        assert_eq!(care.charge_limit().await, ChargeLimit::Unsupported, "the limit of a mouse is not the machine's");
        assert!(matches!(care.set_charge_limit(80).await, Err(Error::Unsupported)));
    });
}

#[test]
fn hibernation_is_offered_only_where_logind_says_yes() {
    block_on(async {
        let bus = Bus::start();
        let us = bus.connect().await;
        let care = PowerCare::new(us.clone(), bus.folder.path().into(), Helper::default());
        assert_eq!(care.hibernation().await, Hibernation::default(), "there is no logind");
        {
            let (there, logind) = logind(&bus, ["yes", "na", "yes"]).await;
            let can = Hibernation { hibernate: true, hybrid: false, after_suspend: true };
            assert_eq!(care.hibernation().await, can);
            for how in [Sleep::Suspend, Sleep::ThenHibernate, Sleep::Hibernate, Sleep::Hybrid] {
                power_care::sleep(&us, how).await.unwrap();
            }
            assert_eq!(*logind.asked.lock().unwrap(), ["suspend", "then hibernate", "hibernate", "hybrid"]);
            there.release_name("org.freedesktop.login1").await.unwrap();
        }
        let (_there, logind) = logind(&bus, ["challenge", "no", "na"]).await;
        assert_eq!(care.hibernation().await, Hibernation::default());
        power_care::sleep(&us, Sleep::ThenHibernate).await.unwrap();
        assert_eq!(*logind.asked.lock().unwrap(), ["suspend"], "it can still sleep");
    });
}

fn settings(toml: &str) -> Settings {
    let (settings, mistakes) = Settings::from_layers([(Origin::User, toml.to_owned())], &Settings::default());
    assert_eq!(mistakes, []);
    settings
}

#[test]
fn the_machine_is_kept_as_the_settings_have_it() {
    block_on(async {
        let bus = Bus::start();
        let (_there, _logind) = logind(&bus, ["yes"; 3]).await;
        let root = bus.folder.path().join("root");
        laptop(&root);
        put(&root, END, "60");
        let care = PowerCare::new(bus.connect().await, root.clone(), stand_in(&root));
        let (keeper, hears) = Keeper::new();
        let checks = async {
            let asked = async |lines: &[&str]| {
                for _ in 0..1000 {
                    if read(&root, "asked").lines().eq(lines.iter().copied()) {
                        return;
                    }
                    Timer::after(Duration::from_millis(5)).await;
                }
                panic!("{lines:?} and not {:?}", read(&root, "asked"));
            };
            let set = |toml: &str| keeper.set(Wants::of(&settings(toml)));
            // What somebody else has set is not touched until the user sets something.
            set("");
            set("[power]\ncharge-limit = 60\nhibernate-after = 0");
            Timer::after(Duration::from_millis(100)).await;
            asked(&[]).await;
            set("[power]\ncharge-limit = 80\nhibernate-after = 3600");
            asked(&["charge-limit 80", "hibernate-after 3600"]).await;
            set("[power]\nhibernate-after = 3600");
            asked(&["charge-limit 80", "hibernate-after 3600", "charge-limit 100"]).await;
            set("");
            asked(&["charge-limit 80", "hibernate-after 3600", "charge-limit 100", "hibernate-after 0"]).await;
        };
        or(checks, care.keep(hears)).await;
    });
}

#[test]
fn the_helper_takes_a_verb_and_a_number_and_nothing_else() {
    // As root it would do what it is asked. The box of the tests is root's, and so is the way to what was built there.
    let folder = tempfile::tempdir().unwrap();
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let program = folder.path().join("helper");
    fs::copy(env!("CARGO_BIN_EXE_dwerg-power-helper"), &program).unwrap();
    let ask = |arguments: &[&str]| {
        let mut command = Command::new(&program);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let command = command.args(arguments);
        let command = if rustix::process::geteuid().is_root() { command.uid(65534) } else { command };
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{arguments:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let actions = [["charge-limit", "80"], ["hibernate-after", "7200"], ["hibernate-after", "0"]];
    for arguments in actions {
        assert_eq!(ask(&arguments), "only root can do that\n");
        let annotation = format!("argv1\">{}</annotate>", arguments[0]);
        assert_eq!(POLICY.matches(&annotation).count(), 1, "{annotation}");
    }
    assert_eq!(POLICY.matches(power_care::HELPER).count(), 2);
    let wrong: [&[&str]; 12] = [
        &[],
        &["charge-limit"],
        &["charge-limit", "49"],
        &["charge-limit", "101"],
        &["charge-limit", "+80"],
        &["charge-limit", "80 "],
        &["charge-limit", "80", "80"],
        &["charge-limit", "../../etc/passwd"],
        &["hibernate-after", "86401"],
        &["hibernate-after", "1\nx"],
        &["hibernate-after", ""],
        &["suspend", "80"],
    ];
    for arguments in wrong {
        assert!(!ask(arguments).contains("only root"), "{arguments:?}");
    }
}

#[test]
fn the_helper_writes_where_the_battery_stops_and_when_the_machine_hibernates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let limit = |percent| helper::serve(Change::ChargeLimit(percent), root);
    limit(80).unwrap_err();
    laptop(root);
    limit(80).unwrap();
    assert_eq!(read(root, END), "80");
    put(root, START, "40");
    for percent in [60, 100] {
        limit(percent).unwrap();
        assert_eq!((read(root, END), read(root, START)), (percent.to_string(), "40".into()), "nobody asked for more");
    }
    assert_eq!(read(root, "sys/class/power_supply/mouse/charge_control_end_threshold"), "77");
    let hibernate = |seconds| helper::serve(Change::HibernateAfter(seconds), root).unwrap();
    hibernate(0);
    hibernate(7200);
    assert_eq!(read(root, DELAY), "[Sleep]\nHibernateDelaySec=7200");
    hibernate(0);
    assert!(!root.join(DELAY).exists());
}

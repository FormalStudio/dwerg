//! Updates, with the store's own stand-in for packages and an fwupd on a bus of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_io::block_on;
use dwerg_services::updates::{Error, Firmware, Found, Phase, Places, Step, Updates, is_restart_needed};
use dwerg_settings::UpdateCheck;
use dwerg_store::{
    Engine, Environment, Error as StoreError, Installed, Job, Kind, Offer, OfferId, OnMachine, Preferences, Reach,
    Source, SourceId, SourceInfo, Store, fake,
};
use sha2::{Digest, Sha256};
use zbus::{
    Connection, DBusError, interface,
    object_server::SignalEmitter,
    zvariant::{OwnedFd, Value},
};

mod players;
mod user;
use players::Bus;
use user::User;

type Dict = HashMap<&'static str, Value<'static>>;
type Refuses = fn(String) -> Refusal;

const CABINET: &[u8] = b"a cabinet with firmware in it";

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.freedesktop.fwupd")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    NothingToDo(String),
    AcPowerRequired(String),
    AuthFailed(String),
}

#[derive(Default)]
struct Daemon {
    /// Where the file of the update is.
    uri: String,
    checksum: String,
    version: &'static str,
    /// What `Install` was given.
    installed: Vec<(String, Vec<u8>, String)>,
    waits: bool,
    /// The dock has an update as well, and any update of it needs a start.
    is_dock_old: bool,
    refuses: Option<Refuses>,
}

struct Fwupd(Arc<Mutex<Daemon>>);

#[interface(name = "org.freedesktop.fwupd")]
impl Fwupd {
    #[zbus(property)]
    fn daemon_version(&self) -> &str {
        "2.0.16"
    }

    #[zbus(property)]
    fn status(&self) -> u32 {
        1
    }

    #[zbus(property)]
    fn percentage(&self) -> u32 {
        0
    }

    fn get_devices(&self) -> Vec<Dict> {
        let (waits, is_dock_old) = {
            let daemon = self.0.lock().unwrap();
            (daemon.waits, daemon.is_dock_old)
        };
        let device = |id: &'static str, name: &'static str, flags: u64, state: u32| {
            HashMap::from([
                ("DeviceId", id.into()),
                ("Name", name.into()),
                ("Vendor", "Someone".into()),
                ("Version", "1.2.3".into()),
                ("Flags", flags.into()),
                ("UpdateState", state.into()),
            ])
        };
        vec![
            // Updatable, on power only, and in a list.
            device("system", "System Firmware", 0b10_1010, if waits { 4 } else { 0 }),
            // In a list with nothing newer.
            device("dock", "Dock", if is_dock_old { 0b1_0010_0010 } else { 0b10_0010 }, 0),
            // Of which nobody knows an update.
            device("camera", "Camera", 0b10, 0),
        ]
    }

    fn get_upgrades(&self, device: &str) -> Result<Vec<Dict>, Refusal> {
        assert_ne!(device, "camera", "nobody has one for it");
        let daemon = self.0.lock().unwrap();
        if device == "dock" && !daemon.is_dock_old {
            return Err(Refusal::NothingToDo("no upgrades".into()));
        }
        let release = |version: &'static str| {
            HashMap::from([
                ("Version", version.into()),
                ("Description", "<p>It is better.</p>".into()),
                ("Size", (CABINET.len() as u64).into()),
                ("Checksum", format!("{},{}", "0".repeat(40), daemon.checksum).into()),
                ("Locations", vec![daemon.uri.clone()].into()),
            ])
        };
        Ok(vec![release(daemon.version), release("1.3.0")])
    }

    async fn install(
        &self,
        device: String,
        file: OwnedFd,
        options: HashMap<String, zbus::zvariant::OwnedValue>,
        #[zbus(connection)] bus: &Connection,
    ) -> Result<(), Refusal> {
        if let Some(refuses) = self.0.lock().unwrap().refuses {
            return Err(refuses("in the words of fwupd".into()));
        }
        let to = SignalEmitter::new(bus, "/").unwrap();
        for change in [[("Status", 5_u32)].as_slice(), &[("Percentage", 40)], &[("Percentage", 100)], &[("Status", 6)]]
        {
            let new: HashMap<_, _> = change.iter().map(|(name, value)| (*name, Value::from(*value))).collect();
            let body = ("org.freedesktop.fwupd", new, Vec::<String>::new());
            to.emit("org.freedesktop.DBus.Properties", "PropertiesChanged", &body).await?;
        }
        let mut data = Vec::new();
        File::from(std::os::fd::OwnedFd::from(file)).read_to_end(&mut data).unwrap();
        let reason = options["reason"].try_clone().unwrap().try_into().unwrap();
        let mut daemon = self.0.lock().unwrap();
        daemon.waits |= device == "system";
        daemon.installed.push((device, data, reason));
        Ok(())
    }
}

struct Machine {
    bus: Bus,
    fwupd: Arc<Mutex<Daemon>>,
    places: Places,
    _serves: Connection,
}

impl Machine {
    async fn start() -> Self {
        let bus = Bus::start();
        let folder = bus.folder.path().to_owned();
        fs::write(folder.join("new.cab"), CABINET).unwrap();
        let checksum = Sha256::digest(CABINET).iter().map(|byte| format!("{byte:02x}")).collect();
        let uri = format!("file://{}", folder.join("new.cab").display());
        let fwupd = Arc::new(Mutex::new(Daemon { uri, checksum, version: "1.4.0", ..Daemon::default() }));
        let serves = bus.connect().await;
        serves.object_server().at("/", Fwupd(fwupd.clone())).await.unwrap();
        serves.request_name("org.freedesktop.fwupd").await.unwrap();
        let places = Places {
            root: folder.join("root"),
            state: Some(folder.join("state/updates.json")),
            fetches: fetches(&folder, 0),
        };
        Self { bus, fwupd, places, _serves: serves }
    }

    async fn updates(&self, store: Store) -> Updates {
        Updates::new(store, self.bus.connect().await, self.places.clone())
    }

    fn fetched(&self) -> usize {
        fs::read_to_string(self.bus.folder.path().join("fetched")).unwrap_or_default().lines().count()
    }
}

/// An `fwupdmgr` that ends like this.
fn fetches(folder: &Path, code: i32) -> PathBuf {
    let file = folder.join(format!("fwupdmgr-{code}"));
    let text =
        format!("#!/bin/sh\necho \"$*\" >>{}/fetched\necho 'the server is gone' >&2\nexit {code}\n", folder.display());
    fs::write(&file, text).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    file
}

fn quick() -> Store {
    fake::store(fake::Behaviour { step: Duration::from_millis(1), fails: false })
}

/// The store of a machine with neither pacman nor flatpak.
fn no_store(folder: &Path) -> Store {
    let environment = Environment {
        root: folder.join("root"),
        home: folder.join("home"),
        data: folder.join("home/data"),
        cache: folder.join("home/cache"),
        path: folder.join("no-programs").into(),
        spec: None,
        ..Environment::of_process()
    };
    Store::of(environment, Preferences::default())
}

fn firmware(found: &Found) -> &[Firmware] {
    found.firmware.as_deref().unwrap()
}

#[test]
fn everything_that_is_new_is_in_one_list() {
    block_on(async {
        let machine = Machine::start().await;
        let updates = machine.updates(quick()).await;
        let found = updates.look().await;
        let names: Vec<_> = found.software.as_ref().unwrap().iter().map(|it| it.offer.reference.as_str()).collect();
        assert!(names.contains(&"linux") && names.contains(&"firefox"), "{names:?}");
        let [system] = firmware(&found) else { panic!("{found:?}") };
        assert_eq!(
            (&*system.name, &*system.vendor, &*system.from, &*system.to),
            ("System Firmware", "Someone", "1.2.3", "1.4.0")
        );
        assert_eq!((system.size, system.needs_power), (CABINET.len() as u64, true));
        assert_eq!((found.count(), found.checked, found.restart), (2, None, false));
        assert_eq!(machine.fetched(), 0, "to look is not to fetch");

        updates.update_software().await.unwrap().finish().await.unwrap();
        assert_eq!(updates.look().await.software, Some(Vec::new()));
        assert!(updates.update_software().await.is_none(), "there is nothing left to install");
    });
}

/// A machine whose spec does not know of one app, and what it was asked to update.
#[derive(Clone, Default)]
struct Spec {
    updated: Arc<Mutex<Vec<String>>>,
    fails: Arc<Mutex<Option<StoreError>>>,
}

fn package() -> OfferId {
    OfferId { source: SourceId::Distro, reference: "linux".into() }
}

fn flatpak(name: &str) -> OfferId {
    OfferId { source: SourceId::Flatpak("flathub".into()), reference: format!("app/{name}/x86_64/stable") }
}

impl Source for Spec {
    fn info(&self) -> Vec<SourceInfo> {
        vec![SourceInfo { id: SourceId::Distro, name: "Arch Linux".into() }]
    }

    fn list(&self) -> Result<Vec<dwerg_store::Listing>, StoreError> {
        Ok(Vec::new())
    }

    fn installed(&self) -> Result<Vec<OnMachine>, StoreError> {
        let on = |id: OfferId| OnMachine {
            name: id.name().into(),
            id,
            installed: Installed {
                version: Some("1".into()),
                reach: Reach::Machine,
                update: true,
                ..Installed::default()
            },
            newer: Some("2".into()),
            summary: String::new(),
            kind: Kind::Package,
        };
        Ok(vec![on(package()), on(flatpak("org.example.Mine")), on(flatpak("org.example.Listed"))])
    }

    fn refresh(&self) -> Result<(), StoreError> {
        self.fails.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

impl Engine for Spec {
    fn update_refusals(&self, offers: &[OfferId]) -> Vec<(OfferId, StoreError)> {
        let mine = offers.iter().filter(|offer| offer.name() == "org.example.Mine");
        mine.map(|offer| (offer.clone(), StoreError::Spec("it is not in the spec".into()))).collect()
    }

    fn install(&self, _: &Job, _: &Offer) -> Result<(), StoreError> {
        unreachable!()
    }

    fn remove(&self, _: &Job, _: &Offer) -> Result<(), StoreError> {
        unreachable!()
    }

    fn update(&self, _: &Job, offers: &[Offer]) -> Result<(), StoreError> {
        self.updated.lock().unwrap().extend(offers.iter().map(|offer| offer.id.name().to_owned()));
        Ok(())
    }
}

#[test]
fn what_the_spec_does_not_update_is_left_out_and_says_why() {
    block_on(async {
        let machine = Machine::start().await;
        let user = User::start(machine.bus.connect().await).await;
        let spec = Spec::default();
        let updates = machine.updates(Store::with(vec![Box::new(spec.clone())], None, Box::new(spec.clone()))).await;
        let found = updates.look().await;
        assert_eq!(found.software.as_ref().unwrap().len(), 3, "it is there to be seen");
        assert_eq!(found.refused, [(flatpak("org.example.Mine"), StoreError::Spec("it is not in the spec".into()))]);
        assert_eq!(found.count(), 3, "the system, the other app and the firmware");

        updates.check_when_due(UpdateCheck::Daily, &machine.bus.connect().await).await.unwrap();
        let said = user.shown().await.body;
        assert_eq!(said, "A system update, 1 app update and new firmware for System Firmware.");

        updates.update_software().await.unwrap().finish().await.unwrap();
        let mut updated = spec.updated.lock().unwrap().clone();
        updated.sort();
        assert_eq!(updated, ["linux", "org.example.Listed"]);
    });
}

#[test]
fn lists_that_are_too_old_and_no_network_are_told_apart() {
    block_on(async {
        let machine = Machine::start().await;
        let spec = Spec::default();
        let updates = machine.updates(Store::with(vec![Box::new(spec.clone())], None, Box::new(spec.clone()))).await;
        for (error, is_offline) in [(StoreError::Stale, false), (StoreError::Offline("no route".into()), true)] {
            *spec.fails.lock().unwrap() = Some(error.clone());
            let found = updates.check().await;
            assert_eq!((found.offline, found.failed), (is_offline, vec![("Arch Linux".to_owned(), error)]));
            assert_eq!(found.software.unwrap().len(), 3, "what was known is still there");
        }
    });
}

#[test]
fn a_machine_without_the_tools_says_so() {
    block_on(async {
        let bus = Bus::start();
        let folder = bus.folder.path();
        let places = Places { root: folder.join("root"), state: None, fetches: fetches(folder, 0) };
        let updates = Updates::new(no_store(folder), bus.connect().await, places);
        let found = updates.check().await;
        assert_eq!((&found.software, &found.firmware, found.count()), (&None, &None, 0));
        assert_eq!((found.failed.len(), found.offline), (0, false));
        assert!(!folder.join("fetched").exists(), "nobody has fwupd fetch where there is none");
    });
}

#[test]
fn firmware_is_fetched_and_written_step_by_step() {
    block_on(async {
        let machine = Machine::start().await;
        let updates = machine.updates(quick()).await;
        let found = updates.look().await;
        let mut steps = Vec::new();
        let restart = updates.install_firmware(&firmware(&found)[0], |step| steps.push(step)).await.unwrap();
        assert!(restart, "the machine writes it when it starts");
        let installed = machine.fwupd.lock().unwrap().installed.clone();
        assert_eq!(installed, [("system".into(), CABINET.to_vec(), "user-action".into())]);
        assert_eq!(steps[0], Step { phase: Phase::Downloading, done: None });
        for step in
            [(Phase::Writing, None), (Phase::Writing, Some(0.4)), (Phase::Writing, Some(1.)), (Phase::Verifying, None)]
        {
            assert!(steps.contains(&Step { phase: step.0, done: step.1 }), "{step:?} is not in {steps:?}");
        }
        let found = updates.look().await;
        assert_eq!((firmware(&found).len(), found.restart), (0, true));
    });
}

#[test]
fn a_part_whose_updates_need_a_start_does_not_wait_for_one_before() {
    block_on(async {
        let machine = Machine::start().await;
        machine.fwupd.lock().unwrap().is_dock_old = true;
        let updates = machine.updates(quick()).await;
        let found = updates.look().await;
        let names: Vec<_> = firmware(&found).iter().map(|it| &*it.name).collect();
        assert_eq!((names, found.restart), (vec!["Dock", "System Firmware"], false));
        assert!(updates.install_firmware(&firmware(&found)[0], |_| {}).await.unwrap(), "now it does");
    });
}

#[test]
fn firmware_that_can_not_be_written_says_why() {
    block_on(async {
        let machine = Machine::start().await;
        let updates = machine.updates(quick()).await;
        let what = firmware(&updates.look().await)[0].clone();
        let cases: [(Refuses, Error); 2] =
            [(Refusal::AcPowerRequired, Error::Power), (Refusal::AuthFailed, Error::Refused)];
        for (refusal, error) in cases {
            machine.fwupd.lock().unwrap().refuses = Some(refusal);
            assert_eq!(updates.install_firmware(&what, |_| {}).await, Err(error));
        }
        machine.fwupd.lock().unwrap().refuses = None;
        fs::write(machine.bus.folder.path().join("new.cab"), "something else").unwrap();
        assert_eq!(updates.install_firmware(&what, |_| {}).await, Err(Error::Invalid));
        fs::remove_file(machine.bus.folder.path().join("new.cab")).unwrap();
        assert!(matches!(updates.install_firmware(&what, |_| {}).await, Err(Error::Storage(_))));
        // Nobody listens there.
        machine.fwupd.lock().unwrap().uri = "https://127.0.0.1:1/new.cab".into();
        let what = firmware(&updates.look().await)[0].clone();
        assert!(matches!(updates.install_firmware(&what, |_| {}).await, Err(Error::Offline(_))));
        assert!(machine.fwupd.lock().unwrap().installed.is_empty(), "another file than the vendor's is not written");
    });
}

#[test]
fn the_user_hears_once_of_what_is_new() {
    block_on(async {
        let mut machine = Machine::start().await;
        let user = User::start(machine.bus.connect().await).await;
        let to = machine.bus.connect().await;
        let updates = machine.updates(quick()).await;
        assert!(updates.check_when_due(UpdateCheck::Never, &to).await.is_none());
        assert_eq!(machine.fetched(), 0);

        let found = updates.check_when_due(UpdateCheck::Daily, &to).await.unwrap();
        assert!(found.checked.is_some() && !found.offline, "{found:?}");
        let shown = user.shown().await;
        assert_eq!(shown.title, "Updates Are Available");
        assert_eq!(shown.body, "A system update and new firmware for System Firmware.");
        assert_eq!(shown.app.as_deref(), Some("org.dwerg.Store"));

        assert!(updates.check_when_due(UpdateCheck::Daily, &to).await.is_none(), "it has just looked");
        let since = |hours: i64| {
            let file = machine.places.state.clone().unwrap();
            let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            state["checked"] = (found.checked.unwrap() - hours * 3600).into();
            fs::write(file, state.to_string()).unwrap();
        };
        since(24);
        assert!(updates.check_when_due(UpdateCheck::Weekly, &to).await.is_none());
        assert!(updates.check_when_due(UpdateCheck::Daily, &to).await.is_some());
        assert!(user.is_quiet(), "the same ones are no news");

        machine.fwupd.lock().unwrap().version = "1.5.0";
        since(7 * 24);
        assert!(updates.check_when_due(UpdateCheck::Weekly, &to).await.is_some());
        assert_eq!(user.shown().await.title, "Updates Are Available");
        assert_eq!(machine.fetched(), 3);

        // Without a network nothing was looked at, so it is due again.
        machine.places.fetches = fetches(machine.bus.folder.path(), 1);
        let updates = machine.updates(no_store(machine.bus.folder.path())).await;
        since(24);
        let found = updates.check_when_due(UpdateCheck::Daily, &to).await.unwrap();
        let gone = StoreError::Failed { program: "fwupd".into(), said: "the server is gone".into() };
        assert_eq!((found.offline, found.failed), (true, vec![("fwupd".to_owned(), gone)]));
        assert!(updates.check_when_due(UpdateCheck::Daily, &to).await.is_some());
        assert!(user.is_quiet());
    });
}

#[test]
fn a_new_kernel_or_systemd_needs_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let write = |file: &str, text: &str| {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    assert!(!is_restart_needed(root), "nothing is known of an empty machine");
    write("proc/sys/kernel/osrelease", "7.0.1-arch1-1\n");
    write("proc/stat", "cpu 1 2 3\nbtime 1767000000\nprocesses 5\n");
    write("usr/lib/modules/7.0.1-arch1-1/vmlinuz", "");
    write("var/lib/pacman/local/systemd-261-1/desc", "%NAME%\nsystemd\n\n%INSTALLDATE%\n1766000000\n");
    write("var/lib/pacman/local/systemd-libs-261-1/desc", "%NAME%\nsystemd-libs\n\n%INSTALLDATE%\n1768000000\n");
    assert!(!is_restart_needed(root));
    write("var/lib/pacman/local/systemd-261-1/desc", "%NAME%\nsystemd\n\n%INSTALLDATE%\n1767000001\n");
    assert!(is_restart_needed(root), "systemd is newer than the start");
    write("var/lib/pacman/local/systemd-261-1/desc", "%NAME%\nsystemd\n\n%INSTALLDATE%\n1766000000\n");
    fs::rename(root.join("usr/lib/modules/7.0.1-arch1-1"), root.join("usr/lib/modules/7.0.2-arch1-1")).unwrap();
    assert!(is_restart_needed(root), "the kernel that runs is gone");
}

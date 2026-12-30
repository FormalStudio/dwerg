//! A UDisks of a test's own, with a disk in the machine, a stick with two parts, one with a password and one with a system.
#![allow(dead_code, reason = "no test needs all of it")]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_io::block_on;
use zbus::{
    Connection,
    connection::Builder,
    fdo, interface,
    zvariant::{ObjectPath, OwnedObjectPath, Value},
};

const ROOT: &str = "/org/freedesktop/UDisks2";

type Options<'a> = HashMap<String, Value<'a>>;
type Heard = Arc<Mutex<Vec<String>>>;

fn path(name: &str) -> OwnedObjectPath {
    ObjectPath::try_from(format!("{ROOT}/{name}")).unwrap().into()
}

struct Drive {
    name: &'static str,
    bus: &'static str,
    ejectable: bool,
    heard: Heard,
}

#[interface(name = "org.freedesktop.UDisks2.Drive")]
impl Drive {
    #[zbus(property)]
    fn vendor(&self) -> &str {
        "Acme"
    }

    #[zbus(property)]
    fn model(&self) -> &str {
        self.name
    }

    #[zbus(property)]
    fn connection_bus(&self) -> &str {
        self.bus
    }

    #[zbus(property)]
    fn removable(&self) -> bool {
        self.bus == "usb"
    }

    #[zbus(property)]
    fn ejectable(&self) -> bool {
        self.ejectable
    }

    #[zbus(property)]
    fn can_power_off(&self) -> bool {
        self.bus == "usb"
    }

    fn eject(&self, _options: Options<'_>) {
        self.heard.lock().unwrap().push(format!("eject {}", self.name));
    }

    fn power_off(&self, _options: Options<'_>) {
        self.heard.lock().unwrap().push(format!("off {}", self.name));
    }
}

struct Block {
    drive: OwnedObjectPath,
    behind: OwnedObjectPath,
    label: &'static str,
    system: bool,
}

#[interface(name = "org.freedesktop.UDisks2.Block")]
impl Block {
    #[zbus(property)]
    fn drive(&self) -> OwnedObjectPath {
        self.drive.clone()
    }

    #[zbus(property)]
    fn crypto_backing_device(&self) -> OwnedObjectPath {
        self.behind.clone()
    }

    #[zbus(property)]
    fn id_label(&self) -> &str {
        self.label
    }

    #[zbus(property)]
    fn hint_system(&self) -> bool {
        self.system
    }
}

struct Encrypted(Heard);

#[interface(name = "org.freedesktop.UDisks2.Encrypted")]
impl Encrypted {
    fn lock(&self, _options: Options<'_>) {
        self.0.lock().unwrap().push("lock".into());
    }
}

struct Filesystem {
    at: Vec<String>,
    is_busy: Arc<Mutex<bool>>,
    heard: Heard,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.UDisks2.Error")]
enum Failed {
    DeviceBusy(String),
}

#[interface(name = "org.freedesktop.UDisks2.Filesystem")]
impl Filesystem {
    #[zbus(property)]
    fn mount_points(&self) -> Vec<Vec<u8>> {
        self.at.iter().map(|at| [at.as_bytes(), &[0]].concat()).collect()
    }

    async fn unmount(
        &mut self,
        _options: Options<'_>,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
    ) -> Result<(), Failed> {
        if *self.is_busy.lock().unwrap() {
            return Err(Failed::DeviceBusy("target is busy".into()));
        }
        self.heard.lock().unwrap().push(format!("unmount {}", self.at.remove(0)));
        self.mount_points_changed(&emitter).await.ok();
        Ok(())
    }

    async fn mount(
        &mut self,
        _options: Options<'_>,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
    ) -> String {
        self.heard.lock().unwrap().push("mount".into());
        self.at.push("/run/media/me/New".into());
        self.mount_points_changed(&emitter).await.ok();
        "/run/media/me/New".into()
    }
}

/// It ends with this.
pub struct Disks {
    bus: Connection,
    heard: Heard,
    is_busy: Arc<Mutex<bool>>,
}

impl Disks {
    pub fn start(address: &str) -> Self {
        let (heard, is_busy) = (Heard::default(), Arc::default());
        let bus = block_on(async {
            let builder = Builder::address(address).unwrap().serve_at(ROOT, fdo::ObjectManager).unwrap();
            builder.build().await.unwrap()
        });
        let disks = Self { bus, heard, is_busy };
        disks.drive("inside", "", false);
        disks.volume("root", "inside", "", &["/"], None);
        block_on(disks.bus.request_name("org.freedesktop.UDisks2")).unwrap();
        disks
    }

    /// A stick with two parts.
    pub fn stick(&self) {
        self.drive("Stick", "usb", true);
        self.volume("sda2", "Stick", "Work", &["/run/media/me/Work"], None);
        self.volume("sda1", "Stick", "", &["/run/media/me/6F1C-22"], None);
    }

    /// One whose only part was opened with a password.
    pub fn safe(&self) {
        self.drive("Safe", "usb", false);
        self.add("sdb1", Block { drive: path("Safe"), behind: none(), label: "", system: false });
        self.add("sdb1", Encrypted(self.heard.clone()));
        self.volume("dm0", "", "Secrets", &["/run/media/me/Secrets"], Some("sdb1"));
    }

    /// One that a system was started from, of which UDisks does not say so.
    pub fn system(&self) {
        self.drive("System", "usb", false);
        self.volume("sdc1", "System", "", &["/boot"], None);
        self.volume("sdc2", "System", "", &["/", "/home"], None);
        self.volume("sdc3", "System", "Data", &["/run/media/me/Data"], None);
    }

    /// One whose only part is in the system's folders as well.
    pub fn twice(&self) {
        self.drive("Twice", "usb", false);
        self.volume("sdd1", "Twice", "Site", &["/run/media/me/Site", "/srv"], None);
    }

    /// One that nobody has mounted yet.
    pub fn new_one(&self) {
        self.drive("New", "usb", false);
        self.volume("sde1", "New", "New", &[], None);
    }

    /// Pulls it out.
    pub fn pull_out_the_new_one(&self) {
        let server = self.bus.object_server();
        block_on(server.remove::<Filesystem, _>(path("sde1"))).unwrap();
        block_on(server.remove::<Block, _>(path("sde1"))).unwrap();
        block_on(server.remove::<Drive, _>(path("New"))).unwrap();
    }

    fn drive(&self, name: &'static str, bus: &'static str, ejectable: bool) {
        self.add(name, Drive { name, bus, ejectable, heard: self.heard.clone() });
    }

    fn volume(&self, name: &str, drive: &str, label: &'static str, at: &[&str], behind: Option<&str>) {
        let drive = if drive.is_empty() { none() } else { path(drive) };
        let behind = behind.map_or_else(none, path);
        self.add(name, Block { drive, behind, label, system: name == "root" });
        let (is_busy, heard) = (self.is_busy.clone(), self.heard.clone());
        self.add(name, Filesystem { at: at.iter().map(|at| (*at).into()).collect(), is_busy, heard });
    }

    fn add(&self, name: &str, interface: impl zbus::object_server::Interface) {
        block_on(self.bus.object_server().at(path(name), interface)).unwrap();
    }

    /// Has an app use a file on each of them.
    pub fn keep_busy(&self, busy: bool) {
        *self.is_busy.lock().unwrap() = busy;
    }

    /// What it was told to do since the last time.
    pub fn heard(&self) -> Vec<String> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
}

fn none() -> OwnedObjectPath {
    ObjectPath::from_static_str_unchecked("/").into()
}

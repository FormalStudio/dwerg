//! A machine whose services are a table of properties on a bus of a test's own: UPower, the power profiles, NetworkManager,
//! BlueZ, logind and who keeps what apps ask of the session.
#![allow(dead_code, reason = "the tests of the services and those of the desktop each need a part of it")]
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use async_io::block_on;
use futures_lite::StreamExt;
use zbus::{
    Connection, Message, MessageStream,
    connection::Builder,
    message::Type,
    zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const LONG: Duration = Duration::from_secs(30);

const NAMES: [&str; 6] = [
    "org.freedesktop.UPower",
    "org.freedesktop.UPower.PowerProfiles",
    "org.freedesktop.NetworkManager",
    "org.bluez",
    "org.freedesktop.login1",
    "org.gnome.SessionManager",
];

const UPOWER: &str = "/org/freedesktop/UPower";
const BATTERY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const KEYS: &str = "/org/freedesktop/UPower/KbdBacklight";
const PROFILES: &str = "/org/freedesktop/UPower/PowerProfiles";
const NETWORK: &str = "/org/freedesktop/NetworkManager";
pub const WIFI: &str = "/org/freedesktop/NetworkManager/Devices/1";
pub const WIRED: &str = "/org/freedesktop/NetworkManager/Devices/2";
const ACTIVE: &str = "/org/freedesktop/NetworkManager/ActiveConnection";
pub const ADAPTER: &str = "/org/bluez/hci0";

const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const SAVED: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const ACTIVATED: &str = "org.freedesktop.NetworkManager.Connection.Active";
const MANAGER: &str = "org.freedesktop.NetworkManager";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub type Props = HashMap<String, OwnedValue>;
/// Of each object and each of its interfaces.
type Table = BTreeMap<String, BTreeMap<String, Props>>;
type Settings = HashMap<String, Props>;

/// What becomes of a network that is joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joins {
    /// It works at once.
    Works,
    /// It takes for ever.
    Hangs,
    /// It fails, with NetworkManager's number for why.
    Fails(u32),
}

/// NetworkManager's numbers for a wrong or missing password, and for something else.
pub const NO_SECRETS: u32 = 7;
pub const NO_ADDRESS: u32 = 5;

/// The id of an app that does not say who it is.
pub const SILENT: &str = "silent";

/// A program that holds something up: what, who, why and how.
type Hold = (String, String, String, String, u32, u32);

struct State {
    table: Table,
    settings: BTreeMap<String, Settings>,
    joins: Joins,
    /// How bright the keys are and can be.
    keys: Option<(i32, i32)>,
    /// Whether what is asked for is not done.
    is_deaf: bool,
    /// Whether it lets nobody change a property.
    refuses: bool,
    can: [&'static str; 3],
    holds: Vec<Hold>,
    /// The apps that ask for something of the session: their id, why, and the flags. Without a list nobody answers.
    busy: Option<Vec<(String, String, u32)>>,
    next: u32,
    asked: Sender<String>,
}

/// The machine, for as long as it is there.
pub struct Fake {
    daemon: Child,
    pub address: String,
    folder: tempfile::TempDir,
    bus: Connection,
    state: Arc<Mutex<State>>,
    asked: Receiver<String>,
    /// Both ends of the pipe that the switches of the radios are, so that it never ends.
    switches: File,
}

fn value<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
    value.into().try_to_owned().unwrap()
}

fn path(path: &str) -> OwnedObjectPath {
    path.try_into().unwrap()
}

fn props<const N: usize>(all: [(&str, OwnedValue); N]) -> Props {
    all.map(|(name, value)| (name.to_owned(), value)).into()
}

/// What an adapter says while it goes off.
pub fn turning_off() -> Props {
    props([("PowerState", value("on-disabling"))])
}

impl Fake {
    /// One with nothing that says anything of itself: no battery, no radio.
    pub fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("machine").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        let (tells, asked) = channel();
        let state = Arc::new(Mutex::new(State {
            table: Table::new(),
            settings: BTreeMap::new(),
            joins: Joins::Works,
            keys: None,
            is_deaf: false,
            refuses: false,
            can: ["yes"; 3],
            holds: Vec::new(),
            busy: Some(Vec::new()),
            next: 10,
            asked: tells,
        }));
        let pipe = folder.path().join("switches");
        rustix::fs::mkfifoat(rustix::fs::CWD, &pipe, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR).unwrap();
        let switches = File::options().read(true).write(true).open(&pipe).unwrap();
        let bus = block_on(Builder::address(&*address).unwrap().build()).unwrap();
        let mut calls = MessageStream::from(&bus);
        let (serves, of) = (bus.clone(), state.clone());
        std::thread::spawn(move || {
            block_on(async {
                while let Some(Ok(message)) = calls.next().await {
                    if message.message_type() == Type::MethodCall {
                        answer(&serves, &of, &message).await;
                    }
                }
            });
        });
        let machine = Self { daemon, address, folder, bus, state, asked, switches };
        machine.put(UPOWER, NAMES[0], props([("OnBattery", value(false))]));
        machine.put(NETWORK, MANAGER, props([("WirelessEnabled", value(true))]));
        machine.put(NETWORK, MANAGER, props([("ActiveConnections", value(Vec::<OwnedObjectPath>::new()))]));
        for name in NAMES {
            block_on(machine.bus.request_name(name)).unwrap();
        }
        machine
    }

    /// Where the kernel's switches of its radios are.
    pub fn switches(&self) -> PathBuf {
        self.folder.path().join("switches")
    }

    /// Changes something about it, and tells of that.
    pub fn put(&self, path: &str, interface: &str, new: Props) {
        block_on(put(&self.bus, &self.state, path, interface, new));
    }

    /// Has a battery that is this full. The numbers are UPower's for what it does: 1 it is charged, 2 it is used, 4 it is
    /// full.
    pub fn battery(&self, percent: f64, state: u32, minutes: i64) {
        self.put(UPOWER, NAMES[0], props([("OnBattery", value(state == 2))]));
        let time = |of| value(if state == of { minutes * 60 } else { 0 });
        let new = [
            ("Type", value(2_u32)),
            ("State", value(state)),
            ("Percentage", value(percent)),
            ("PowerSupply", value(true)),
            ("IsPresent", value(true)),
            ("TimeToEmpty", time(2)),
            ("TimeToFull", time(1)),
        ];
        self.put(BATTERY, "org.freedesktop.UPower.Device", props(new));
    }

    /// Has a light behind its keys, that is this bright of so many steps.
    pub fn keys(&self, now: i32, most: i32) {
        self.state.lock().unwrap().keys = Some((now, most));
        block_on(tell(&self.bus, KEYS, "org.freedesktop.UPower.KbdBacklight", "BrightnessChanged", &(now,)));
    }

    /// Can run by these profiles, the first of which is in use.
    pub fn profiles(&self, active: &str, all: &[&str]) {
        let all: Vec<_> = all.iter().map(|name| HashMap::from([("Profile", Value::from(*name))])).collect();
        self.put(PROFILES, NAMES[1], props([("ActiveProfile", value(active)), ("Profiles", value(all))]));
    }

    /// Has a wireless device.
    pub fn wifi(&self) {
        let none = || value(path("/").into_inner());
        let device = props([
            ("DeviceType", value(2_u32)),
            ("State", value(30_u32)),
            ("Interface", value("wlan0")),
            ("ActiveConnection", none()),
        ]);
        self.put(WIFI, WIRELESS, props([("ActiveAccessPoint", none())]));
        self.put(WIFI, DEVICE, device);
    }

    /// Has a wired one, in this state of NetworkManager's: 100 is connected, 30 is not and 20 has no cable.
    pub fn wired(&self, state: u32) {
        let new = [
            ("DeviceType", value(1_u32)),
            ("State", value(state)),
            ("Interface", value("eth0")),
            ("ActiveConnection", value(path("/").into_inner())),
        ];
        self.put(WIRED, DEVICE, props(new));
    }

    /// A wireless network is in reach. `security` is 0 for none, 0x100 for a password and 0x200 for a name with it. Gives
    /// the path of its access point.
    pub fn network(&self, name: &str, strength: u8, security: u32, is_known: bool) -> String {
        let number = self.number();
        let new = [("Ssid", value(name.as_bytes())), ("Strength", value(strength)), ("RsnFlags", value(security))];
        if is_known {
            self.save(name, "802-11-wireless", Some(name));
        }
        let path = format!("{NETWORK}/AccessPoint/{number}");
        self.put(&path, POINT, props(new));
        path
    }

    /// The access point at this path wants something else to join it.
    pub fn secure(&self, path: &str, security: u32) {
        self.put(path, POINT, props([("RsnFlags", value(security))]));
    }

    /// The user has set a private network up.
    pub fn tunnel(&self, name: &str) {
        self.save(name, "vpn", None);
    }

    fn save(&self, name: &str, kind: &str, network: Option<&str>) {
        let path = format!("{NETWORK}/Settings/{}", self.number());
        let connection = props([("id", value(name)), ("type", value(kind))]);
        let mut all = Settings::from([("connection".into(), connection)]);
        if let Some(name) = network {
            all.insert("802-11-wireless".into(), props([("ssid", value(name.as_bytes()))]));
        }
        self.state.lock().unwrap().settings.insert(path.clone(), all);
        self.put(&path, SAVED, props([("Unsaved", value(false))]));
    }

    fn number(&self) -> u32 {
        let mut state = self.state.lock().unwrap();
        state.next += 1;
        state.next
    }

    /// What becomes of the networks that are joined from now on.
    pub fn joins(&self, joins: Joins) {
        self.state.lock().unwrap().joins = joins;
    }

    /// Does nothing of what it is asked for from now on.
    pub fn go_deaf(&self) {
        self.state.lock().unwrap().is_deaf = true;
    }

    /// Lets nobody change a property from now on.
    pub fn refuse(&self) {
        self.state.lock().unwrap().refuses = true;
    }

    /// Has Bluetooth.
    pub fn bluetooth(&self, is_on: bool) {
        let state = if is_on { "on" } else { "off" };
        let new = [
            ("Address", value("00:11:22:33:44:55")),
            ("Alias", value("laptop")),
            ("Powered", value(is_on)),
            ("PowerState", value(state)),
        ];
        self.put(ADAPTER, "org.bluez.Adapter1", props(new));
    }

    /// The device of this number is paired, and maybe connected and with a battery that it tells of.
    pub fn device(&self, number: u8, name: &str, icon: &str, is_connected: bool, battery: Option<u8>) {
        let path_ = format!("{ADAPTER}/dev_AA_BB_CC_DD_EE_{number:02X}");
        if let Some(percent) = battery {
            self.put(&path_, "org.bluez.Battery1", props([("Percentage", value(percent))]));
        }
        let new = [
            ("Address", value(format!("AA:BB:CC:DD:EE:{number:02X}"))),
            ("Name", value(name)),
            ("Alias", value(name)),
            ("Icon", value(icon)),
            ("Paired", value(true)),
            ("Connected", value(is_connected)),
            ("Adapter", value(path(ADAPTER).into_inner())),
        ];
        self.put(&path_, "org.bluez.Device1", props(new));
    }

    /// The kernel says something about a radio: 1 is Wi-Fi and 2 Bluetooth.
    pub fn radio(&self, number: u8, kind: u8, is_off: bool, is_held_off: bool) {
        // Every switch is new to who has just begun to look, and a new one of a known number is that one.
        let event = [number, 0, 0, 0, kind, 0, is_off.into(), is_held_off.into()];
        (&self.switches).write_all(&event).unwrap();
    }

    /// What logind says to sleep, to start again and to be turned off, and who holds something up.
    pub fn ends(&self, can: [&'static str; 3], holds: &[[&str; 4]]) {
        let mut state = self.state.lock().unwrap();
        state.can = can;
        let hold = |[what, who, why, mode]: &[&str; 4]| {
            ((*what).into(), (*who).into(), (*why).into(), (*mode).into(), 1000, 1)
        };
        state.holds = holds.iter().map(hold).collect();
    }

    /// Which apps ask for something of the session, with why and GNOME's flags. With `None` nobody answers who asks.
    pub fn busy(&self, apps: Option<&[(&str, &str, u32)]>) {
        let own = |(id, why, flags): &(&str, &str, u32)| ((*id).into(), (*why).into(), *flags);
        self.state.lock().unwrap().busy = apps.map(|apps| apps.iter().map(own).collect());
    }

    /// What it is asked for next.
    pub fn next(&self) -> String {
        self.asked.recv_timeout(LONG).unwrap()
    }

    /// What it was asked for and nobody has looked at.
    pub fn asked(&self) -> Vec<String> {
        self.asked.try_iter().collect()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

async fn put(bus: &Connection, state: &Mutex<State>, path: &str, interface: &str, new: Props) {
    let copy =
        |props: &Props| props.iter().map(|(name, it)| (name.clone(), it.try_clone().unwrap())).collect::<Props>();
    let is_new = {
        let mut state = state.lock().unwrap();
        let object = state.table.entry(path.to_owned()).or_default();
        let is_new = !object.contains_key(interface);
        object.entry(interface.to_owned()).or_default().extend(copy(&new));
        is_new
    };
    let gone = Vec::<String>::new();
    if is_new && path.starts_with("/org/bluez") {
        let body = (path.try_into().map(|path: ObjectPath| path).unwrap(), HashMap::from([(interface, new)]));
        return tell(bus, "/", "org.freedesktop.DBus.ObjectManager", "InterfacesAdded", &body).await;
    }
    tell(bus, path, PROPERTIES, "PropertiesChanged", &(interface, new, gone)).await;
}

async fn tell<B: serde::Serialize + DynamicType>(
    bus: &Connection,
    path: &str,
    interface: &str,
    member: &str,
    body: &B,
) {
    bus.emit_signal(None::<&str>, path, interface, member, body).await.unwrap();
}

/// Answers a call as the service of that name would.
async fn answer(bus: &Connection, state: &Mutex<State>, message: &Message) {
    let header = message.header();
    let (at, member) = (header.path().unwrap().to_string(), header.member().unwrap().to_string());
    let interface = header.interface().map(ToString::to_string).unwrap_or_default();
    let body = message.body();
    let ask = |what: String| state.lock().unwrap().asked.send(what).unwrap_or_default();
    let (is_deaf, keys) = {
        let state = state.lock().unwrap();
        (state.is_deaf, state.keys)
    };
    macro_rules! reply {
        ($body:expr) => {
            bus.reply(&header, $body).await.unwrap()
        };
    }
    let copy =
        |props: &Props| props.iter().map(|(name, it)| (name.clone(), it.try_clone().unwrap())).collect::<Props>();
    let under = |interface: &str| -> Vec<OwnedObjectPath> {
        let state = state.lock().unwrap();
        let there = state.table.iter().filter(|(_, object)| object.contains_key(interface));
        there.map(|(at, _)| path(at)).collect()
    };
    match (&*interface, &*member) {
        (PROPERTIES, "GetAll") => {
            let of: String = body.deserialize().unwrap();
            let all = state.lock().unwrap().table.get(&at).and_then(|object| object.get(&of)).map(copy);
            match all {
                Some(all) => reply!(&all),
                None => unknown(bus, message).await,
            }
        }
        (PROPERTIES, "Get") => {
            let (of, name): (String, String) = body.deserialize().unwrap();
            let one = {
                let state = state.lock().unwrap();
                state.table.get(&at).and_then(|object| object.get(&of)?.get(&name)).map(|it| it.try_clone().unwrap())
            };
            match one {
                Some(one) => reply!(&Value::from(one)),
                None => unknown(bus, message).await,
            }
        }
        (PROPERTIES, "Set") => {
            let (of, name, to): (String, String, OwnedValue) = body.deserialize().unwrap();
            let said = match &*to {
                Value::Bool(on) => on.to_string(),
                Value::Str(text) => text.to_string(),
                other => format!("{other:?}"),
            };
            ask(format!("{name} {said}"));
            if state.lock().unwrap().refuses {
                let error = "org.freedesktop.DBus.Error.AccessDenied";
                return bus.reply_error(&header, error, &"not allowed").await.unwrap();
            }
            reply!(&());
            if !is_deaf {
                if name == "Powered" {
                    let state_ = if said == "true" { "on" } else { "off" };
                    put(bus, state, &at, &of, props([("PowerState", value(state_))])).await;
                }
                put(bus, state, &at, &of, HashMap::from([(name, to)])).await;
            }
        }
        ("org.freedesktop.DBus.ObjectManager", "GetManagedObjects") => {
            let all: HashMap<OwnedObjectPath, HashMap<String, Props>> = {
                let state = state.lock().unwrap();
                let there = state.table.iter().filter(|(at, _)| at.starts_with("/org/bluez"));
                let object = |of: &BTreeMap<String, Props>| {
                    of.iter().map(|(interface, props)| (interface.clone(), copy(props))).collect::<HashMap<_, _>>()
                };
                there.map(|(at, of)| (path(at), object(of))).collect()
            };
            reply!(&all);
        }
        (_, "GetMaxBrightness" | "GetBrightness") => match keys {
            Some((now, most)) => reply!(&if member == "GetBrightness" { now } else { most }),
            None => unknown(bus, message).await,
        },
        ("org.freedesktop.UPower.KbdBacklight", "SetBrightness") => {
            let (to,): (i32,) = body.deserialize().unwrap();
            ask(format!("keys {to}"));
            reply!(&());
            if !is_deaf {
                state.lock().unwrap().keys = keys.map(|(_, most)| (to, most));
                tell(bus, &at, &interface, "BrightnessChanged", &(to,)).await;
            }
        }
        (_, "EnumerateDevices") => reply!(&under("org.freedesktop.UPower.Device")),
        (_, "GetDisplayDevice") => reply!(&path(BATTERY)),
        (_, "GetDevices") => reply!(&under(DEVICE)),
        (_, "GetAllAccessPoints") => reply!(&under(POINT)),
        (_, "ListConnections") => reply!(&under(SAVED)),
        (_, "GetSettings") => {
            let all: Option<Settings> = {
                let state = state.lock().unwrap();
                state.settings.get(&at).map(|all| all.iter().map(|(name, of)| (name.clone(), copy(of))).collect())
            };
            match all {
                Some(all) => reply!(&all),
                None => unknown(bus, message).await,
            }
        }
        (_, "Update") => reply!(&()),
        (_, "Delete") => {
            state.lock().unwrap().settings.remove(&at);
            state.lock().unwrap().table.remove(&at);
            reply!(&());
        }
        (_, "RequestScan") => {
            ask("scan".into());
            reply!(&());
        }
        (MANAGER, "ActivateConnection") => {
            let (of, device, _): (OwnedObjectPath, OwnedObjectPath, OwnedObjectPath) = body.deserialize().unwrap();
            let name = name_of(state, of.as_str());
            ask(format!("join {}", name.as_deref().unwrap_or(device.as_str())));
            let active = begin(bus, state, of.as_str(), device.as_str()).await;
            reply!(&path(&active));
            if !is_deaf {
                go_on(bus, state, &active, device.as_str()).await;
            }
        }
        (MANAGER, "AddAndActivateConnection") => {
            let (new, device, _): (Settings, OwnedObjectPath, OwnedObjectPath) = body.deserialize().unwrap();
            let secret = new.get("802-11-wireless-security").and_then(|of| of.get("psk"));
            let secret = secret.and_then(|it| <&str>::try_from(it).ok()).unwrap_or_default().to_owned();
            let ssid = Vec::<u8>::try_from(new["802-11-wireless"]["ssid"].try_clone().unwrap()).unwrap();
            let name = String::from_utf8(ssid).unwrap();
            ask(format!("join {name} {secret}").trim_end().to_owned());
            let of = {
                let mut state = state.lock().unwrap();
                state.next += 1;
                let of = format!("{NETWORK}/Settings/{}", state.next);
                state.settings.insert(of.clone(), new);
                of
            };
            put(bus, state, &of, SAVED, props([("Unsaved", value(false))])).await;
            let active = begin(bus, state, &of, device.as_str()).await;
            reply!(&(path(&of), path(&active)));
            if !is_deaf {
                go_on(bus, state, &active, device.as_str()).await;
            }
        }
        (MANAGER, "DeactivateConnection") => {
            let active: OwnedObjectPath = body.deserialize().unwrap();
            let of = {
                let state = state.lock().unwrap();
                let of = &state.table[active.as_str()][ACTIVATED]["Connection"];
                <&ObjectPath>::try_from(of).unwrap().to_string()
            };
            ask(format!("leave {}", name_of(state, &of).unwrap_or_default()));
            reply!(&());
            if !is_deaf {
                end(bus, state, active.as_str()).await;
            }
        }
        ("org.bluez.Device1", "Connect" | "Disconnect") => {
            let name = {
                let state = state.lock().unwrap();
                <&str>::try_from(&state.table[&at][&*interface]["Alias"]).unwrap().to_owned()
            };
            let on = member == "Connect";
            ask(format!("{} {name}", member.to_lowercase()));
            if !is_deaf {
                put(bus, state, &at, &interface, props([("Connected", value(on))])).await;
                reply!(&());
            }
        }
        (_, "CanSuspend") => reply!(&{ state.lock().unwrap().can[0] }),
        (_, "CanReboot") => reply!(&{ state.lock().unwrap().can[1] }),
        (_, "CanPowerOff") => reply!(&{ state.lock().unwrap().can[2] }),
        (_, "ListInhibitors") => reply!(&{ state.lock().unwrap().holds.clone() }),
        (_, "Suspend") => {
            ask("suspend".into());
            reply!(&());
        }
        ("org.gnome.SessionManager" | "org.gnome.SessionManager.Inhibitor", _) => {
            let Some(busy) = state.lock().unwrap().busy.clone() else { return };
            let number = at.trim_start_matches("/org/gnome/SessionManager/Inhibitor").parse::<usize>();
            match (&*member, number.ok().and_then(|number| busy.get(number))) {
                ("IsInhibited", _) => {
                    let flags: u32 = body.deserialize().unwrap();
                    reply!(&busy.iter().any(|(.., held)| held & flags != 0));
                }
                ("GetInhibitors", _) => {
                    // The last one has let go since.
                    let paths = (0..=busy.len()).map(|at| path(&format!("/org/gnome/SessionManager/Inhibitor{at}")));
                    reply!(&paths.collect::<Vec<_>>());
                }
                ("GetAppId", Some((id, ..))) if id == SILENT => {}
                ("GetAppId", Some((id, ..))) => reply!(id),
                ("GetReason", Some((_, why, _))) => reply!(why),
                ("GetFlags", Some((.., flags))) => reply!(flags),
                _ => unknown(bus, message).await,
            }
        }
        _ => unknown(bus, message).await,
    }
}

async fn unknown(bus: &Connection, message: &Message) {
    let name = "org.freedesktop.DBus.Error.UnknownMethod";
    // The object of a connection that has just ended is asked for too.
    bus.reply_error(&message.header(), name, &"there is no such thing").await.unwrap();
}

fn name_of(state: &Mutex<State>, saved: &str) -> Option<String> {
    let state = state.lock().unwrap();
    let id = state.settings.get(saved)?.get("connection")?.get("id")?;
    Some(<&str>::try_from(id).unwrap().to_owned())
}

/// A connection begins, on a device or for a private network on none.
async fn begin(bus: &Connection, state: &Mutex<State>, of: &str, device: &str) -> String {
    let active = {
        let mut state = state.lock().unwrap();
        state.next += 1;
        format!("{ACTIVE}/{}", state.next)
    };
    let new = [("Connection", value(path(of).into_inner())), ("State", value(1_u32))];
    put(bus, state, &active, ACTIVATED, props(new)).await;
    if device != "/" {
        let new = [("State", value(50_u32)), ("ActiveConnection", value(path(&active).into_inner()))];
        put(bus, state, device, DEVICE, props(new)).await;
    }
    list(bus, state).await;
    active
}

/// It gets where it was going, or fails.
async fn go_on(bus: &Connection, state: &Mutex<State>, active: &str, device: &str) {
    let joins = state.lock().unwrap().joins;
    let changes = async |to: u32, from: u32, why: u32| {
        if device != "/" {
            put(bus, state, device, DEVICE, props([("State", value(to))])).await;
            tell(bus, device, DEVICE, "StateChanged", &(to, from, why)).await;
        }
    };
    changes(50, 30, 0).await;
    match joins {
        Joins::Hangs => {}
        Joins::Works => {
            put(bus, state, active, ACTIVATED, props([("State", value(2_u32))])).await;
            changes(100, 50, 0).await;
        }
        Joins::Fails(why) => {
            changes(120, 50, why).await;
            end(bus, state, active).await;
        }
    }
}

async fn end(bus: &Connection, state: &Mutex<State>, active: &str) {
    let on = {
        let mut state = state.lock().unwrap();
        state.table.remove(active);
        let is_on = |object: &BTreeMap<String, Props>| {
            let it = object.get(DEVICE).and_then(|of| of.get("ActiveConnection"));
            it.is_some_and(|it| <&ObjectPath>::try_from(it).is_ok_and(|it| it.as_str() == active))
        };
        state.table.iter().find(|(_, object)| is_on(object)).map(|(at, _)| at.clone())
    };
    if let Some(device) = on {
        let new = [("State", value(30_u32)), ("ActiveConnection", value(path("/").into_inner()))];
        put(bus, state, &device, DEVICE, props(new)).await;
    }
    list(bus, state).await;
}

/// Tells which connections there are.
async fn list(bus: &Connection, state: &Mutex<State>) {
    let all: Vec<_> = {
        let state = state.lock().unwrap();
        state.table.keys().filter(|at| at.starts_with(ACTIVE)).map(|at| path(at)).collect()
    };
    put(bus, state, NETWORK, MANAGER, props([("ActiveConnections", value(all))])).await;
}

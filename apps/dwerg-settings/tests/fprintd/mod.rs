//! An fprintd of the test's own, on a bus of its own. It knows one reader, and says what the test has it say.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_io::{Timer, block_on};
use zbus::{Connection, connection::Builder, interface, zvariant::OwnedObjectPath, zvariant::Value};

const DEVICE: &str = "/net/reactivated/Fprint/Device/0";
const INTERFACE: &str = "net.reactivated.Fprint.Device";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "net.reactivated.Fprint.Error")]
pub enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    NoEnrolledPrints(String),
    AlreadyInUse(String),
    PermissionDenied(String),
    ClaimDevice(String),
    NoSuchDevice(String),
}

/// What the reader is, and what was done with it.
#[derive(Debug, Default)]
pub struct State {
    pub name: String,
    pub scan: String,
    pub touches: i32,
    pub fingers: Vec<String>,
    /// Whether something else has the reader.
    pub is_in_use: bool,
    /// Whether nobody gives the password that is asked for.
    pub refuses: bool,
    /// Whether somebody is asked for one still.
    pub is_asking: bool,
    /// How many requests wait for that.
    pub waiting: u32,
    pub is_claimed: bool,
    pub adds: Option<String>,
}

type Shared = Arc<Mutex<State>>;

struct Manager(Shared);

#[interface(name = "net.reactivated.Fprint.Manager")]
impl Manager {
    fn get_default_device(&self) -> Result<OwnedObjectPath, Refusal> {
        if self.0.lock().unwrap().name.is_empty() {
            return Err(Refusal::NoSuchDevice("No devices available".into()));
        }
        Ok(OwnedObjectPath::try_from(DEVICE).unwrap())
    }
}

struct Device(Shared);

impl Device {
    fn claimed(&self) -> Result<MutexGuard<'_, State>, Refusal> {
        let state = self.0.lock().unwrap();
        if state.is_claimed { Ok(state) } else { Err(Refusal::ClaimDevice("Device was not claimed".into())) }
    }

    fn allowed(&self) -> Result<MutexGuard<'_, State>, Refusal> {
        let state = self.claimed()?;
        if state.refuses { Err(Refusal::PermissionDenied("Not Authorized".into())) } else { Ok(state) }
    }
}

#[interface(name = "net.reactivated.Fprint.Device")]
impl Device {
    fn list_enrolled_fingers(&self, _account: &str) -> Result<Vec<String>, Refusal> {
        let fingers = self.0.lock().unwrap().fingers.clone();
        if fingers.is_empty() { Err(Refusal::NoEnrolledPrints("no fingerprints".into())) } else { Ok(fingers) }
    }

    fn claim(&self, account: &str) -> Result<(), Refusal> {
        assert_eq!(account, "", "it is always the account of the caller");
        let mut state = self.0.lock().unwrap();
        if state.is_in_use || state.is_claimed {
            return Err(Refusal::AlreadyInUse("Device was already claimed".into()));
        }
        state.is_claimed = true;
        Ok(())
    }

    fn release(&self) -> Result<(), Refusal> {
        self.claimed()?.is_claimed = false;
        Ok(())
    }

    async fn enroll_start(&self, finger: String) -> Result<(), Refusal> {
        self.0.lock().unwrap().waiting += 1;
        while self.0.lock().unwrap().is_asking {
            Timer::after(Duration::from_millis(2)).await;
        }
        self.0.lock().unwrap().waiting -= 1;
        self.allowed()?.adds = Some(finger);
        Ok(())
    }

    fn enroll_stop(&self) -> Result<(), Refusal> {
        self.claimed()?.adds = None;
        Ok(())
    }

    fn delete_enrolled_finger(&self, finger: &str) -> Result<(), Refusal> {
        self.allowed()?.fingers.retain(|saved| saved != finger);
        Ok(())
    }

    #[zbus(property, name = "name")]
    fn name(&self) -> String {
        self.0.lock().unwrap().name.clone()
    }

    #[zbus(property, name = "scan-type")]
    fn scan_type(&self) -> String {
        self.0.lock().unwrap().scan.clone()
    }

    #[zbus(property, name = "num-enroll-stages")]
    fn stages(&self) -> i32 {
        let state = self.0.lock().unwrap();
        if state.is_claimed { state.touches } else { -1 }
    }
}

/// The daemon, which goes with its bus.
pub struct Fprintd {
    pub address: String,
    state: Shared,
    bus: Option<Connection>,
    daemon: Child,
}

impl Fprintd {
    /// One with a reader of this name that needs so many touches, and these fingers in it. Without a name there is none.
    pub fn start(name: &str, touches: i32, fingers: &[&str]) -> Self {
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address"]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        let state = State {
            name: name.into(),
            scan: "press".into(),
            touches,
            fingers: fingers.iter().map(|finger| (*finger).into()).collect(),
            ..State::default()
        };
        let state = Shared::new(Mutex::new(state));
        let bus = Self::serve(&address, &state);
        Self { address, state, bus: Some(bus), daemon }
    }

    fn serve(address: &str, state: &Shared) -> Connection {
        let bus = Builder::address(address).unwrap().name("net.reactivated.Fprint").unwrap();
        let bus = bus.allow_name_replacements(true).replace_existing_names(true);
        let bus = bus.serve_at("/net/reactivated/Fprint/Manager", Manager(state.clone())).unwrap();
        block_on(bus.serve_at(DEVICE, Device(state.clone())).unwrap().build()).unwrap()
    }

    /// Another one takes its place, and knows of no claim.
    pub fn is_replaced(&mut self) {
        let mut state = self.state();
        (state.is_claimed, state.adds) = (false, None);
        drop(state);
        self.bus = Some(Self::serve(&self.address, &self.state));
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn emit(&self, interface: &str, signal: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
        block_on(self.bus.as_ref().unwrap().emit_signal(None::<&str>, DEVICE, interface, signal, body)).unwrap();
    }

    /// Says how a touch was. With the last word a finger that is complete is saved.
    pub fn says(&self, result: &str, is_last: bool) {
        if result == "enroll-completed" {
            let mut state = self.state();
            let finger = state.adds.take().unwrap();
            state.fingers.push(finger);
        }
        self.emit(INTERFACE, "EnrollStatus", &(result, is_last));
    }

    /// A finger is put on the reader, or lifted.
    pub fn touches(&self, is_there: bool) {
        let changed = HashMap::from([("finger-present", Value::from(is_there))]);
        let none: [&str; 0] = [];
        self.emit("org.freedesktop.DBus.Properties", "PropertiesChanged", &(INTERFACE, changed, &none[..]));
    }

    /// It ends, as after a crash.
    pub fn ends(&mut self) {
        block_on(self.bus.take().unwrap().close()).unwrap();
    }
}

impl Drop for Fprintd {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

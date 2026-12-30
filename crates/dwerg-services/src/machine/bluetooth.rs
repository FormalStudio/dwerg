//! Bluetooth, by BlueZ. The address of a device says whose it is, and goes into no log.

pub mod details;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
pub use fs_bluez::state::{Device, DeviceState};
use fs_bluez::{
    AgentSession, Bluez,
    agent::{AgentRequest, Capability},
    state::AdapterState,
};
use futures_lite::{StreamExt, future};
use zbus::{Connection, Message, MessageStream, message::Type};
use zeroize::Zeroizing;

use super::network::Failure;

/// Where BlueZ calls this for what a pairing asks for.
const AGENT: &str = "/org/dwerg/pairing";
/// BlueZ's error for what it says in words only.
const FAILED: &str = "org.bluez.Error.Failed";

/// What there is of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    /// Whether the machine has an adapter.
    pub exists: bool,
    /// Whether that is on.
    pub is_on: bool,
    /// Whether it is on its way there or off.
    pub turns: bool,
    /// The devices that the user has paired, those in use first and then by name.
    pub devices: Vec<Device>,
    /// While they are looked for: the devices with a name that are not paired, by name.
    pub near: Vec<Device>,
    /// Whether this looks for them. An adapter that goes off ends that.
    pub looks: bool,
    /// The device that is being paired, and what that needs of the user.
    pub pairing: Option<Pairing>,
}

/// A device on its way to be one of the user's.
#[derive(Clone, Debug, PartialEq)]
pub struct Pairing {
    /// Which it is.
    pub device: Device,
    /// What it waits for.
    pub wants: Wants,
}

/// What a pairing needs of the user.
#[derive(Clone, PartialEq, Eq)]
pub enum Wants {
    /// Nothing, it is on its way.
    Nothing,
    /// To say whether the device shows this number too: six digits.
    Confirm(String),
    /// To say whether it may pair at all, without a number.
    Allow,
    /// To write the device's PIN, up to 16 letters or digits.
    Pin,
    /// To write the number that the device shows, up to six digits.
    Number,
    /// To type this on the device, of which so many keys were typed. Enter comes after them.
    Type {
        /// The digits or letters.
        code: String,
        /// How many of them the device has.
        typed: usize,
    },
}

impl std::fmt::Debug for Wants {
    /// Without the code.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Nothing => "Nothing",
            Self::Confirm(_) => "Confirm",
            Self::Allow => "Allow",
            Self::Pin => "Pin",
            Self::Number => "Number",
            Self::Type { .. } => "Type",
        })
    }
}

impl Wants {
    /// Whether this can be the code that is asked for.
    pub fn takes(&self, code: &str) -> bool {
        match self {
            Self::Pin => (1..=16).contains(&code.len()) && code.bytes().all(|it| it.is_ascii_graphic()),
            Self::Number => (1..=6).contains(&code.len()) && code.bytes().all(|it| it.is_ascii_digit()),
            _ => false,
        }
    }
}

/// What the user says to that.
#[derive(Clone, PartialEq, Eq)]
pub enum Answer {
    /// To [`Wants::Confirm`] and [`Wants::Allow`]. It counts for what is asked when it is given, so whoever shows a request
    /// takes no answer for a moment after another one was there.
    Yes,
    /// To [`Wants::Pin`] and [`Wants::Number`]. One that [`Wants::takes`] does not take is not heard.
    Code(Zeroizing<String>),
    /// Ends the pairing, whatever it wants.
    No,
}

/// The connection to it, for what is to be done.
#[derive(Clone)]
pub struct Control {
    bus: Connection,
    bluez: Bluez,
    own: Rc<Own>,
}

/// What this knows of itself, beside what BlueZ tells of.
struct Own {
    looks: Cell<bool>,
    /// Whoever has what is in here may begin or end looking for devices.
    turn: (Sender<()>, Receiver<()>),
    pairing: RefCell<Option<Pairing>>,
    /// The request that the user is asked about.
    waits: RefCell<Option<Reply>>,
    /// Ends the pairing that there is.
    ends: RefCell<Option<Sender<()>>>,
    changed: Sender<()>,
}

/// Where the answer to a request goes. Without one the device is told no.
enum Reply {
    Yes(Sender<bool>),
    Pin(Sender<Option<String>>),
    Number(Sender<Option<u32>>),
}

fn now(bluez: &Bluez, own: &Own) -> Bluetooth {
    let state = bluez.state();
    let Some(adapter) = state.default_adapter().cloned() else { return Bluetooth::default() };
    let mut devices = state.devices_of(&adapter.path);
    // It changes all the time, and nobody shows it.
    devices.iter_mut().for_each(|device| device.rssi = None);
    let (mut devices, mut near): (Vec<_>, Vec<_>) = devices.into_iter().partition(|device| device.paired);
    devices.sort_by_key(|device| (!device.connected, device.label().to_lowercase()));
    let looks = own.looks.get();
    // One without a name has its address for one.
    near.retain(|device| looks && !device.name.is_empty());
    near.sort_by_key(|device| (device.label().to_lowercase(), device.address));
    let turns = matches!(adapter.state, AdapterState::Enabling | AdapterState::Disabling);
    let pairing = own.pairing.borrow().clone();
    Bluetooth { exists: true, is_on: adapter.powered, turns, devices, near, looks, pairing }
}

/// Tells of it now and each time that it changes, until the bus ends. `begin` is given what it is used by.
pub async fn follow(
    bus: &Connection,
    begin: impl FnOnce(Control),
    mut hear: impl FnMut(Bluetooth),
) -> fs_bluez::Result<()> {
    // It begins with the first use, and what BlueZ asks the agent before it has begun is lost.
    _ = bus.object_server();
    let (bluez, events, monitor) = Bluez::connect(bus).await?;
    let (changed, changes) = async_channel::bounded(1);
    let turn = async_channel::bounded(1);
    turn.0.try_send(()).ok();
    let own = Own {
        looks: Cell::default(),
        turn,
        pairing: RefCell::default(),
        waits: RefCell::default(),
        ends: RefCell::default(),
        changed,
    };
    let control = Control { bus: bus.clone(), bluez, own: Rc::new(own) };
    begin(control.clone());
    let tells = async {
        let mut told = None;
        loop {
            let now = now(&control.bluez, &control.own);
            if !now.is_on && control.own.looks.replace(false) {
                control.hears_strangers();
                continue;
            }
            if told.as_ref() != Some(&now) {
                told = Some(now.clone());
                hear(now);
            }
            let event = async { events.recv().await.is_ok() };
            if !future::or(event, async { changes.recv().await.is_ok() }).await {
                return;
            }
            // One change of a device is several events.
            while events.try_recv().is_ok() {}
        }
    };
    future::or(monitor.run(), tells).await;
    Ok(())
}

impl Control {
    fn adapter(&self) -> Option<String> {
        self.bluez.state().default_adapter().map(|adapter| adapter.path.clone())
    }

    /// Turns the adapter on or off.
    pub async fn turn(&self, on: bool) -> fs_bluez::Result<()> {
        let Some(adapter) = self.adapter() else { return Ok(()) };
        self.bluez.set_powered(&adapter, on).await
    }

    /// The device as it is now. One that hides who it is has another address as soon as it is paired, at the same path.
    fn now(&self, device: &Device) -> Device {
        let all = self.bluez.state().devices_of(&device.adapter);
        all.into_iter().find(|one| one.path == device.path).unwrap_or_else(|| device.clone())
    }

    /// Connects a device or ends that.
    pub async fn connect(&self, device: &Device, on: bool) -> fs_bluez::Result<()> {
        match on {
            true => {
                if device.paired && details::Details::read(&self.bus, device).await?.blocked {
                    return Err(zbus::Error::Failure("Device is blocked".into()).into());
                }
                self.bluez.connect_device(self.now(device).address).await
            }
            false => self.bluez.disconnect_device(self.now(device).address).await,
        }
    }

    /// Unpairs a device and forgets it.
    pub async fn remove(&self, device: &Device) -> fs_bluez::Result<()> {
        self.bluez.remove(self.now(device).address).await
    }

    /// Looks for devices that are not paired, or stops that. What was asked last counts.
    pub async fn look(&self, on: bool) -> fs_bluez::Result<()> {
        let Some(adapter) = self.adapter() else { return Ok(()) };
        self.own.looks.set(on);
        self.hears_strangers();
        self.tell();
        // BlueZ does not stop what it has not begun yet.
        let _turn = Turn::take(&self.own.turn).await;
        if self.own.looks.get() != on {
            return Ok(());
        }
        let done = match on {
            true => self.bluez.start_discovery(&adapter).await,
            false => self.bluez.stop_discovery(&adapter).await,
        };
        match done {
            Err(error) if on && error.is_in_progress() => Ok(()),
            // It has ended by itself, as with an adapter that has gone off.
            Err(error) if !on && matches!(error.bluez_name(), Some(FAILED | "org.bluez.Error.NotReady")) => Ok(()),
            Err(error) if on => {
                self.own.looks.set(false);
                self.hears_strangers();
                self.tell();
                Err(error)
            }
            other => other,
        }
    }

    /// Pairs a device, trusts it and connects it. One at a time.
    pub async fn pair(&self, device: &Device) -> Result<(), Failure> {
        if self.own.ends.borrow().is_some() {
            return Err(Failure::Other);
        }
        self.become_the_users(device).await?;
        // Its switch says whether it is in use. Another one can be paired meanwhile.
        self.connect(device, true).await.map_err(super::refused).ok();
        Ok(())
    }

    async fn become_the_users(&self, device: &Device) -> Result<(), Failure> {
        let (ends, ended) = async_channel::bounded(1);
        self.own.ends.replace(Some(ends));
        self.own.pairing.replace(Some(Pairing { device: device.clone(), wants: Wants::Nothing }));
        let pairs = Pairs { control: self, device, is_out: Cell::new(false) };
        self.hears_strangers();
        self.tell();
        let agent = self.agent().await.map_err(super::refused)?;
        // A device that asks for nothing would be paired before it is told of the end.
        if ended.try_recv().is_ok() {
            return Err(Failure::Ended);
        }
        let has_code = Cell::new(false);
        let paired = async {
            pairs.is_out.set(true);
            let answer = self.call_pair(device).await;
            pairs.is_out.set(false);
            match answer {
                // It was paired since it was shown.
                Err(error) if error.bluez_name() == Some("org.bluez.Error.AlreadyExists") => {}
                other => other.map_err(|error| why(&error, has_code.get()))?,
            }
            self.own.pairing.replace(None);
            self.tell();
            // Until it is, BlueZ asks the agent for each service that it begins.
            self.bluez.set_trusted(self.now(device).address, true).await.map_err(super::refused).ok();
            Ok(())
        };
        let asks = async {
            while let Ok(request) = agent.requests().recv().await {
                self.asked(device, request, &has_code);
            }
            future::pending().await
        };
        let ends = async {
            while ended.recv().await.is_ok() {
                // One that is the user's already stays that.
                if pairs.is_out.get() {
                    // Before the request is let go of: BlueZ takes that for a device that is refused.
                    self.bluez.cancel_pairing(self.now(device).address).await.ok();
                    pairs.is_out.set(false);
                    return Err(Failure::Ended);
                }
            }
            future::pending().await
        };
        future::or(paired, future::or(ends, asks)).await
    }

    /// What BlueZ asks while it pairs. It has one agent of each program, and the last one leaves only after its pairing.
    async fn agent(&self) -> fs_bluez::Result<AgentSession> {
        for _ in 0..50 {
            match self.bluez.register_agent(AGENT, Capability::KeyboardDisplay).await {
                Err(error) if error.bluez_name() == Some("org.bluez.Error.AlreadyExists") => {
                    Timer::after(Duration::from_millis(20)).await;
                }
                other => return other,
            }
        }
        self.bluez.register_agent(AGENT, Capability::KeyboardDisplay).await
    }

    /// `Device1.Pair`, which takes as long as the user does: every other call on this bus has a limit of time, and BlueZ has
    /// its own for this one.
    async fn call_pair(&self, device: &Device) -> fs_bluez::Result<()> {
        let call = Message::method_call(device.path.as_str(), "Pair")?.destination("org.bluez")?;
        let call = call.interface("org.bluez.Device1")?.build(&())?;
        let mut messages = MessageStream::from(&self.bus);
        self.bus.send(&call).await?;
        while let Some(message) = messages.next().await {
            let message = message?;
            if message.header().reply_serial() == Some(call.primary_header().serial_num()) {
                return match message.message_type() {
                    Type::Error => Err(zbus::Error::from(message).into()),
                    _ => Ok(()),
                };
            }
        }
        Err(zbus::Error::Failure("the bus has ended".into()).into())
    }

    /// Shows what the device asks for. The answer is for this one alone, and for none that came before.
    fn asked(&self, device: &Device, request: AgentRequest, has_code: &Cell<bool>) {
        let Some((wants, reply)) = self.take(device, request) else { return };
        has_code.set(has_code.get() || !matches!(wants, Wants::Nothing | Wants::Allow));
        self.own.waits.replace(reply);
        self.wants(wants);
    }

    fn wants(&self, wants: Wants) {
        if let Some(pairing) = &mut *self.own.pairing.borrow_mut() {
            pairing.wants = wants;
        }
        self.tell();
    }

    /// What a request wants of the user, and where the answer goes. One of another device gets none, which is a no.
    fn take(&self, device: &Device, request: AgentRequest) -> Option<(Wants, Option<Reply>)> {
        let is_its = |path: &str| path == device.path;
        Some(match request {
            AgentRequest::Confirm { device, passkey, reply } if is_its(&device) => {
                (Wants::Confirm(format!("{passkey:06}")), Some(Reply::Yes(reply)))
            }
            AgentRequest::Authorize { device, reply } if is_its(&device) => (Wants::Allow, Some(Reply::Yes(reply))),
            AgentRequest::PinCode { device, reply } if is_its(&device) => (Wants::Pin, Some(Reply::Pin(reply))),
            AgentRequest::Passkey { device, reply } if is_its(&device) => (Wants::Number, Some(Reply::Number(reply))),
            AgentRequest::DisplayPinCode { device, pincode } if is_its(&device) => {
                (Wants::Type { code: pincode, typed: 0 }, None)
            }
            AgentRequest::DisplayPasskey { device, passkey, entered } if is_its(&device) => {
                (Wants::Type { code: format!("{passkey:06}"), typed: entered.into() }, None)
            }
            // The user has asked for this device, and it is trusted a moment later.
            AgentRequest::AuthorizeService { device, reply, .. } if is_its(&device) => {
                reply.try_send(true).ok();
                return None;
            }
            AgentRequest::Cancel => (Wants::Nothing, None),
            _ => return None,
        })
    }

    /// Gives what the user says to the request that there is now.
    pub fn answer(&self, answer: Answer) {
        let takes = |code: &str| self.own.pairing.borrow().as_ref().is_some_and(|it| it.wants.takes(code));
        let mut waits = self.own.waits.borrow_mut();
        match (&answer, &*waits) {
            (Answer::Yes, Some(Reply::Yes(reply))) => _ = reply.try_send(true),
            (Answer::Code(code), Some(Reply::Pin(reply))) if takes(code) => {
                _ = reply.try_send(Some(code.to_string()));
            }
            (Answer::Code(code), Some(Reply::Number(reply))) if takes(code) => _ = reply.try_send(code.parse().ok()),
            (Answer::No, _) => {
                if let Some(ends) = &*self.own.ends.borrow() {
                    ends.try_send(()).ok();
                }
                return;
            }
            _ => return,
        }
        *waits = None;
        drop(waits);
        self.wants(Wants::Nothing);
    }

    /// Without this BlueZ's words about devices that are not paired do not come here, of which there are hundreds a minute.
    fn hears_strangers(&self) {
        self.bluez.watch_all(self.own.looks.get() || self.own.ends.borrow().is_some());
    }

    fn tell(&self) {
        self.own.changed.try_send(()).ok();
    }
}

/// A pairing, which ends where this is dropped, however it came to that.
struct Pairs<'a> {
    control: &'a Control,
    device: &'a Device,
    /// Whether BlueZ still pairs.
    is_out: Cell<bool>,
}

impl Drop for Pairs<'_> {
    fn drop(&mut self) {
        let Control { bus, bluez, own } = self.control;
        if self.is_out.get() {
            let (bluez, address) = (bluez.clone(), self.control.now(self.device).address);
            let cancels = async move { bluez.cancel_pairing(address).await.ok() };
            bus.executor().spawn(cancels, "a pairing that nobody waits for").detach();
        }
        own.ends.replace(None);
        own.waits.replace(None);
        own.pairing.replace(None);
        self.control.hears_strangers();
        self.control.tell();
    }
}

/// The turn to begin or end looking for devices, which goes to the next one where this is dropped.
struct Turn<'a>(&'a Sender<()>);

impl<'a> Turn<'a> {
    async fn take((gives, takes): &'a (Sender<()>, Receiver<()>)) -> Self {
        takes.recv().await.ok();
        Self(gives)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.try_send(()).ok();
    }
}

/// Why a device was not paired. BlueZ calls it a failure to authenticate where a device was not ready to pair as well, and so
/// a code is wrong only where there was one.
fn why(error: &fs_bluez::Error, has_code: bool) -> Failure {
    match error.bluez_name() {
        Some("org.bluez.Error.AuthenticationCanceled") => Failure::Ended,
        Some("org.bluez.Error.AuthenticationFailed" | "org.bluez.Error.AuthenticationRejected") if has_code => {
            Failure::WrongCode
        }
        name => {
            tracing::warn!("a device is not paired: {}", name.unwrap_or("BlueZ says no more"));
            Failure::Other
        }
    }
}

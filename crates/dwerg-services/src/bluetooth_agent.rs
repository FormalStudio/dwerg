//! The agent that BlueZ asks when a device pairs by itself, or wants something of the machine: each request is a
//! [`Question`] to the shell. What the user pairs from here has an agent of its own, in [`machine::bluetooth`].
//!
//! The address of a device says whose it is, and goes into no log.
//!
//! [`machine::bluetooth`]: crate::machine::bluetooth

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use fs_dbus::{Props, prop};
use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule, MessageStream,
    fdo::DBusProxy,
    interface,
    message::{Header, Type},
    zvariant::{OwnedObjectPath, Value},
};
use zeroize::Zeroizing;

use crate::{
    agents::{About, Answer, Asker, CANCEL, Check, Field, Kind, Question},
    bus::name_of,
    machine::bluetooth::Wants,
};

pub(crate) const BLUEZ: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const MANAGER: &str = "org.bluez.AgentManager1";
const PATH: &str = "/org/dwerg/agent";
/// It can show a code and take one, so that every device can pair in the way that is safest for it.
const CAPABILITY: &str = "KeyboardDisplay";

/// How long the user is asked. BlueZ waits for a minute, and an answer that comes later than that is for nobody.
pub const PATIENCE: Duration = Duration::from_secs(55);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum Failed {
    /// The user says no.
    Rejected(String),
    /// The user says nothing, or nobody asks any more.
    Canceled(String),
}

fn canceled() -> Failed {
    Failed::Canceled("nobody answers".into())
}

/// What BlueZ says of a device.
pub(crate) async fn device(bus: &Connection, path: &str) -> zbus::Result<Props> {
    let properties = Some("org.freedesktop.DBus.Properties");
    bus.call_method(Some(BLUEZ), path, properties, "GetAll", &DEVICE).await?.body().deserialize()
}

/// The name of a device, for the user.
pub(crate) fn label(of: &Props) -> String {
    let name = prop::<String>(of, "Alias").filter(|name| !name.trim().is_empty());
    name.unwrap_or_else(|| "A device".into())
}

/// What a service of Bluetooth is, by its number. The device says which one it wants.
fn service(uuid: &str) -> &'static str {
    let number = uuid.get(..8).filter(|_| uuid.len() > 8).unwrap_or(uuid);
    match u32::from_str_radix(number, 16).unwrap_or_default() {
        0x1108 | 0x110a..=0x110f | 0x1112 | 0x111e | 0x111f | 0x1203 => "sound and calls",
        0x1105 | 0x1106 => "files",
        0x1115..=0x1117 => "your network connection",
        0x1124 | 0x1812 => "the keyboard and the mouse",
        0x112d..=0x1134 => "your contacts and messages",
        _ => "a service",
    }
}

/// A code that the user types on the device, for as long as it is shown.
struct Shown {
    device: OwnedObjectPath,
    /// The number of its question.
    id: u64,
    /// To drop it takes the question away.
    _ends: Sender<()>,
}

/// What ends the questions that BlueZ waits for.
#[derive(Default)]
struct State {
    asks: Vec<Sender<()>>,
    shown: Option<Shown>,
}

type Shared = Arc<Mutex<State>>;

fn cancel(state: &Shared) {
    // To drop them is to end what waits.
    *state.lock().unwrap_or_else(PoisonError::into_inner) = State::default();
}

struct Agent {
    asker: Asker,
    patience: Duration,
    state: Shared,
}

fn question(about: About, title: String, message: &str, choice: &str) -> Question {
    Question {
        kind: Kind::Pairing,
        about: Some(about),
        title,
        message: message.into(),
        choices: vec![choice.into()],
        cancel: Some(CANCEL.into()),
        ..Question::default()
    }
}

impl Agent {
    /// Only BlueZ may ask: a program that could would learn what the user writes.
    async fn is_bluez(&self, bus: &Connection, header: &Header<'_>) -> Result<(), Failed> {
        let owner = async { zbus::Result::Ok(DBusProxy::new(bus).await?.get_name_owner(BLUEZ.try_into()?).await?) };
        match owner.await {
            Ok(owner) if header.sender().is_some_and(|sender| *sender == *owner) => Ok(()),
            _ => Err(Failed::Rejected("this is for BlueZ".into())),
        }
    }

    fn begin(&self) -> Receiver<()> {
        let (ends, ended) = async_channel::bounded(1);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.asks.retain(|ask| !ask.is_closed());
        state.asks.push(ends);
        ended
    }

    /// The user's answer to a question, which is one of its choices.
    async fn ask(&self, question: Question, until: Instant, ended: &Receiver<()>) -> Result<(u64, Answer), Failed> {
        let timeout = Some(until.saturating_duration_since(Instant::now()));
        let mut asked = self.asker.ask(Question { timeout, ..question });
        let answered = async { Some(asked.answer().await) };
        let over = async {
            ended.recv().await.ok();
            None
        };
        match future::or(answered, over).await {
            Some(Some(answer)) => Ok((asked.id, answer)),
            Some(None) if !asked.is_late() => Err(Failed::Rejected("the user says no".into())),
            _ => Err(canceled()),
        }
    }

    async fn once(&self, question: Question) -> Result<Answer, Failed> {
        let ended = self.begin();
        Ok(self.ask(question, Instant::now() + self.patience, &ended).await?.1)
    }

    /// A code of the device's, which is asked for again until it can be one.
    async fn code(&self, bus: &Connection, path: &OwnedObjectPath, wants: Wants) -> Result<Zeroizing<String>, Failed> {
        let (label_, message) = match wants {
            Wants::Pin => ("PIN", "Write the PIN of the device. It can be in its manual."),
            _ => ("Code", "Write the number that the device shows."),
        };
        let device = self.name(bus, path).await;
        let title = format!("Pair with \u{201c}{device}\u{201d}?");
        let mut question = question(About::Pairing { device, wants: wants.clone() }, title, message, "Pair");
        question.fields = vec![Field { label: label_.into(), ..Field::default() }];
        let (ended, until) = (self.begin(), Instant::now() + self.patience);
        loop {
            let (id, mut answer) = self.ask(question.clone(), until, &ended).await?;
            let code = answer.values.first_mut().map(std::mem::take).unwrap_or_default();
            if wants.takes(&code) {
                return Ok(code);
            }
            question.replaces = Some(id);
            question.note = Some(match wants {
                Wants::Pin => "A PIN has up to 16 letters or digits.".into(),
                _ => "The code has up to six digits.".into(),
            });
        }
    }

    async fn name(&self, bus: &Connection, path: &OwnedObjectPath) -> String {
        label(&device(bus, path).await.unwrap_or_default())
    }

    /// Shows a code to type on the device. BlueZ does not wait for that: the device has the code when it is typed.
    async fn show(&self, bus: &Connection, path: OwnedObjectPath, code: String, typed: usize) {
        let device = self.name(bus, &path).await;
        let title = format!("Pair with \u{201c}{device}\u{201d}");
        let message = format!("Type {code} on the device, and then press Enter.");
        let mut question =
            question(About::Pairing { device, wants: Wants::Type { code, typed } }, title, &message, CANCEL);
        // The only thing to say is that it is not to be.
        question.cancel = None;
        question.timeout = Some(self.patience);
        let (ends, ended) = async_channel::bounded::<()>(1);
        let mut asked = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            question.replaces = state.shown.as_ref().filter(|shown| shown.device == path).map(|shown| shown.id);
            let asked = self.asker.ask(question);
            // The one before it is withdrawn after this one has taken its place.
            state.shown = Some(Shown { device: path.clone(), id: asked.id, _ends: ends });
            asked
        };
        let of = bus.clone();
        let waits = async move {
            let says_no = async {
                let _ = asked.answer().await;
                !asked.is_late()
            };
            let over = async {
                ended.recv().await.ok();
                false
            };
            let settled = async {
                settles(&of, &path).await.ok();
                false
            };
            if future::or(future::or(over, says_no), settled).await {
                let call = async |method: &str| of.call_method(Some(BLUEZ), &path, Some(DEVICE), method, &()).await;
                // BlueZ cancels only what was begun from here. What a device has begun ends with its connection.
                if call("CancelPairing").await.is_err()
                    && let Err(error) = call("Disconnect").await
                {
                    tracing::info!("a pairing is not ended: {}", name_of(&error));
                }
            }
        };
        bus.executor().spawn(waits, "a code to type on a device").detach();
    }
}

/// Returns once a device is paired or has gone away.
async fn settles(bus: &Connection, path: &OwnedObjectPath) -> zbus::Result<()> {
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(BLUEZ)?.path(path.clone())?;
    let rule = rule.member("PropertiesChanged")?.build();
    let mut changes = MessageStream::for_match_rule(rule, bus, None).await?;
    // It can be since the code was shown.
    if prop(&device(bus, path).await?, "Paired") == Some(true) {
        return Ok(());
    }
    while let Some(change) = changes.next().await {
        let (_, now, _): (String, Props, Vec<String>) = change?.body().deserialize()?;
        if prop(&now, "Paired") == Some(true) || prop(&now, "Connected") == Some(false) {
            break;
        }
    }
    Ok(())
}

#[interface(name = "org.bluez.Agent1")]
impl Agent {
    async fn release(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] h: Header<'_>) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        cancel(&self.state);
        Ok(())
    }

    async fn cancel(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] h: Header<'_>) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        cancel(&self.state);
        Ok(())
    }

    async fn request_pin_code(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<String, Failed> {
        self.is_bluez(bus, &h).await?;
        Ok(self.code(bus, &device, Wants::Pin).await?.to_string())
    }

    async fn request_passkey(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<u32, Failed> {
        self.is_bluez(bus, &h).await?;
        self.code(bus, &device, Wants::Number).await?.parse().map_err(|_| canceled())
    }

    async fn display_pin_code(
        &self,
        device: OwnedObjectPath,
        pincode: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        self.show(bus, device, pincode, 0).await;
        Ok(())
    }

    async fn display_passkey(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        entered: u16,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        self.show(bus, device, format!("{passkey:06}"), entered.into()).await;
        Ok(())
    }

    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        let (device, code) = (self.name(bus, &device).await, format!("{passkey:06}"));
        let title = format!("Pair with \u{201c}{device}\u{201d}?");
        let message = format!("Pair only if the device shows {code} as well.");
        let about = About::Pairing { device, wants: Wants::Confirm(code) };
        self.once(question(about, title, &message, "Pair")).await.map(drop)
    }

    async fn request_authorization(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        let device = self.name(bus, &device).await;
        let title = format!("Pair with \u{201c}{device}\u{201d}?");
        let about = About::Pairing { device, wants: Wants::Allow };
        self.once(question(about, title, "It wants to pair with this computer.", "Pair")).await.map(drop)
    }

    async fn authorize_service(
        &self,
        device: OwnedObjectPath,
        uuid: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_bluez(bus, &h).await?;
        let (name, service) = (self.name(bus, &device).await, service(&uuid));
        let title = format!("Allow \u{201c}{name}\u{201d}?");
        let message = format!("It wants to use {service}.");
        let mut question = question(About::Service { device: name, service }, title, &message, "Allow");
        question.checks = vec![Check { label: "Always allow this device".into(), on: false }];
        let answer = self.once(question).await?;
        if answer.checks.first() == Some(&true) {
            let body = (DEVICE, "Trusted", Value::from(true));
            let properties = Some("org.freedesktop.DBus.Properties");
            if let Err(error) = bus.call_method(Some(BLUEZ), &device, properties, "Set", &body).await {
                tracing::warn!("a device is asked about again: {}", name_of(&error));
            }
        }
        Ok(())
    }
}

/// Is the agent for whatever pairs by itself with every BlueZ that comes, for as long as the bus is there. That has to be a
/// connection with no other agent. Each question waits for so long.
pub async fn serve(bus: &Connection, asker: &Asker, patience: Duration) -> zbus::Result<()> {
    let state = Shared::default();
    let agent = Agent { asker: asker.clone(), patience, state: state.clone() };
    bus.object_server().at(PATH, agent).await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender("org.freedesktop.DBus")?;
    let rule = rule.member("NameOwnerChanged")?.arg(0, BLUEZ)?.build();
    let mut owners = MessageStream::for_match_rule(rule, bus, None).await?;
    if DBusProxy::new(bus).await?.name_has_owner(BLUEZ.try_into()?).await? {
        register(bus).await;
    }
    while let Some(change) = owners.next().await {
        let (_, old, new): (String, String, String) = change?.body().deserialize()?;
        if !old.is_empty() {
            cancel(&state);
        }
        if !new.is_empty() {
            register(bus).await;
        }
    }
    Ok(())
}

async fn register(bus: &Connection) {
    let registers = async {
        let path = OwnedObjectPath::try_from(PATH)?;
        let (to, at, of) = (Some(BLUEZ), "/org/bluez", Some(MANAGER));
        bus.call_method(to, at, of, "RegisterAgent", &(&path, CAPABILITY)).await?;
        bus.call_method(to, at, of, "RequestDefaultAgent", &path).await?;
        zbus::Result::Ok(())
    };
    if let Err(error) = registers.await {
        tracing::warn!("BlueZ asks somebody else when a device pairs: {}", name_of(&error));
    }
}

#[cfg(test)]
mod tests {
    use super::service;

    #[test]
    fn a_service_is_known_by_its_short_and_its_long_number() {
        assert_eq!(service("0000110b-0000-1000-8000-00805f9b34fb"), "sound and calls");
        assert_eq!(service("110b"), "sound and calls");
        assert_eq!(service("00001124-0000-1000-8000-00805f9b34fb"), "the keyboard and the mouse");
        assert_eq!(service("nonsense"), "a service");
    }
}

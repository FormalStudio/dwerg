//! What is known of the machine, for every part of the shell that shows or changes it.

use std::{
    collections::HashMap,
    mem::{Discriminant, discriminant},
};

use dwerg_services::headphones::Noise;
use dwerg_services::machine::{
    self as services, Ask, Known, Told,
    network::{ConnectionState, Failure},
    power::Profile,
    session::{Blocker, End},
};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, Task};

use crate::lock::Private;

type Done = Result<Option<Told>, Failure>;
type Send = Box<dyn Fn(Ask, &mut Context<Machine>) -> Task<Done>>;

/// How much was asked for, and which was the last of each kind.
#[derive(Default)]
struct Asked {
    count: u64,
    last: HashMap<Discriminant<Ask>, u64>,
}

impl Asked {
    fn begin(&mut self, ask: &Ask) -> u64 {
        self.count += 1;
        self.last.insert(discriminant(ask), self.count);
        self.count
    }

    /// Whether nothing of its kind was asked for since.
    fn is_last(&self, ask: &Ask, number: u64) -> bool {
        self.last.get(&discriminant(ask)) == Some(&number)
    }
}

/// The machine: its networks, Bluetooth, battery, power profile and radios.
pub struct Machine {
    /// What the services have said.
    told: Known,
    /// The same with what is on its way.
    known: Known,
    /// The profile that the switch goes to from the balanced one: the last other one that was in use.
    other: Profile,
    /// How bright the keys were when they last were lit.
    lit: Option<u32>,
    /// The wireless network that was not joined, by its name, and why.
    refused: Option<(String, Failure)>,
    asked: Asked,
    pub(crate) auto_connect: Vec<String>,
    // At most one in flight per headset. Wheel events advance the destination
    // even when the previous change has yet to reach the Bluetooth channel.
    noise: HashMap<String, (Noise, Noise)>,
    send: Send,
    /// The way to the services themselves.
    services: Option<services::Machine>,
}

impl Machine {
    /// Follows the services of a machine for as long as the shell runs.
    pub fn start(services: services::Machine, cx: &mut App) -> Entity<Self> {
        let runs = services.clone();
        let machine = cx.new(|_| {
            Self::new(move |ask, cx| {
                let services = runs.clone();
                // The bus has copies of a password that nobody wipes, and of the codes of a pairing until that ends.
                let is_secret = matches!(ask, Ask::Join(_, Some(_)) | Ask::Pair(_));
                let private = is_secret.then(Private::begin);
                cx.spawn(async move |_, _| {
                    let done = services.run(ask).await;
                    drop(private);
                    done
                })
            })
        });
        machine.update(cx, |machine, cx| {
            machine.services = Some(services.clone());
            cx.spawn(async move |machine, cx| {
                let hear = |told| {
                    machine.update(cx, |machine: &mut Self, cx| machine.hear(told, cx)).ok();
                };
                services.follow(hear).await;
            })
            .detach();
        });
        machine
    }

    /// One of which nothing is known until it is heard. `send` is given what is to be done, and says what came of it.
    pub fn new(send: impl Fn(Ask, &mut Context<Self>) -> Task<Done> + 'static) -> Self {
        Self {
            told: Known::default(),
            known: Known::default(),
            other: Profile::PowerSaver,
            lit: None,
            refused: None,
            asked: Asked::default(),
            auto_connect: Vec::new(),
            noise: HashMap::new(),
            send: Box::new(send),
            services: None,
        }
    }

    /// Asks who does not want the session to end like this now.
    pub fn blockers(&self, end: End, cx: &App) -> Task<Vec<Blocker>> {
        let Some(services) = self.services.clone() else { return Task::ready(Vec::new()) };
        cx.spawn(async move |_| services.blockers(end).await)
    }

    /// Has the apps know that the session does not end after all.
    pub(crate) fn stays(&self, cx: &App) {
        let Some(services) = self.services.clone() else { return };
        cx.spawn(async move |_| services.stays().await).detach();
    }

    /// What is known of it.
    pub fn known(&self) -> &Known {
        &self.known
    }

    pub(crate) fn connect_headset(&self, device: services::bluetooth::Device, cx: &mut Context<Self>) -> Task<Done> {
        (self.send)(Ask::Device(device, true), cx)
    }

    /// Takes in what a service says.
    pub fn hear(&mut self, told: Told, cx: &mut Context<Self>) {
        let was_ready = self.told.bluetooth.is_on && !self.told.bluetooth.turns;
        let ready = !was_ready && matches!(&told, Told::Bluetooth(radio) if radio.is_on && !radio.turns);
        let headphones = matches!(told, Told::Headphones(_));
        self.record(told);
        if ready {
            self.connect_paired(cx);
        }
        if headphones {
            self.advance_noise(cx);
        }
        cx.notify();
    }

    fn paired_targets(&self) -> Vec<services::bluetooth::Device> {
        let radio = &self.told.bluetooth;
        if !radio.is_on || radio.turns || self.auto_connect.is_empty() {
            return Vec::new();
        }
        radio
            .devices
            .iter()
            .filter(|d| {
                d.paired
                    && d.trusted
                    && !d.connected
                    && d.state == services::bluetooth::DeviceState::Disconnected
                    && self.auto_connect.contains(&d.address.to_string())
            })
            .cloned()
            .collect()
    }

    pub(crate) fn connect_paired(&mut self, cx: &mut Context<Self>) {
        for device in self.paired_targets() {
            self.ask(Ask::Device(device, true), cx);
        }
    }

    fn record(&mut self, told: Told) {
        self.told.hear(told.clone());
        self.known.hear(told);
        if let Some(active) = self.known.profiles.as_ref().map(|profiles| profiles.active) {
            self.keep_profile(active);
        }
        self.keep_light();
    }

    pub(crate) fn destination(&self, path: &str) -> Option<Noise> {
        self.noise.get(path).map(|(_, target)| *target)
    }

    fn advance_noise(&mut self, cx: &mut Context<Self>) {
        let mut next = Vec::new();
        self.noise.retain(|path, (sent, target)| {
            let Some(set) = self.known.headphones.iter().find(|set| set.path == *path) else { return false };
            if set.control_held || set.mode.is_none() || set.worn == Some(false) || !set.modes.contains(target) {
                return false;
            }
            if set.pending.is_some() {
                return true;
            }
            if set.mode != Some(*sent) && !set.unanswered {
                return true;
            }
            if sent != target && set.mode != Some(*target) {
                next.push(Ask::Noise(path.clone(), *target));
            }
            false
        });
        for ask in next {
            self.ask(ask, cx);
        }
    }

    /// Has it done. What is asked for counts from now on, unless it fails.
    pub fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        if let Ask::Noise(path, mode) = &ask {
            if let Some((_, target)) = self.noise.get_mut(path) {
                *target = *mode;
                return;
            }
            self.noise.insert(path.clone(), (*mode, *mode));
        }
        self.known.expect(&ask);
        match &ask {
            Ask::Join(..) => self.refused = None,
            Ask::Profile(to) => self.keep_profile(*to),
            _ => {}
        }
        self.keep_light();
        let (number, what) = (self.asked.begin(&ask), ask.bare());
        let done = (self.send)(ask, cx);
        cx.spawn(async move |machine, cx| {
            let done = done.await;
            machine
                .update(cx, |machine, cx| {
                    if let Ask::Noise(path, _) = &what {
                        match done {
                            Ok(Some(told)) => machine.hear(told, cx),
                            Err(_) => {
                                machine.noise.remove(path);
                            }
                            Ok(None) => {}
                        }
                    } else if machine.done(&what, number, done) {
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    /// Something that was asked is done, or is not.
    fn done(&mut self, ask: &Ask, number: u64, done: Done) -> bool {
        // Of two the later one says how it is.
        if !self.asked.is_last(ask, number) {
            return false;
        }
        match done {
            Ok(None) => return false,
            Ok(Some(told)) => self.record(told),
            Err(why) => {
                self.known.give_up(ask, &self.told);
                if let Ask::Join(network, _) = ask {
                    self.refused = Some((network.ssid.clone(), why));
                }
            }
        }
        true
    }

    /// Why a wireless network was not joined, since it was last tried.
    pub fn refused(&self) -> Option<&(String, Failure)> {
        self.refused.as_ref()
    }

    /// Forgets that.
    pub fn forget_refused(&mut self) {
        self.refused = None;
    }

    fn keep_profile(&mut self, active: Profile) {
        if active != Profile::Balanced {
            self.other = active;
        }
    }

    fn keep_light(&mut self) {
        self.lit = self.known.keys.map(|keys| keys.now).filter(|now| *now > 0).or(self.lit);
    }

    /// Makes the keys brighter or darker, or without a way turns their light off and back on, and says how bright they are
    /// then, from 0 to 1. Nothing without a light.
    pub fn step_keys(&mut self, up: Option<bool>, cx: &mut Context<Self>) -> Option<f64> {
        let keys = self.known.keys?;
        let to = match up {
            Some(up) => keys.step(up),
            None if keys.now > 0 => 0,
            None => self.lit.unwrap_or(keys.most),
        };
        self.set_keys(to, cx);
        self.known.keys.map(|keys| keys.share())
    }

    /// Makes the keys this bright, in their own steps.
    pub fn set_keys(&mut self, to: u32, cx: &mut Context<Self>) {
        if self.known.keys.is_some_and(|keys| keys.now != to) {
            self.ask(Ask::Keys(to), cx);
        }
    }

    /// What the switch for the power mode asks for: the balanced one, or the last other one from there.
    pub fn turned_profile(&self) -> Option<Profile> {
        let profiles = self.known.profiles.as_ref()?;
        let to = if profiles.active == Profile::Balanced { self.other } else { Profile::Balanced };
        profiles.available.contains(&to).then_some(to)
    }

    /// Whether a wireless network is being joined.
    pub fn joins(&self) -> bool {
        let networks = self.known.network.iter().flat_map(|network| &network.networks);
        networks.into_iter().any(|network| network.state == ConnectionState::Connecting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enabled_trusted_devices_connect_when_the_adapter_starts() {
        use services::bluetooth::{Bluetooth, Device};
        let mut machine = Machine::new(|_, _| unreachable!());
        let target = Device { paired: true, trusted: true, ..Default::default() };
        let mut radio = Bluetooth { is_on: true, devices: vec![target.clone()], ..Default::default() };
        machine.record(Told::Bluetooth(radio.clone()));
        assert!(machine.paired_targets().is_empty());
        machine.auto_connect.push(target.address.to_string());
        assert_eq!(machine.paired_targets(), [target]);
        radio.devices[0].trusted = false;
        machine.record(Told::Bluetooth(radio.clone()));
        assert!(machine.paired_targets().is_empty());
        radio.devices[0].trusted = true;
        radio.devices[0].connected = true;
        machine.record(Told::Bluetooth(radio));
        assert!(machine.paired_targets().is_empty());
    }

    #[test]
    fn a_late_failure_keeps_the_newer_keyboard_brightness() {
        use dwerg_services::machine::power::Keys;

        let mut machine = Machine::new(|_, _| unreachable!());
        machine.record(Told::Keys(Some(Keys { now: 1, most: 4 })));
        let first = machine.asked.begin(&Ask::Keys(2));
        machine.known.expect(&Ask::Keys(2));
        let next = machine.asked.begin(&Ask::Keys(3));
        machine.known.expect(&Ask::Keys(3));

        assert!(!machine.done(&Ask::Keys(2), first, Err(Failure::Other)));
        assert_eq!(machine.known().keys.unwrap().now, 3);
        assert!(machine.done(&Ask::Keys(3), next, Err(Failure::Other)));
        assert_eq!(machine.known().keys.unwrap().now, 1);
    }

    #[test]
    fn only_the_last_of_a_kind_counts() {
        let mut asked = Asked::default();
        let off = asked.begin(&Ask::Wifi(false));
        let scan = asked.begin(&Ask::Scan);
        assert!(asked.is_last(&Ask::Wifi(false), off) && asked.is_last(&Ask::Scan, scan));
        let on = asked.begin(&Ask::Wifi(true));
        assert!(!asked.is_last(&Ask::Wifi(false), off) && asked.is_last(&Ask::Wifi(true), on));
    }
}

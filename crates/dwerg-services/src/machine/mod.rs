//! The machine that the desktop runs on: its networks, Bluetooth, battery, power profile and radios, and what ends its day.
//!
//! [`Machine::follow`] tells of all of it as [`Told`], of which [`Known`] is the sum, and [`Machine::run`] does what is
//! asked. A service that is not there is a part that the machine does not have.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use crate::headphones::{self, Headset, Noise};
use futures_lite::future::zip;
use zbus::Connection;
use zeroize::Zeroizing;

pub mod bluetooth;
pub mod network;
pub mod off;
pub mod power;
pub mod radios;
pub mod session;

use self::{
    bluetooth::{Answer, Bluetooth, Control},
    network::{Failure, Snapshot, Tunnel, WifiNetwork},
    power::{Battery, Keys, Profile, ProfilesState},
    radios::Radios,
    session::{Able, Blocker, End},
};
use crate::{
    bus,
    power_care::{self, Sleep},
};

/// Something about the machine, which counts until it is told again.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// The battery, or that there is none.
    Battery(Option<Battery>),
    /// The light behind the keys.
    Keys(Option<Keys>),
    /// The power profiles.
    Profiles(Option<ProfilesState>),
    /// The devices for networks and the wireless networks in reach.
    Network(Option<Snapshot>),
    /// The private networks that the user has set up.
    Tunnels(Vec<Tunnel>),
    /// Bluetooth and its devices.
    Bluetooth(Bluetooth),
    /// Per-device controls on the active desktop.
    Headphones(Vec<Headset>),
    /// The active desktop has registered a BlueZ advertisement monitor.
    HeadphoneMonitor(bool),
    /// Fresh case and wearing advertisements on the active desktop.
    Nearby(Vec<headphones::Nearby>),
    /// What airplane mode turns off.
    Radios(Radios),
    /// What the power menu can have it do.
    Able(Able),
}

/// What the user can have the machine do.
#[derive(Clone, PartialEq)]
pub enum Ask {
    /// Runs by this power profile.
    Profile(Profile),
    /// Makes the light behind the keys this bright, in its own steps.
    Keys(u32),
    /// Turns the wireless network on or off.
    Wifi(bool),
    /// Looks for wireless networks.
    Scan,
    /// Joins one, with a password that is not known yet.
    Join(WifiNetwork, Option<Zeroizing<String>>),
    /// Leaves it.
    Leave(WifiNetwork),
    /// Forgets what is saved of one, which leaves it where it is in use.
    Forget(WifiNetwork),
    /// Has a wired device join what it is plugged into, or leave it.
    Wired(String, bool),
    /// Begins to use a private network, or ends that.
    Tunnel(Tunnel, bool),
    /// Turns Bluetooth on or off.
    Bluetooth(bool),
    /// Change the noise mode on this device.
    Noise(String, Noise),
    /// Change one reported preference on this headset.
    HeadphoneSetting(String, headphones::Setting),
    /// Retry failed channels when the user opens Bluetooth.
    RetryHeadphones,
    /// Connects a device, or ends that.
    Device(bluetooth::Device, bool),
    /// Looks for devices that are not paired, or stops that. They are in [`Bluetooth::near`] meanwhile. Whoever shows them
    /// stops it when it closes: the radio is busy with it.
    Discover(bool),
    /// Pairs one of those, trusts it and connects it. This is done once that is, or has failed, and meanwhile
    /// [`Bluetooth::pairing`] says what it needs of the user.
    Pair(bluetooth::Device),
    /// Says what the pairing asks for, or ends it.
    Answer(bluetooth::Answer),
    /// Unpairs a device and forgets it.
    Remove(bluetooth::Device),
    /// Turns every radio off, or back on.
    Airplane(bool),
    /// Looks at what the power menu can have it do.
    Able,
    /// Sleeps.
    Suspend(Sleep),
}

/// What is known of the machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// See [`Told::Battery`].
    pub battery: Option<Battery>,
    /// See [`Told::Keys`].
    pub keys: Option<Keys>,
    /// See [`Told::Profiles`].
    pub profiles: Option<ProfilesState>,
    /// See [`Told::Network`].
    pub network: Option<Snapshot>,
    /// See [`Told::Tunnels`].
    pub tunnels: Vec<Tunnel>,
    /// See [`Told::Bluetooth`].
    pub bluetooth: Bluetooth,
    /// Connected headphones.
    pub headphones: Vec<Headset>,
    /// See [`Told::HeadphoneMonitor`].
    pub headphone_monitor: bool,
    /// See [`Told::Nearby`].
    pub nearby: Vec<headphones::Nearby>,
    /// See [`Told::Radios`].
    pub radios: Radios,
    /// See [`Told::Able`].
    pub able: Able,
}

impl Ask {
    /// The same without a password or a code, for what is only to know afterwards what it was.
    pub fn bare(&self) -> Self {
        match self {
            Self::Join(network, _) => Self::Join(network.clone(), None),
            Self::Answer(Answer::Code(_)) => Self::Answer(Answer::Code(Zeroizing::default())),
            other => other.clone(),
        }
    }
}

impl Known {
    /// Takes in what is told.
    pub fn hear(&mut self, told: Told) {
        match told {
            Told::Battery(it) => self.battery = it,
            Told::Keys(it) => self.keys = it,
            Told::Profiles(it) => self.profiles = it,
            Told::Network(it) => self.network = it,
            Told::Tunnels(it) => self.tunnels = it,
            Told::Headphones(it) => self.headphones = it,
            Told::HeadphoneMonitor(it) => self.headphone_monitor = it,
            Told::Nearby(it) => self.nearby = it,
            Told::Bluetooth(it) => self.bluetooth = it,
            Told::Radios(it) => self.radios = it,
            Told::Able(it) => self.able = it,
        }
    }

    /// Takes a switch for what it is about to be, since the service says so only once it is done.
    pub fn expect(&mut self, ask: &Ask) {
        match ask {
            Ask::Profile(to) => self.profiles.iter_mut().for_each(|profiles| profiles.active = *to),
            Ask::Keys(to) => self.keys.iter_mut().for_each(|keys| keys.now = *to),
            Ask::Wifi(on) => self.network.iter_mut().for_each(|network| network.wifi_enabled = *on),
            Ask::Bluetooth(on) => (self.bluetooth.is_on, self.bluetooth.turns) = (*on, true),
            Ask::Airplane(on) => self.radios.expect(*on),
            _ => {}
        }
    }

    /// Takes that back, since it is not done. The rest that is on its way still is.
    pub fn give_up(&mut self, ask: &Ask, told: &Self) {
        match ask {
            Ask::Profile(_) => self.profiles.clone_from(&told.profiles),
            Ask::Keys(_) => self.keys.clone_from(&told.keys),
            Ask::Wifi(_) => {
                let was = told.network.as_ref().map(|network| network.wifi_enabled);
                self.network.iter_mut().zip(was).for_each(|(network, was)| network.wifi_enabled = was);
            }
            Ask::Bluetooth(_) => self.bluetooth.clone_from(&told.bluetooth),
            Ask::Airplane(_) => self.radios.clone_from(&told.radios),
            _ => {}
        }
    }
}

/// The way to the services. A clone is the same one.
#[derive(Clone)]
pub struct Machine {
    switches: Rc<Path>,
    bluetooth: Rc<RefCell<Option<Control>>>,
    headphones: Option<headphones::Control>,
    bus: Option<Connection>,
}

impl Default for Machine {
    /// This one.
    fn default() -> Self {
        Self::new(radios::SWITCHES.into(), None)
    }
}

impl Machine {
    /// One whose radios have their switches there, and whose services are all on this bus in place of the machine's and the
    /// user's.
    pub fn new(switches: PathBuf, bus: Option<Connection>) -> Self {
        Self { switches: switches.into(), bluetooth: Rc::default(), headphones: None, bus }
    }

    /// Own the accessory channels in the shell only, never in Settings.
    pub fn desktop() -> Self {
        Self { headphones: Some(headphones::Control::default()), ..Self::default() }
    }

    async fn system(&self) -> zbus::Result<Connection> {
        match &self.bus {
            Some(bus) => Ok(bus.clone()),
            None => bus::system().await,
        }
    }

    async fn session(&self) -> zbus::Result<Connection> {
        match &self.bus {
            Some(bus) => Ok(bus.clone()),
            None => bus::session().await,
        }
    }

    /// The session's as the shell, or none in a program that is not the shell.
    fn shell(&self) -> Option<Connection> {
        self.bus.clone().or_else(bus::named)
    }

    /// Tells `hear` of the machine now and each time that something about it changes, for as long as the bus is there.
    pub async fn follow(&self, hear: impl FnMut(Told)) {
        let hear = RefCell::new(hear);
        let tell = |told| (hear.borrow_mut())(told);
        let radios = async {
            if let Err(error) = radios::follow(&self.switches, |radios| tell(Told::Radios(radios))).await {
                tracing::info!("no airplane mode: {error}");
            }
        };
        let services = async {
            match self.system().await {
                Ok(bus) => self.follow_services(&bus, tell).await,
                Err(error) => tracing::error!("the machine says nothing of itself: {error}"),
            }
        };
        zip(radios, services).await;
    }

    async fn follow_services(&self, bus: &Connection, tell: impl Fn(Told)) {
        let battery = power::follow_battery(bus, |it| tell(Told::Battery(it)));
        let keys = power::follow_keys(bus, |it| tell(Told::Keys(it)));
        let profiles = power::follow_profiles(bus, |it| tell(Told::Profiles(it)));
        let network = network::follow(bus, |it| tell(Told::Network(it)));
        let tunnels = network::follow_tunnels(bus, |it| tell(Told::Tunnels(it)));
        let begin = |control| drop(self.bluetooth.borrow_mut().replace(control));
        let (tx, rx) = async_channel::bounded(1);
        let accessories = async {
            if let Some(control) = &self.headphones {
                let _ = headphones::follow(
                    bus,
                    control,
                    rx,
                    |items| tell(Told::Headphones(items)),
                    |items| tell(Told::Nearby(items)),
                )
                .await;
            } else if let Ok(session) = self.session().await {
                let _ = headphones::bridge::follow(&session, |items, available| {
                    tell(Told::HeadphoneMonitor(available));
                    tell(Told::Headphones(items));
                })
                .await;
            }
        };
        let mut last = None;
        let bluetooth = async {
            let followed = bluetooth::follow(bus, begin, |it| {
                if self.headphones.is_some() {
                    let connected = headphones::connected(&it);
                    if last.as_ref() != Some(&connected) {
                        let _ = tx.force_send(connected.clone());
                        last = Some(connected);
                    }
                }
                tell(Told::Bluetooth(it));
            })
            .await;
            followed.map_err(|error| match error {
                fs_bluez::Error::Bus(error) => error,
                _ => zbus::Error::Failure("BlueZ has no adapter".into()),
            })
        };
        let power = zip(until_the_end("the battery", battery), until_the_end("power profiles", profiles));
        let power = zip(power, until_the_end("the light of the keys", keys));
        let networks = zip(until_the_end("networks", network), until_the_end("private networks", tunnels));
        zip(zip(power, networks), zip(until_the_end("Bluetooth", bluetooth), accessories)).await;
    }

    /// Does what is asked, and says what there is to be told of it.
    pub async fn run(&self, ask: Ask) -> Result<Option<Told>, Failure> {
        let bus = async || self.system().await.map_err(failed);
        match ask {
            Ask::Profile(to) => power::set_profile(&bus().await?, to).await.map_err(failed)?,
            Ask::Keys(to) => power::set_keys(&bus().await?, to).await.map_err(failed)?,
            Ask::Wifi(on) => network::set_wireless(&bus().await?, on).await.map_err(failed)?,
            Ask::Scan => network::scan(&bus().await?).await.map_err(failed)?,
            Ask::Join(network, password) => {
                network::join(&bus().await?, &network, password.as_ref().map(|it| it.as_str())).await?
            }
            Ask::Leave(network) => network::leave(&bus().await?, &network).await.map_err(failed)?,
            Ask::Forget(network) => network::forget(&bus().await?, &network).await.map_err(failed)?,
            Ask::Wired(device, on) => network::use_wired(&bus().await?, &device, on).await.map_err(failed)?,
            Ask::Tunnel(tunnel, on) => network::use_tunnel(&bus().await?, &tunnel, on).await.map_err(failed)?,
            Ask::RetryHeadphones => {
                if let Some(control) = &self.headphones {
                    control.retry();
                } else if let Ok(session) = self.session().await {
                    // Opening Bluetooth is also useful outside Dwerg, with no controller.
                    let _ = headphones::bridge::retry(&session).await;
                }
            }
            Ask::Noise(path, mode) => {
                let sent = match &self.headphones {
                    Some(control) => control.set(&path, headphones::Command::Noise(mode)),
                    None => headphones::bridge::set(&self.session().await.map_err(failed)?, &path, mode)
                        .await
                        .map_err(failed)?,
                };
                if !sent {
                    return Err(Failure::Other);
                }
            }
            Ask::HeadphoneSetting(path, setting) => {
                let sent = match &self.headphones {
                    Some(control) => control.set(&path, headphones::Command::Setting(setting)),
                    None => headphones::bridge::configure(&self.session().await.map_err(failed)?, &path, setting)
                        .await
                        .map_err(failed)?,
                };
                if !sent {
                    return Err(Failure::Other);
                }
            }
            Ask::Bluetooth(on) => self.turn_bluetooth(on).await?,
            Ask::Device(device, on) => {
                if !on {
                    if let Some(control) = &self.headphones {
                        control.leave_alone(&device.path);
                    } else if let Ok(session) = self.session().await {
                        let _ = headphones::bridge::leave_alone(&session, &device.path).await;
                    }
                }
                self.control()?.connect(&device, on).await.map_err(refused)?;
            }
            Ask::Discover(on) => self.control()?.look(on).await.map_err(refused)?,
            // The machine of a debug build has no stack to spare for it.
            Ask::Pair(device) => Box::pin(self.control()?.pair(&device)).await?,
            // Before anything else is waited for, since there can be another request after that.
            Ask::Answer(answer) => self.control()?.answer(answer),
            Ask::Remove(device) => self.control()?.remove(&device).await.map_err(refused)?,
            Ask::Airplane(on) => self.switch(radios::Kind::All, on)?,
            Ask::Able => return session::able(&bus().await?).await.map(|able| Some(Told::Able(able))).map_err(failed),
            Ask::Suspend(how) => power_care::sleep(&bus().await?, how).await.map_err(failed)?,
        }
        Ok(None)
    }

    /// Who does not want the session to end like this now.
    pub async fn blockers(&self, end: End) -> Vec<Blocker> {
        session::tell_apps(self.shell(), session::Tells::Asks).await;
        match zip(self.system(), self.session()).await {
            (Ok(system), Ok(user)) => session::blockers(&system, &user, end).await,
            (system, user) => {
                let error = system.err().or(user.err());
                tracing::warn!(
                    "nobody says who holds up the end: {}",
                    error.as_ref().map(bus::name_of).unwrap_or_default()
                );
                Vec::new()
            }
        }
    }

    /// The user takes the question about the end back.
    pub async fn stays(&self) {
        session::tell_apps(self.shell(), session::Tells::Stays).await;
    }

    async fn turn_bluetooth(&self, on: bool) -> Result<(), Failure> {
        // BlueZ cannot turn an adapter on that the kernel holds off.
        if on && let Err(error) = radios::set_off(&self.switches, radios::Kind::Bluetooth, false) {
            tracing::debug!("the switch of Bluetooth stays as it is: {error}");
        }
        self.control()?.turn(on).await.map_err(refused)
    }

    fn control(&self) -> Result<Control, Failure> {
        self.bluetooth.borrow().clone().ok_or(Failure::Other)
    }

    fn switch(&self, kind: radios::Kind, off: bool) -> Result<(), Failure> {
        radios::set_off(&self.switches, kind, off).map_err(|error| {
            tracing::warn!("airplane mode stays as it is: {error}");
            Failure::Other
        })
    }
}

/// Each has a place of its own: one future of them all is larger than the stack of a thread in a debug build.
fn until_the_end<'a>(
    of: &'a str,
    follows: impl Future<Output = zbus::Result<()>> + 'a,
) -> impl Future<Output = ()> + 'a {
    let follows = Box::pin(follows);
    async move {
        if let Err(error) = follows.await {
            tracing::warn!("nothing is known of {of}: {}", bus::name_of(&error));
        }
    }
}

fn failed(error: zbus::Error) -> Failure {
    tracing::warn!("a service does not do what is asked: {}", bus::name_of(&error));
    Failure::Other
}

fn refused(error: fs_bluez::Error) -> Failure {
    // Its text can have the address of a device.
    tracing::warn!("BlueZ does not do what is asked: {}", error.bluez_name().unwrap_or("it says no more"));
    Failure::Other
}

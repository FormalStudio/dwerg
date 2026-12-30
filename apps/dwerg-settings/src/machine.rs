//! What the services of `dwerg-services` say of the networks, Bluetooth and sound, and what the pages ask of them. None of it
//! is in the user's file.

use std::{mem::discriminant, rc::Rc, thread, time::Instant};

use async_channel::{Receiver, Sender};
use async_executor::LocalExecutor;
use dwerg_services::{
    audio::{self, Audio, Command, Device, Event, Playing, Sound, Way, Wish},
    machine::{
        self as services, Ask, Known, Told,
        network::{ConnectionState, DeviceKind, Failure, WifiNetwork},
    },
};

use crate::{News, battery_data};

/// Something for the services.
pub enum Request {
    /// Has the machine do something. What comes of it has this number.
    Ask(u64, Ask),
    /// Has PipeWire do something.
    Sound(Command),
}

/// Follows the services and does what is asked, on a thread of its own, until nobody asks any more.
pub(crate) fn follow(asked: Receiver<Request>, news: Sender<News>) {
    let run = move || {
        let runs = Rc::new(LocalExecutor::new());
        async_io::block_on(runs.run(work(runs.clone(), asked, news)));
    };
    if let Err(error) = thread::Builder::new().name("services".into()).spawn(run) {
        tracing::error!("nothing is known of the machine: {error}");
    }
}

async fn work(runs: Rc<LocalExecutor<'static>>, asked: Receiver<Request>, news: Sender<News>) {
    let (machine, sound) = (services::Machine::default(), Audio::default());
    let (follows, tells) = (machine.clone(), news.clone());
    let (refresh, changed) = async_channel::bounded(1);
    runs.spawn(battery_data::follow(changed, news.clone())).detach();
    let follows = async move {
        follows
            .follow(|told| {
                if let Told::Battery(battery) = &told {
                    _ = refresh.force_send(battery.is_some());
                }
                _ = tells.try_send(News::Told(told));
            })
            .await;
    };
    runs.spawn(follows).detach();
    match audio::socket(|name| std::env::var_os(name)) {
        Some(socket) => {
            let (follows, tells) = (sound.clone(), news.clone());
            let follows = async move {
                let Err(error) = follows.follow(&socket, |event| _ = tells.try_send(News::Sound(event))).await;
                tracing::error!("no sound: {error}");
            };
            runs.spawn(follows).detach();
        }
        None => tracing::warn!("no sound: the session has no XDG_RUNTIME_DIR"),
    }
    while let Ok(request) = asked.recv().await {
        match request {
            // A network can take long to answer, and nothing else waits for it.
            Request::Ask(number, ask) => {
                let (machine, news) = (machine.clone(), news.clone());
                let does = async move { _ = news.try_send(News::Done(number, machine.run(ask).await)) };
                runs.spawn(does).detach();
            }
            Request::Sound(command) => sound.send(command),
        }
    }
}

/// Something with a volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// The device in use.
    Device(Way),
    /// What an app plays, by its number.
    App(u32),
}

/// What is known of the machine.
#[derive(Default)]
pub struct Machine {
    /// What the services have said.
    told: Known,
    /// The same with what is on its way.
    known: Known,
    sound: Sound,
    last: u64,
    /// The last for each thing that nothing has come of yet, without passwords.
    asked: Vec<(u64, Ask)>,
    /// What was not done since the same thing was last asked, and why.
    refused: Vec<(Ask, Failure)>,
    requests: Option<Sender<Request>>,
}

impl Machine {
    /// What is known of the networks, Bluetooth and radios.
    pub fn known(&self) -> &Known {
        &self.known
    }

    /// Whether there is anything for a page of its networks.
    pub fn has_networks(&self) -> bool {
        self.has_wifi() || self.wired().next().is_some() || !self.known.tunnels.is_empty()
    }

    /// Whether there is a device for wireless networks.
    pub fn has_wifi(&self) -> bool {
        self.devices(DeviceKind::Wifi).next().is_some()
    }

    /// The devices for wired networks.
    pub fn wired(&self) -> impl Iterator<Item = &services::network::Device> {
        self.devices(DeviceKind::Wired)
    }

    fn devices(&self, kind: DeviceKind) -> impl Iterator<Item = &services::network::Device> {
        let all = self.known.network.iter().flat_map(|network| &network.devices);
        all.filter(move |device| device.kind == kind && device.managed())
    }

    /// The wireless network with a name.
    pub fn network(&self, name: &str) -> Option<&WifiNetwork> {
        self.known.network.iter().flat_map(|network| &network.networks).find(|network| network.ssid == name)
    }

    /// Whether a network is being joined or left.
    pub fn is_changing(&self, network: &WifiNetwork) -> bool {
        network.state.is_changing() || self.is_asked(|ask| is_of(ask, &network.ssid))
    }

    /// Whether something waits for an answer.
    pub fn is_asked(&self, is_it: impl Fn(&Ask) -> bool) -> bool {
        self.asked.iter().any(|(_, ask)| is_it(ask))
    }

    /// What is wanted of something that waits for an answer, where `to` says what a request wants of it.
    pub fn wanted<T>(&self, to: impl Fn(&Ask) -> Option<T>) -> Option<T> {
        self.asked.iter().find_map(|(_, ask)| to(ask))
    }

    /// Why something was not done.
    pub fn refused(&self, is_it: impl Fn(&Ask) -> bool) -> Option<Failure> {
        self.refused.iter().find(|(ask, _)| is_it(ask)).map(|(_, why)| *why)
    }

    /// Why a network was not joined.
    pub fn not_joined(&self, name: &str) -> Option<Failure> {
        self.refused(|ask| is_of(ask, name))
    }

    /// The network that was not joined for want of its password.
    pub fn wants_password(&self) -> Option<&WifiNetwork> {
        self.refused.iter().find_map(|(ask, why)| match (ask, why) {
            (Ask::Join(network, _), Failure::Password | Failure::WrongPassword) => Some(network),
            _ => None,
        })
    }

    /// Forgets all that was not done.
    pub(crate) fn forget_refused(&mut self) {
        self.refused.clear();
    }

    /// The device in use for one way.
    pub fn device(&self, way: Way) -> Option<Device> {
        self.sound.device(way, Instant::now())
    }

    /// The apps that can be heard.
    pub fn playing(&self) -> Vec<Playing> {
        self.sound.playing(Instant::now())
    }

    /// All that is known of sound.
    pub fn sound(&self) -> &Sound {
        &self.sound
    }

    /// What it asks for from now on comes out of this.
    pub(crate) fn requests(&mut self) -> Receiver<Request> {
        let (requests, asked) = async_channel::unbounded();
        self.requests = Some(requests);
        asked
    }

    fn send(&self, request: Request) {
        if let Some(requests) = &self.requests {
            requests.try_send(request).ok();
        }
    }

    pub(crate) fn hear(&mut self, told: Told) {
        if let Told::Headphones(sets) = &told {
            // Commands and their errors belong to one connection. A later one
            // can reuse its path before a D-Bus reply reaches us.
            let keep = |ask: &Ask| {
                let path = match ask {
                    Ask::Noise(path, mode) => {
                        return sets.iter().any(|set| {
                            &set.path == path && !set.control_held && set.mode.is_some_and(|current| current != *mode)
                        });
                    }
                    Ask::Device(device, false) if self.told.headphones.iter().any(|it| it.path == device.path) => {
                        &device.path
                    }
                    _ => return true,
                };
                sets.iter().any(|set| &set.path == path)
            };
            let outstanding = |ask: &Ask| {
                let Ask::HeadphoneSetting(path, change) = ask else { return keep(ask) };
                let Some(set) = sets.iter().find(|set| &set.path == path) else { return false };
                // The service takes over the progress indicator on its first matching report.
                // Another device's update can arrive before that report.
                use dwerg_services::headphones::Setting;
                let state = set.advanced;
                let reading = match change {
                    Setting::Adaptive(_) => state.adaptive.map(Setting::Adaptive),
                    Setting::Personalised(_) => state.personalised.map(Setting::Personalised),
                    Setting::OneBud(_) => state.one_bud.map(Setting::OneBud),
                };
                !set.control_held
                    && state.pending.is_none()
                    && reading.is_some_and(|value| value != *change)
                    && !(state.unanswered == Some(*change)
                        && self
                            .told
                            .headphones
                            .iter()
                            .find(|old| &old.path == path)
                            .is_none_or(|old| old.advanced.unanswered != state.unanswered))
            };
            self.refused.retain(|(ask, _)| outstanding(ask));
            self.asked.retain(|(_, ask)| outstanding(ask));
        }
        self.told.hear(told.clone());
        self.known.hear(told);
        // It can be older than what is still on its way.
        self.asked.iter().for_each(|(_, ask)| self.known.expect(ask));
    }

    pub(crate) fn hear_sound(&mut self, event: Event) {
        self.sound.hear(event);
    }

    /// Has it done. What is asked for counts from now on, unless it fails.
    pub(crate) fn ask(&mut self, ask: Ask) {
        self.known.expect(&ask);
        self.asked.retain(|(_, other)| !is_same(other, &ask));
        self.refused.retain(|(other, _)| !is_same(other, &ask));
        self.last += 1;
        self.asked.push((self.last, ask.bare()));
        self.send(Request::Ask(self.last, ask));
    }

    pub(crate) fn pairing_changed(&self, number: u64) -> Option<String> {
        self.asked.iter().find_map(|(id, ask)| match ask {
            Ask::Remove(device) | Ask::Pair(device) if *id == number => Some(device.address.to_string()),
            _ => None,
        })
    }

    /// Hears what came of something. Of two for the same thing the later one says how it is.
    pub(crate) fn done(&mut self, number: u64, done: Result<Option<Told>, Failure>) {
        let Some(at) = self.asked.iter().position(|(asked, _)| *asked == number) else { return };
        // D-Bus acceptance only queues a write. The pending snapshot may still be in flight.
        if matches!(self.asked[at].1, Ask::HeadphoneSetting(..)) && matches!(done, Ok(None)) {
            return;
        }
        let (_, ask) = self.asked.remove(at);
        match done {
            Ok(Some(told)) => self.hear(told),
            Ok(None) => self.settle(&ask),
            Err(why) => {
                self.known.give_up(&ask, &self.told);
                self.refused.push((ask, why));
            }
        }
    }

    /// Has what was asked show until the services tell of it, which is a moment after it is done.
    fn settle(&mut self, ask: &Ask) {
        let known = &mut self.known;
        let network = known.network.iter_mut();
        // NetworkManager says that a network is joined, but of the others only that it has begun.
        let (state, on, made) = match ask {
            Ask::Join(to, _) | Ask::Leave(to) => {
                let one = network.flat_map(|network| &mut network.networks).find(|one| one.ssid == to.ssid);
                (one.map(|one| &mut one.state), matches!(ask, Ask::Join(..)), ConnectionState::Connected)
            }
            Ask::Wired(port, on) => {
                let one = network.flat_map(|network| &mut network.devices).find(|one| one.interface == *port);
                (one.map(|one| &mut one.state), *on, ConnectionState::Connecting)
            }
            Ask::Tunnel(to, on) => {
                let one = known.tunnels.iter_mut().find(|one| one.path == to.path);
                (one.map(|one| &mut one.state), *on, ConnectionState::Connecting)
            }
            Ask::Device(to, on) => {
                let one = known.bluetooth.devices.iter_mut().find(|one| one.path == to.path);
                return one.into_iter().for_each(|one| one.connected = *on);
            }
            Ask::Bluetooth(_) => {
                known.bluetooth.turns = false;
                return;
            }
            _ => return,
        };
        // They can have told of it before.
        if let Some(state) = state.filter(|state| is_on(**state) != on) {
            *state = if on { made } else { ConnectionState::Disconnected };
        }
    }

    /// Changes how loud something is, where `most` is the loudest there is.
    pub(crate) fn change(&mut self, voice: Voice, wish: Wish, most: f64) {
        let now = Instant::now();
        let commands = match voice {
            Voice::Device(way) => self.sound.change(way, wish, most, now).map(|(_, commands)| commands),
            Voice::App(id) => Some(self.sound.change_app(id, wish, now)),
        };
        commands.into_iter().flatten().for_each(|command| self.send(Request::Sound(command)));
    }

    /// Has the sound go to a device, or come from it.
    pub(crate) fn use_device(&self, way: Way, id: u32) {
        if let Some(command) = self.sound.use_device(way, id) {
            self.send(Request::Sound(command));
        }
    }
}

/// Whether both are about the same thing. There is one wireless network at a time, but any number of the others.
fn is_same(one: &Ask, other: &Ask) -> bool {
    match (one, other) {
        (Ask::Device(one, _), Ask::Device(other, _)) | (Ask::Remove(one), Ask::Remove(other)) => one.path == other.path,
        (Ask::Noise(one, _), Ask::Noise(other, _))
        | (Ask::HeadphoneSetting(one, _), Ask::HeadphoneSetting(other, _)) => one == other,
        (Ask::Forget(one), Ask::Forget(other)) => one.ssid == other.ssid,
        (Ask::Tunnel(one, _), Ask::Tunnel(other, _)) => one.path == other.path,
        (Ask::Wired(one, _), Ask::Wired(other, _)) => one == other,
        (Ask::Join(..) | Ask::Leave(_), Ask::Join(..) | Ask::Leave(_)) => true,
        _ => discriminant(one) == discriminant(other),
    }
}

/// Whether it is about joining or leaving a network.
fn is_of(ask: &Ask, name: &str) -> bool {
    matches!(ask, Ask::Join(network, _) | Ask::Leave(network) if network.ssid == name)
}

/// Whether something is in use, or is about to be.
pub fn is_on(state: ConnectionState) -> bool {
    matches!(state, ConnectionState::Connected | ConnectionState::Connecting)
}

// The first change is already on the bus. Only the last request for each switch after it matters.
pub(crate) fn enqueue<T>(queue: &mut std::collections::VecDeque<T>, change: T) {
    if let Some(waiting) = queue.iter_mut().skip(1).find(|other| discriminant(*other) == discriminant(&change)) {
        *waiting = change;
    } else {
        queue.push_back(change);
    }
}

pub(crate) struct Changed(bool);

impl dwerg_services::bus::Inbox for Changed {
    fn put(&mut self, _: &zbus::Message) {
        self.0 = true;
    }
}

pub(crate) async fn changes(
    bus: &zbus::Connection,
    service: &str,
    path: &str,
) -> zbus::Result<dwerg_services::bus::Heard<Changed>> {
    let rule =
        zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(service)?.path_namespace(path)?.build();
    dwerg_services::bus::hear(bus, [rule], Changed(false)).await
}

pub(crate) fn listen<T: 'static>(
    weak: nd::prelude::WeakEntity<T>,
    mut changes: dwerg_services::bus::Heard<Changed>,
    closed: Receiver<()>,
    refresh: fn(&mut T, &mut nd::prelude::Context<T>),
) {
    nd::system::spawn(
        async move {
            futures_lite::future::or(
                async { closed.recv().await.ok() },
                changes.next_of(|dirty| std::mem::take(&mut dirty.0).then_some(())),
            )
            .await?;
            Some((changes, closed))
        },
        move |next, cx| {
            if let Some((changes, closed)) = next {
                let _ = weak.update(cx, |page, cx| {
                    refresh(page, cx);
                    listen(cx.weak_entity(), changes, closed, refresh);
                });
            }
        },
    );
}

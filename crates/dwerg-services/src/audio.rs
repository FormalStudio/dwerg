//! Sound: the devices of PipeWire, how loud they are, and which of them is in use.
//!
//! [`Audio`] is the connection, [`Sound`] what is known from it. Nothing runs while there is no PipeWire: the socket is
//! waited for, not asked for.

use std::{
    cell::RefCell,
    convert::Infallible,
    ffi::OsString,
    io,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use async_io::{Async, Timer};
pub use fs_audio::{AudioState, Command, Defaults, Event, Node, Visual};
use fs_audio::{Graph, LinkState};
use rustix::{
    fd::OwnedFd,
    fs::inotify::{CreateFlags, WatchFlags, add_watch, init},
    io::Errno,
};

/// How long after a change of ours what PipeWire tells of the same device can still be from before it.
const ECHO: Duration = Duration::from_secs(1);

/// Between the end of a connection and the next one.
const PAUSE: Duration = Duration::from_secs(1);

/// A socket has its name a moment before anybody listens to it.
const TRIES: u32 = 10;
const BETWEEN_TRIES: Duration = Duration::from_millis(50);

/// What a device that was silent and muted has when it can be heard again.
const AUDIBLE: f64 = 0.25;

/// Which way the sound goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// To the speakers.
    Out,
    /// From the microphone.
    In,
}

/// How loud a device is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    /// 1 is full. It is what the ear takes for even steps, and more than 1 can distort.
    pub volume: f64,
    /// Whether nothing is heard whatever the volume is.
    pub muted: bool,
}

/// What a key or the wheel wants of a device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    /// Louder by this much, or quieter when it is negative.
    Step(f64),
    /// Muted, or not any more.
    Mute,
}

impl Level {
    /// The level after a wish. None is louder than `most`, unless it was before.
    ///
    /// The first step up from being muted only lets the sound be heard again, and the last one down mutes, as in GNOME.
    pub fn after(self, wish: Wish, most: f64) -> Self {
        let Self { volume, muted } = self;
        let is_silent = volume <= 0.;
        match wish {
            Wish::Step(by) if by > 0. && muted && !is_silent => Self { volume, muted: false },
            Wish::Step(by) if by > 0. => Self { volume: whole(volume + by).min(most.max(volume)), muted: false },
            Wish::Step(by) if volume + by < 0.005 => Self { volume: 0., muted: true },
            Wish::Step(by) => Self { volume: whole(volume + by), muted },
            Wish::Mute if muted && is_silent => Self { volume: AUDIBLE.min(most), muted: false },
            Wish::Mute => Self { volume, muted: !muted },
        }
    }
}

/// Without what many steps leave behind the comma.
fn whole(volume: f64) -> f64 {
    (volume * 1000.).round() / 1000.
}

/// Where the microphones or the cameras are that apps use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// All of them are a part of the machine.
    BuiltIn,
    /// One was plugged in, came over the air, or can not be told.
    Elsewhere,
}

/// The device in use for one way.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// How loud it is.
    pub level: Level,
    /// What it calls itself.
    pub name: String,
    /// Whether it could be another one.
    pub is_one_of_many: bool,
}

/// A level that was asked for, of a node, and when.
type Asked = (u32, Level, Instant);

/// All that is known of sound.
#[derive(Default)]
pub struct Sound {
    graph: Graph,
    asked: [Option<Asked>; 2],
}

impl Sound {
    /// Takes in what PipeWire tells.
    pub fn hear(&mut self, event: Event) {
        self.graph.apply(event);
    }

    /// The device in use, or nothing when there is none.
    pub fn device(&self, way: Way, now: Instant) -> Option<Device> {
        let node = self.node(way)?;
        let others = self.graph.nodes.values().filter(|node| is_device(node, way)).count();
        Some(Device { level: self.level(way, node, now)?, name: node.device_label(), is_one_of_many: others > 1 })
    }

    /// The level that a wish makes of the device in use, which counts from now on, and what PipeWire has to be sent for it.
    pub fn change(&mut self, way: Way, wish: Wish, most: f64, now: Instant) -> Option<(Device, Vec<Command>)> {
        let before = self.device(way, now)?;
        let node = self.node(way)?;
        let (id, volumes) = (node.id, node.audio.as_ref()?.volumes.clone());
        let level = before.level.after(wish, most);
        let volume = (level.volume != before.level.volume)
            .then(|| Command::SetVolumes { node: id, volumes: spread(&volumes, level.volume) });
        let muted = (level.muted != before.level.muted).then_some(Command::SetMuted { node: id, muted: level.muted });
        // What comes back from being muted is never heard at the volume it had.
        let commands = volume.into_iter().chain(muted).collect();
        self.asked[way as usize] = Some((id, level, now));
        Some((Device { level, ..before }, commands))
    }

    /// The microphones that apps record from, if there are any. What an app is linked to says so, as it can say anything of
    /// itself. Only the meters of settings and mixers are believed, which look at a device all the time.
    pub fn microphones(&self) -> Option<Origin> {
        let is_meter = |node: &Node| node.props.get("stream.monitor").is_some_and(|value| value == "true");
        self.origin(|from, to| is_device(from, Way::In) && !to.is_some_and(is_meter))
    }

    /// The cameras that apps have the picture of, if there are any. That of a shared screen is none.
    pub fn cameras(&self) -> Option<Origin> {
        self.origin(|from, _| from.props.get("media.role").is_some_and(|role| role == "Camera"))
    }

    /// Where the devices are that something is taken from, by what is at both ends of a link.
    fn origin(&self, is_taken: impl Fn(&Node, Option<&Node>) -> bool) -> Option<Origin> {
        let active = self.graph.links.values().filter(|link| link.state == LinkState::Active);
        let all = active.filter_map(|link| {
            let from = self.graph.nodes.get(&link.output_node)?;
            is_taken(from, self.graph.nodes.get(&link.input_node)).then(|| hardware(from))
        });
        let all: Vec<_> = all.collect();
        let is_built_in = all.contains(&Some(Origin::BuiltIn)) && !all.contains(&Some(Origin::Elsewhere));
        (!all.is_empty()).then_some(if is_built_in { Origin::BuiltIn } else { Origin::Elsewhere })
    }

    /// What the apps play, by the number of the stream: its node, with the app's properties, and whether sound goes from it
    /// to a device now. One that is paused can stay for as long as its app runs.
    pub fn streams(&self) -> impl Iterator<Item = (&Node, bool)> {
        let is_heard = |id| {
            let mut links = self.graph.links.values();
            links.any(|link| link.output_node == id && link.state == LinkState::Active)
        };
        let streams = self.graph.nodes.values().filter(|node| node.is_stream() && node.node_type.sink);
        streams.map(move |node| (node, is_heard(node.id)))
    }

    fn node(&self, way: Way) -> Option<&Node> {
        match way {
            Way::Out => self.graph.default_sink(),
            Way::In => self.graph.default_source(),
        }
    }

    /// PipeWire answers each change, so while several are on their way it tells of levels that are over.
    fn level(&self, way: Way, node: &Node, now: Instant) -> Option<Level> {
        let audio = node.audio.as_ref().filter(|audio| !audio.volumes.is_empty())?;
        let asked = self.asked[way as usize];
        let ours = asked.filter(|(of, _, at)| *of == node.id && now.saturating_duration_since(*at) < ECHO);
        let theirs = || Level { volume: whole(loudest(&audio.volumes)), muted: audio.muted };
        Some(ours.map_or_else(theirs, |(_, level, _)| level))
    }
}

fn is_device(node: &Node, way: Way) -> bool {
    let kind = match way {
        Way::Out => node.node_type.sink,
        Way::In => node.node_type.source,
    };
    kind && node.is_device()
}

/// Where a device is, or nothing for one that is only software. A filter over the microphone is such a one, and what it
/// takes from the microphone is a link as well.
fn hardware(node: &Node) -> Option<Origin> {
    let api = node.props.get("device.api")?;
    let name = node.props.get("node.name").map_or("", String::as_str);
    // The name has the way to the device, like `alsa_input.usb-` or `v4l2_input.pci-0000_00_14.0-usb-`.
    let is_built_in = !api.starts_with("bluez") && !name.is_empty() && !name.contains("usb");
    Some(if is_built_in { Origin::BuiltIn } else { Origin::Elsewhere })
}

fn loudest(volumes: &[Visual]) -> f64 {
    volumes.iter().map(|volume| volume.as_f64()).fold(0., f64::max)
}

/// The channels with the loudest of them at this volume and the balance between them as it was.
fn spread(volumes: &[Visual], to: f64) -> Vec<Visual> {
    let loudest = loudest(volumes);
    let of = |volume: &Visual| if loudest > 0. { volume.as_f64() / loudest * to } else { to };
    volumes.iter().map(|volume| Visual::from_f64(of(volume))).collect()
}

/// The way to PipeWire. A clone is the same one.
#[derive(Clone, Default)]
pub struct Audio(Rc<RefCell<Option<fs_audio::Audio>>>);

impl Audio {
    /// Sends a command, unless there is nobody to take it.
    pub fn send(&self, command: Command) {
        if let Some(audio) = &*self.0.borrow() {
            audio.send(command);
        }
    }

    /// Tells `hear` everything that PipeWire tells at this socket, across all of its restarts. It only returns when it can
    /// not wait for the socket.
    pub async fn follow(&self, socket: &Path, mut hear: impl FnMut(Event)) -> io::Result<Infallible> {
        let folder = Folder::watch(socket.parent().unwrap_or(Path::new("/")))?;
        loop {
            while !listens(socket).await {
                folder.changed().await?;
            }
            // It asks every two seconds for a server that is not there, so it is there only while one is.
            let (audio, events) = fs_audio::spawn()?;
            self.0.replace(Some(audio));
            while let Ok(event) = events.recv().await {
                let ends = event == Event::Disconnected;
                hear(event);
                if ends {
                    break;
                }
            }
            self.0.take();
            Timer::after(PAUSE).await;
        }
    }
}

/// Where PipeWire listens, from the variables that its own library goes by.
pub fn socket(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let given = |name| variable(name).filter(|value| !value.is_empty());
    let name = PathBuf::from(given("PIPEWIRE_REMOTE").unwrap_or_else(|| "pipewire-0".into()));
    if name.is_absolute() {
        return Some(name);
    }
    let folder = given("PIPEWIRE_RUNTIME_DIR").or_else(|| given("XDG_RUNTIME_DIR"))?;
    Some(Path::new(&folder).join(name))
}

/// Whether somebody is there to answer. systemd listens for a PipeWire that has not started yet, and this starts it.
async fn listens(socket: &Path) -> bool {
    for _ in 0..TRIES {
        match UnixStream::connect(socket) {
            Ok(_) => return true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => Timer::after(BETWEEN_TRIES).await,
        };
    }
    false
}

/// Tells when there is something new in a folder.
struct Folder(Async<OwnedFd>);

impl Folder {
    fn watch(folder: &Path) -> io::Result<Self> {
        let watch = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        add_watch(&watch, folder, WatchFlags::CREATE | WatchFlags::MOVED_TO)?;
        Ok(Self(Async::new(watch)?))
    }

    async fn changed(&self) -> io::Result<()> {
        self.0.readable().await?;
        loop {
            match rustix::io::read(self.0.get_ref(), &mut [0; 4096]) {
                Ok(_) | Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fs_audio::Link;

    use super::*;

    const STEP: f64 = 0.06;

    fn level(volume: f64, muted: bool) -> Level {
        Level { volume, muted }
    }

    fn speakers(volumes: &[f64], muted: bool) -> Event {
        let props = [("node.name", "speakers"), ("media.class", "Audio/Sink"), ("node.description", "Speakers")];
        let mut node = Node::from_props(7, props.map(|(key, value)| (key.into(), value.into())).into());
        let volumes: Vec<_> = volumes.iter().copied().map(Visual::from_f64).collect();
        node.audio = Some(AudioState { channels: vec![0; volumes.len()], volumes, muted });
        Event::Node(node)
    }

    fn sound(volumes: &[f64], muted: bool) -> Sound {
        let mut sound = Sound::default();
        sound.hear(speakers(volumes, muted));
        sound.hear(Event::Defaults(Defaults { sink: "speakers".into(), ..Defaults::default() }));
        sound
    }

    #[test]
    fn a_step_goes_as_far_as_it_may() {
        let after = |volume, muted, by| level(volume, muted).after(Wish::Step(by), 1.);
        assert_eq!(after(0.5, false, STEP), level(0.56, false));
        assert_eq!(after(0.5, false, -STEP), level(0.44, false));
        assert_eq!(after(0.97, false, STEP), level(1., false));
        assert_eq!(after(1.3, false, STEP), level(1.3, false), "something else made it louder than that");
        assert_eq!(after(1.3, false, -STEP), level(1.24, false));
        assert_eq!(level(0.97, false).after(Wish::Step(STEP), 1.5), level(1.03, false));
    }

    #[test]
    fn the_way_through_muted_is_gnomes() {
        let after = |volume, muted, wish| level(volume, muted).after(wish, 1.);
        assert_eq!(after(0.06, false, Wish::Step(-STEP)), level(0., true));
        assert_eq!(after(0., true, Wish::Step(STEP)), level(0.06, false));
        assert_eq!(after(0.5, true, Wish::Step(STEP)), level(0.5, false));
        assert_eq!(after(0.5, true, Wish::Step(-STEP)), level(0.44, true));
        assert_eq!(after(0.5, false, Wish::Mute), level(0.5, true));
        assert_eq!(after(0.5, true, Wish::Mute), level(0.5, false));
        assert_eq!(after(0., true, Wish::Mute), level(0.25, false));
    }

    #[test]
    fn a_change_keeps_the_balance_and_no_channel_gets_louder_than_asked() {
        let mut sound = sound(&[0.8, 0.4], false);
        let (device, commands) = sound.change(Way::Out, Wish::Step(0.2), 1., Instant::now()).unwrap();
        assert_eq!(device.level, level(1., false));
        let [Command::SetVolumes { node: 7, volumes }] = &commands[..] else { panic!("{commands:?}") };
        assert_eq!(volumes, &[Visual::new(1.), Visual::new(0.5)]);
        let mut silent = self::sound(&[0., 0.], true);
        let (_, commands) = silent.change(Way::Out, Wish::Mute, 1., Instant::now()).unwrap();
        let loud = Command::SetVolumes { node: 7, volumes: vec![Visual::new(0.25); 2] };
        assert_eq!(commands, [loud, Command::SetMuted { node: 7, muted: false }]);
    }

    #[test]
    fn an_answer_to_an_older_step_changes_nothing() {
        let mut sound = sound(&[0.5], false);
        let begin = Instant::now();
        let step = |sound: &mut Sound, at| sound.change(Way::Out, Wish::Step(STEP), 1., at).unwrap().0.level.volume;
        assert_eq!([step(&mut sound, begin), step(&mut sound, begin)], [0.56, 0.62]);
        sound.hear(speakers(&[0.56], false));
        assert_eq!(sound.device(Way::Out, begin).unwrap().level.volume, 0.62);
        assert_eq!(step(&mut sound, begin), 0.68);
        // Later it is what somebody else has made of it.
        sound.hear(speakers(&[0.3], false));
        assert_eq!(step(&mut sound, begin + ECHO), 0.36);
    }

    #[test]
    fn a_stream_is_heard_while_a_link_from_it_is_active() {
        let mut sound = sound(&[0.5], false);
        for (id, class) in [(20, "Stream/Output/Audio"), (21, "Stream/Output/Audio"), (22, "Stream/Input/Audio")] {
            let props = [("media.class", class), ("application.process.id", "400")];
            let props = props.map(|(key, value)| (key.into(), value.into())).into();
            sound.hear(Event::Node(Node::from_props(id, props)));
        }
        let link = |output_node, state| Link { id: output_node, output_node, input_node: 7, state, ..Link::default() };
        sound.hear(Event::Link(link(20, LinkState::Active)));
        sound.hear(Event::Link(link(21, LinkState::Paused)));
        let streams = |sound: &Sound| sound.streams().map(|(node, heard)| (node.id, heard)).collect::<Vec<_>>();
        assert_eq!(streams(&sound), [(20, true), (21, false)]);
        sound.hear(Event::Link(link(20, LinkState::Paused)));
        assert_eq!(streams(&sound), [(20, false), (21, false)]);
        assert_eq!(sound.streams().next().unwrap().0.app().pid, Some(400));
    }

    #[test]
    fn a_microphone_is_built_in_only_when_no_other_one_is_used_and_none_is_unknown() {
        let node = |id, props: &[(&str, &str)]| {
            Event::Node(Node::from_props(
                id,
                props.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect(),
            ))
        };
        let source = |id, name, more: &[(&str, &str)]| {
            node(id, &[&[("media.class", "Audio/Source"), ("node.name", name)], more].concat())
        };
        let devices = [
            source(1, "alsa_input.platform-sound.HiFi__Mic__source", &[("device.api", "alsa")]),
            source(2, "alsa_input.usb-Headset-00.mono-fallback", &[("device.api", "alsa")]),
            source(3, "bluez_input.00_11", &[("device.api", "bluez5")]),
            source(4, "filter", &[]),
        ];
        let used_by = |class: &str, microphones: &[u32]| {
            let mut sound = Sound::default();
            devices.iter().cloned().for_each(|device| sound.hear(device));
            sound.hear(node(9, &[("media.class", class)]));
            for id in microphones {
                let link = Link { id: 10 + id, output_node: *id, input_node: 9, ..Link::default() };
                sound.hear(Event::Link(Link { state: LinkState::Active, ..link }));
            }
            sound.microphones()
        };
        let used = |microphones: &[u32]| used_by("Stream/Input/Audio", microphones);
        assert_eq!(used(&[]), None);
        assert_eq!(used(&[1]), Some(Origin::BuiltIn));
        assert_eq!(used(&[1, 4]), Some(Origin::BuiltIn), "a filter over it");
        for class in ["Stream/Output/Audio", "Audio/Sink", "Other", ""] {
            assert_eq!(used_by(class, &[1]), Some(Origin::BuiltIn), "{class:?} records all the same");
        }
        for others in [&[2][..], &[3], &[4], &[1, 2], &[1, 3]] {
            assert_eq!(used(others), Some(Origin::Elsewhere), "{others:?}");
        }
    }

    #[test]
    fn another_device_does_not_have_what_was_asked_of_the_last_one() {
        let mut sound = sound(&[0.5], false);
        let now = Instant::now();
        sound.change(Way::Out, Wish::Step(STEP), 1., now).unwrap();
        let Event::Node(node) = speakers(&[0.2], false) else { unreachable!() };
        let mut props: BTreeMap<_, _> = node.props.clone();
        props.insert("node.name".into(), "headphones".into());
        let mut other = Node { id: 8, ..node };
        other.set_props(props);
        sound.hear(Event::Node(other));
        sound.hear(Event::Defaults(Defaults { sink: "headphones".into(), ..Defaults::default() }));
        assert_eq!(sound.device(Way::Out, now).unwrap().level.volume, 0.2);
        assert_eq!(sound.device(Way::In, now), None);
        assert!(sound.change(Way::In, Wish::Mute, 1., now).is_none());
    }
}

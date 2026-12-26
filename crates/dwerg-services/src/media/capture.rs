//! Listening to what one player plays, for its bars.

use std::{
    io::{self, Cursor},
    sync::{Arc, Mutex, PoisonError, Weak},
    thread,
};

use fs_audio::Node;
use pipewire::{
    channel::{Receiver, Sender, channel},
    context::ContextRc,
    core::PW_ID_CORE,
    keys,
    main_loop::MainLoopRc,
    properties::properties,
    spa::{
        param::{
            ParamType,
            audio::{AudioFormat, AudioInfoRaw, MAX_CHANNELS},
        },
        pod::{Object, Pod, Value, serialize::PodSerializer},
        sys::SPA_AUDIO_CHANNEL_MONO,
        utils::{Direction, SpaTypes},
    },
    stream::{StreamBox, StreamFlags, StreamState},
};

use super::{
    Player,
    spectrum::{BANDS, Heights, RATE, Spectrum},
};
use crate::audio::Sound;

const NAME: &str = "now-playing-spectrum";

/// What is listened to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A stream of an app, by its serial number.
    Stream(u64),
    /// All that goes to the speakers.
    Everything,
}

impl Source {
    /// The stream that a player plays into, if one has its process or its name. One that can be heard goes before one that
    /// can not, and then the one of `before`.
    pub fn of(player: &Player, sound: &Sound, before: Option<&Self>) -> Option<Self> {
        let mut streams: Vec<_> =
            sound.streams().filter_map(|(node, is_heard)| Some((node, is_heard, Self::Stream(node.serial?)))).collect();
        streams.sort_by_key(|(_, is_heard, source)| (!is_heard, Some(source) != before));
        let of_process =
            streams.iter().find(|(node, ..)| player.process().is_some_and(|id| node.app().pid == Some(id)));
        let names = [player.bus_name().split('.').nth(3).unwrap_or_default(), player.name()].map(str::to_lowercase);
        let found = of_process.or_else(|| streams.iter().find(|(node, ..)| is_named(node, &names)));
        found.map(|(.., source)| source.clone())
    }
}

fn is_named(node: &Node, names: &[String]) -> bool {
    let of_node = ["node.name", "application.name", "application.process.binary"].map(|key| node.props.get(key));
    let mut of_node = of_node.into_iter().flatten().map(|name| name.to_lowercase());
    of_node.any(|own| names.iter().any(|name| !name.is_empty() && own.contains(name)))
}

/// Something that is listened to until this is dropped.
pub struct Capture {
    heard: Arc<Mutex<Option<Heights>>>,
    end: Sender<()>,
}

impl Capture {
    /// Begins to listen, on a thread of its own.
    pub fn start(source: &Source) -> io::Result<Self> {
        let heard = Arc::new(Mutex::new(Some([0.; BANDS])));
        let (end, ends) = channel();
        let (tells, source) = (Arc::downgrade(&heard), source.clone());
        thread::Builder::new().name("spectrum".into()).spawn(move || {
            if let Err(error) = run(&source, &tells, ends) {
                tracing::warn!("the bars of what plays do not move: {error}");
            }
            tell(&tells, None);
        })?;
        Ok(Self { heard, end })
    }

    /// How high the bars are for what was heard last, or nothing when there is no more to hear.
    pub fn heard(&self) -> Option<Heights> {
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // It fails when the thread has ended by itself.
        self.end.send(()).ok();
    }
}

/// What comes after the capture was dropped has nobody to go to.
fn tell(to: &Weak<Mutex<Option<Heights>>>, heights: Option<Heights>) {
    if let Some(heard) = to.upgrade() {
        *heard.lock().unwrap_or_else(PoisonError::into_inner) = heights;
    }
}

fn run(source: &Source, tells: &Weak<Mutex<Option<Heights>>>, ends: Receiver<()>) -> Result<(), pipewire::Error> {
    let main = MainLoopRc::new(None)?;
    let core = ContextRc::new(&main, None)?.connect_rc(None)?;
    let quit = || {
        let main = main.downgrade();
        move || main.upgrade().iter().for_each(|main| main.quit())
    };
    let quits = quit();
    let _ends = ends.attach(main.loop_(), move |()| quits());
    let quits = quit();
    let of_core = move |id, _, _, _: &str| {
        if id == PW_ID_CORE {
            quits();
        }
    };
    let _core = core.add_listener_local().error(of_core).register();

    let mut about = properties! {
        *keys::NODE_NAME => NAME,
        *keys::MEDIA_TYPE => "Audio",
        *keys::MEDIA_CATEGORY => "Capture",
        *keys::MEDIA_ROLE => "Music",
        // As an ordinary one it would show that the microphone is in use.
        *keys::MEDIA_CLASS => "Stream/Input/Audio/Internal",
        *keys::NODE_LATENCY => format!("{}/{RATE}", RATE / 50),
        // Without these it would move on to the microphone when the stream ends.
        "node.dont-fallback" => "true",
        "node.dont-reconnect" => "true",
    };
    match source {
        Source::Stream(serial) => about.insert("target.object", serial.to_string()),
        Source::Everything => about.insert(*keys::STREAM_CAPTURE_SINK, "true"),
    }
    let stream = StreamBox::new(&core, NAME, about)?;
    let (mut spectrum, tells, quits) = (Spectrum::default(), tells.clone(), quit());
    let _stream = stream
        .add_local_listener::<()>()
        .state_changed(move |_, (), _, state| {
            if matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                quits();
            }
        })
        .process(move |stream, ()| {
            while let Some(mut buffer) = stream.dequeue_buffer() {
                let Some(data) = buffer.datas_mut().first_mut() else { continue };
                let (from, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let bytes = data.data().and_then(|bytes| bytes.get(from..from.checked_add(size)?)).unwrap_or_default();
                let samples: Vec<_> = bytes.as_chunks().0.iter().map(|sample| f32::from_le_bytes(*sample)).collect();
                if !samples.is_empty() {
                    tell(&tells, Some(spectrum.hear(&samples)));
                }
            }
        })
        .register()?;
    let format = format();
    let mut format = Pod::from_bytes(&format).into_iter().collect::<Vec<_>>();
    stream.connect(Direction::Input, None, StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS, &mut format)?;
    main.run();
    Ok(())
}

/// One channel at the rate of the analysis, which PipeWire makes of whatever the stream has.
fn format() -> Vec<u8> {
    let mut sound = AudioInfoRaw::new();
    sound.set_format(AudioFormat::F32LE);
    sound.set_rate(RATE);
    sound.set_channels(1);
    // All channels go into one that has no side.
    let mut sides = [0; MAX_CHANNELS];
    sides[0] = SPA_AUDIO_CHANNEL_MONO;
    sound.set_position(sides);
    let format = Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: sound.into(),
    };
    let written = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(format));
    written.map(|(bytes, _)| bytes.into_inner()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use fs_audio::{Event, Link, LinkState};

    use super::*;

    fn stream(sound: &mut Sound, id: u32, props: &[(&str, &str)]) {
        let own = [("media.class", "Stream/Output/Audio"), ("object.serial", &format!("{}", id + 100))];
        let props = own.iter().chain(props).map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        sound.hear(Event::Node(Node::from_props(id, props)));
    }

    fn link(sound: &mut Sound, from: u32, state: LinkState) {
        let link = Link { id: from + 50, output_node: from, output_port: 1, input_node: 90, input_port: 2, state };
        sound.hear(Event::Link(link));
    }

    #[test]
    fn a_player_is_found_by_its_process_and_then_by_its_name() {
        let mut player = Player::new("org.mpris.MediaPlayer2.Cider.instance7".into(), Instant::now());
        let mut sound = Sound::default();
        let of = |player: &Player, sound: &Sound| Source::of(player, sound, None);
        stream(&mut sound, 1, &[("application.name", "Firefox"), ("application.process.id", "70")]);
        assert_eq!(of(&player, &sound), None);
        stream(&mut sound, 2, &[("application.process.binary", "cider-bin"), ("application.process.id", "80")]);
        assert_eq!(of(&player, &sound), Some(Source::Stream(102)));
        player.process = Some(70);
        assert_eq!(of(&player, &sound), Some(Source::Stream(101)));

        // What it calls itself counts where the bus says something else.
        let mut other = Player::new("org.mpris.MediaPlayer2.chromium".into(), Instant::now());
        assert_eq!(of(&other, &sound), None);
        other.identity.name = "Firefox".into();
        assert_eq!(of(&other, &sound), Some(Source::Stream(101)));
    }

    #[test]
    fn of_more_than_one_it_is_the_one_that_is_heard_and_then_the_one_before() {
        let player = Player::new("org.mpris.MediaPlayer2.web".into(), Instant::now());
        let mut sound = Sound::default();
        [1, 2].into_iter().for_each(|id| stream(&mut sound, id, &[("node.name", "Web")]));
        let of = |sound: &Sound, before| Source::of(&player, sound, Some(&Source::Stream(before)));
        assert_eq!([101, 102].map(|before| of(&sound, before)), [101, 102].map(|id| Some(Source::Stream(id))));
        link(&mut sound, 2, LinkState::Active);
        assert_eq!(of(&sound, 101), Some(Source::Stream(102)));
        link(&mut sound, 1, LinkState::Active);
        assert_eq!(of(&sound, 101), Some(Source::Stream(101)));
    }
}

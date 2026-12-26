//! An app that plays tones, for tests: `tone <name> <frequency>...`. It goes from one to the next every tenth of a second.
//! Without a frequency it records.

use std::{f32::consts::TAU, io::Cursor};

use pipewire::{
    context::ContextRc,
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
    stream::{StreamBox, StreamFlags},
};

const RATE: u32 = 48_000;

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn main() -> Result<(), pipewire::Error> {
    let mut arguments = std::env::args().skip(1);
    let name = arguments.next().expect("a name");
    let tones: Vec<f32> = arguments.map(|tone| tone.parse().expect("a frequency")).collect();
    let main = MainLoopRc::new(None)?;
    let core = ContextRc::new(&main, None)?.connect_rc(None)?;
    let about = properties! {
        *keys::NODE_NAME => &*name,
        *keys::MEDIA_TYPE => "Audio",
        *keys::MEDIA_CATEGORY => if tones.is_empty() { "Capture" } else { "Playback" },
        *keys::MEDIA_ROLE => "Music",
        *keys::NODE_LATENCY => "1024/48000",
    };
    let stream = StreamBox::new(&core, &name, about)?;
    let way = if tones.is_empty() { Direction::Input } else { Direction::Output };
    let (mut at, mut turn) = (0_usize, 0_f32);
    let _stream = stream
        .add_local_listener::<()>()
        .process(move |stream, ()| {
            let Some(mut buffer) = stream.dequeue_buffer().filter(|_| !tones.is_empty()) else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let samples = data.data().unwrap_or_default().as_chunks_mut().0;
            let count = samples.len();
            for sample in samples {
                turn = (turn + tones[at / (RATE as usize / 10) % tones.len()] / RATE as f32).fract();
                *sample = (0.5 * (TAU * turn).sin()).to_le_bytes();
                at += 1;
            }
            let chunk = data.chunk_mut();
            (*chunk.offset_mut(), *chunk.stride_mut(), *chunk.size_mut()) = (0, 4, count as u32 * 4);
        })
        .register()?;
    let mut sound = AudioInfoRaw::new();
    sound.set_format(AudioFormat::F32LE);
    sound.set_rate(RATE);
    sound.set_channels(1);
    let mut sides = [0; MAX_CHANNELS];
    sides[0] = SPA_AUDIO_CHANNEL_MONO;
    sound.set_position(sides);
    let format = Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: sound.into(),
    });
    let format = PodSerializer::serialize(Cursor::new(Vec::new()), &format).expect("a format").0.into_inner();
    let mut format = [Pod::from_bytes(&format).expect("a format")];
    stream.connect(way, None, StreamFlags::MAP_BUFFERS, &mut format)?;
    main.run();
    Ok(())
}

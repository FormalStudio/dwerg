//! What a cast and its reader agree on, in PipeWire's words.

use std::{io::Cursor, time::Duration};

use pipewire::spa::{
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        format_utils,
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{ChoiceValue, Object, Pod, Property, Value, serialize::PodSerializer},
    sys,
    utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes},
};

/// The pictures a second that an app gets when it asks for no number.
const RATE: u32 = 60;
/// The most that it can ask for.
const MOST: u32 = 1000;

/// The rectangles of what is different that are told apart. A picture with more is told as one.
pub(super) const RECTANGLES: usize = 16;
/// The longest side of the pointer that is told of. It is larger than any theme has it.
pub(super) const POINTER: u32 = 256;

pub(super) const BYTES: u32 = 4;

/// What was agreed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub size: (u32, u32),
    /// Whether the fourth byte says how much is seen through.
    pub alpha: bool,
    /// The time between two pictures at least.
    pub every: Duration,
}

impl Format {
    /// None for what is no format of ours.
    pub fn read(pod: &Pod) -> Option<Self> {
        if format_utils::parse_format(pod).ok()? != (MediaType::Video, MediaSubtype::Raw) {
            return None;
        }
        let mut info = VideoInfoRaw::new();
        info.parse(pod).ok()?;
        let most = info.max_framerate();
        let most = if most.num == 0 || most.denom == 0 { Fraction { num: RATE, denom: 1 } } else { most };
        let every = Duration::from_secs_f64(f64::from(most.denom) / f64::from(most.num));
        let size = (info.size().width, info.size().height);
        Some(Self { size, alpha: info.format() == VideoFormat::BGRA, every })
    }

    pub fn stride(&self) -> u32 {
        self.size.0 * BYTES
    }

    pub fn bytes(&self) -> u32 {
        self.stride() * self.size.1
    }
}

/// The formats that there are for pictures of a size.
pub(super) fn offer(size: (u32, u32)) -> Vec<u8> {
    let (width, height) = size;
    let id = |format: VideoFormat| Id(format.as_raw());
    let formats = ChoiceEnum::Enum {
        default: id(VideoFormat::BGRx),
        alternatives: vec![id(VideoFormat::BGRx), id(VideoFormat::BGRA)],
    };
    let rate = |num| Fraction { num, denom: 1 };
    let rates = ChoiceEnum::Range { default: rate(RATE), min: rate(1), max: rate(MOST) };
    let of = |key: FormatProperties, value| Property::new(key.as_raw(), value);
    write(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: vec![
            of(FormatProperties::MediaType, Value::Id(Id(MediaType::Video.as_raw()))),
            of(FormatProperties::MediaSubtype, Value::Id(Id(MediaSubtype::Raw.as_raw()))),
            of(FormatProperties::VideoFormat, Value::Choice(ChoiceValue::Id(one_of(formats)))),
            of(FormatProperties::VideoSize, Value::Rectangle(Rectangle { width, height })),
            // A picture comes when something changed, so there is no rate that they have.
            of(FormatProperties::VideoFramerate, Value::Fraction(rate(0))),
            of(FormatProperties::VideoMaxFramerate, Value::Choice(ChoiceValue::Fraction(one_of(rates)))),
        ],
    })
}

/// The buffers for a format, and what comes with each picture.
pub(super) fn buffers(format: Format, pointer: bool) -> Vec<Vec<u8>> {
    let int = |key, value: u32| Property::new(key, Value::Int(value.cast_signed()));
    let choice = |key, choice| Property::new(key, Value::Choice(ChoiceValue::Int(one_of(choice))));
    let memory = 1 << sys::SPA_DATA_MemFd;
    let buffers = Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![
            // One is filled, one is read and one is on its way. The pointer can need another beside a picture that waits.
            choice(sys::SPA_PARAM_BUFFERS_buffers, ChoiceEnum::Range { default: 4, min: 2, max: 8 }),
            int(sys::SPA_PARAM_BUFFERS_blocks, 1),
            int(sys::SPA_PARAM_BUFFERS_size, format.bytes()),
            int(sys::SPA_PARAM_BUFFERS_stride, format.stride()),
            choice(sys::SPA_PARAM_BUFFERS_dataType, ChoiceEnum::Flags { default: memory, flags: vec![memory] }),
        ],
    };
    let region = size_of::<sys::spa_meta_region>();
    let mut all = vec![
        write(buffers),
        meta(sys::SPA_META_Header, size_of::<sys::spa_meta_header>()),
        meta(sys::SPA_META_VideoDamage, region * RECTANGLES),
    ];
    if pointer {
        all.push(meta(sys::SPA_META_Cursor, pointer_bytes(POINTER)));
    }
    all
}

/// The bytes that a pointer of such a side takes with its picture.
const fn pointer_bytes(side: u32) -> usize {
    size_of::<sys::spa_meta_cursor>() + size_of::<sys::spa_meta_bitmap>() + (side * side * BYTES) as usize
}

fn meta(kind: u32, bytes: usize) -> Vec<u8> {
    write(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(sys::SPA_PARAM_META_type, Value::Id(Id(kind))),
            Property::new(sys::SPA_PARAM_META_size, Value::Int(bytes as i32)),
        ],
    })
}

fn one_of<T: pipewire::spa::pod::CanonicalFixedSizedPod>(values: ChoiceEnum<T>) -> Choice<T> {
    Choice(ChoiceFlags::empty(), values)
}

fn write(object: Object) -> Vec<u8> {
    let written = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object));
    written.map(|(bytes, _)| bytes.into_inner()).unwrap_or_default()
}

/// Calls something with written objects as PipeWire takes them.
pub(super) fn with_pods<T>(written: &[Vec<u8>], call: impl FnOnce(&mut [&Pod]) -> T) -> T {
    call(&mut written.iter().filter_map(|bytes| Pod::from_bytes(bytes)).collect::<Vec<_>>())
}

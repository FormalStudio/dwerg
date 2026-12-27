//! What a cast and its reader agree on, in PipeWire's words.

use std::{io::Cursor, slice, time::Duration};

use pipewire::spa::{
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        format_utils,
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{
        ChoiceValue, Object, Pod, Property, PropertyFlags, Value, deserialize::PodDeserializer,
        serialize::PodSerializer,
    },
    sys,
    utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes},
};

use super::gpu::{Layouts, code};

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub size: (u32, u32),
    /// Whether the fourth byte says how much is seen through.
    pub alpha: bool,
    /// The time between two pictures at least.
    pub every: Duration,
    /// How the pixels can lie in memory of the GPU. None is for memory that both sides have.
    pub modifiers: Vec<u64>,
    /// Whether one of those is still to be chosen.
    pub is_open: bool,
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
        let (modifiers, is_open) = modifiers(pod);
        Some(Self { size, alpha: info.format() == VideoFormat::BGRA, every, modifiers, is_open })
    }

    pub fn stride(&self) -> u32 {
        self.size.0 * BYTES
    }

    pub fn bytes(&self) -> u32 {
        self.stride() * self.size.1
    }
}

/// The layouts that a format has and whether one of them is to be chosen.
fn modifiers(pod: &Pod) -> (Vec<u64>, bool) {
    let Ok((_, Value::Object(object))) = PodDeserializer::deserialize_any_from(pod.as_bytes()) else {
        return (Vec::new(), false);
    };
    let is_it = |property: &Property| property.key == FormatProperties::VideoModifier.as_raw();
    let Some(property) = object.properties.into_iter().find(is_it) else { return (Vec::new(), false) };
    let all = match property.value {
        Value::Long(one) => vec![one],
        Value::Choice(ChoiceValue::Long(Choice(_, ChoiceEnum::None(one)))) => vec![one],
        Value::Choice(ChoiceValue::Long(Choice(_, ChoiceEnum::Enum { default, mut alternatives }))) => {
            if !alternatives.contains(&default) {
                alternatives.push(default);
            }
            alternatives
        }
        _ => Vec::new(),
    };
    let is_open = property.flags.contains(PropertyFlags::DONT_FIXATE);
    (all.into_iter().map(i64::cast_unsigned).collect(), is_open)
}

/// The formats that there are for pictures of a size, the best ones first: the one that was chosen, those in memory of the
/// GPU and those in memory that both sides have.
pub(super) fn offers(size: (u32, u32), chosen: Option<(bool, u64)>, gpu: Option<&Layouts>) -> Vec<Vec<u8>> {
    let of = |alpha| if alpha { VideoFormat::BGRA } else { VideoFormat::BGRx };
    let chosen = chosen.map(|(alpha, modifier)| offer(size, &[of(alpha)], slice::from_ref(&modifier), true));
    let open = [false, true].into_iter().filter_map(|alpha| {
        let (_, modifiers) = gpu?.formats.iter().find(|(is, _)| *is == code(alpha) as u32)?;
        Some(offer(size, &[of(alpha)], modifiers, false))
    });
    let shared = offer(size, &[VideoFormat::BGRx, VideoFormat::BGRA], &[], false);
    chosen.into_iter().chain(open).chain([shared]).collect()
}

fn offer((width, height): (u32, u32), formats: &[VideoFormat], modifiers: &[u64], is_chosen: bool) -> Vec<u8> {
    let formats: Vec<_> = formats.iter().map(|format| Id(format.as_raw())).collect();
    let formats = ChoiceEnum::Enum { default: formats[0], alternatives: formats };
    let rate = |num| Fraction { num, denom: 1 };
    let rates = ChoiceEnum::Range { default: rate(RATE), min: rate(1), max: rate(MOST) };
    let of = |key: FormatProperties, value| Property::new(key.as_raw(), value);
    let mut properties = vec![
        of(FormatProperties::MediaType, Value::Id(Id(MediaType::Video.as_raw()))),
        of(FormatProperties::MediaSubtype, Value::Id(Id(MediaSubtype::Raw.as_raw()))),
        of(FormatProperties::VideoFormat, Value::Choice(ChoiceValue::Id(one_of(formats)))),
        of(FormatProperties::VideoSize, Value::Rectangle(Rectangle { width, height })),
        // A picture comes when something changed, so there is no rate that they have.
        of(FormatProperties::VideoFramerate, Value::Fraction(rate(0))),
        of(FormatProperties::VideoMaxFramerate, Value::Choice(ChoiceValue::Fraction(one_of(rates)))),
    ];
    if let Some(first) = modifiers.first() {
        let all = modifiers.iter().copied().map(u64::cast_signed).collect();
        let layouts = ChoiceEnum::Enum { default: first.cast_signed(), alternatives: all };
        // A reader that knows no layouts passes over this one, and which of them is right only the driver knows.
        let (flags, value) = match is_chosen {
            true => (PropertyFlags::MANDATORY, Value::Long(first.cast_signed())),
            false => (
                PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE,
                Value::Choice(ChoiceValue::Long(one_of(layouts))),
            ),
        };
        properties.push(Property { key: FormatProperties::VideoModifier.as_raw(), flags, value });
    }
    write(Object { type_: SpaTypes::ObjectParamFormat.as_raw(), id: ParamType::EnumFormat.as_raw(), properties })
}

/// The buffers for a format, in so many parts, and what comes with each picture.
pub(super) fn buffers(format: &Format, planes: u32, pointer: bool) -> Vec<Vec<u8>> {
    let int = |key, value: u32| Property::new(key, Value::Int(value.cast_signed()));
    let choice = |key, choice| Property::new(key, Value::Choice(ChoiceValue::Int(one_of(choice))));
    let is_shared = format.modifiers.is_empty();
    let memory = 1 << if is_shared { sys::SPA_DATA_MemFd } else { sys::SPA_DATA_DmaBuf };
    let mut properties = vec![
        // One is filled, one is read and one is on its way. The pointer can need another beside a picture that waits.
        choice(sys::SPA_PARAM_BUFFERS_buffers, ChoiceEnum::Range { default: 4, min: 2, max: 8 }),
        int(sys::SPA_PARAM_BUFFERS_blocks, planes),
        choice(sys::SPA_PARAM_BUFFERS_dataType, ChoiceEnum::Flags { default: memory, flags: vec![memory] }),
    ];
    // Those of the GPU are as the driver makes them.
    if is_shared {
        properties.push(int(sys::SPA_PARAM_BUFFERS_size, format.bytes()));
        properties.push(int(sys::SPA_PARAM_BUFFERS_stride, format.stride()));
    }
    let buffers = Object { type_: SpaTypes::ObjectParamBuffers.as_raw(), id: ParamType::Buffers.as_raw(), properties };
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

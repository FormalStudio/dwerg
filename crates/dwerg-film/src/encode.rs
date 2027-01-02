//! Who makes H.264 of the pictures.

use std::{fmt, fs, sync::mpsc::Sender};

use anyhow::{Context as _, Result, ensure};
use openh264::{
    OpenH264API,
    encoder::{BitRate, Complexity, FrameRate, FrameType, IntraFramePeriod, RateControlMode, UsageType, VuiConfig},
    formats::YUVSlices,
};
use openh264_sys2::{ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, SEncParamExt, SM_FIXEDSLCNUM_SLICE};

use crate::{
    Heard, RATE,
    child::Child,
    picture::{Part, Picture},
};

/// Decoding can begin again after so many pictures. They are counted and not timed: this is how many a player has to decode
/// to get anywhere.
pub(crate) const KEYS: u32 = RATE * 4;

/// How coarse a picture is, of 51. It looks like the original, and text stays sharp.
pub(crate) const COARSE: i32 = 22;

/// The sides that OpenH264 takes at most, the longer one first.
const MOST: (usize, usize) = (3840, 2160);

pub(crate) enum Kind {
    /// The video engine of a GPU of AMD's or Intel's, at this path.
    Vaapi(String),
    Nvenc,
    OpenH264,
    /// Takes more of the processor than OpenH264, and any size.
    X264,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vaapi(path) => write!(f, "VA-API on {path}"),
            Self::Nvenc => f.write_str("NVENC"),
            Self::OpenH264 => f.write_str("OpenH264"),
            Self::X264 => f.write_str("x264"),
        }
    }
}

impl Kind {
    /// Those that this machine may have for a size, the best one first.
    pub fn all((width, height): (usize, usize)) -> Vec<Self> {
        let nodes = fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
        let drivers = nodes.filter_map(|node| {
            let name = node.file_name().into_string().ok().filter(|name| name.starts_with("renderD"))?;
            let driver = fs::read_link(node.path().join("device/driver")).ok()?;
            Some((name, driver.file_name()?.to_str()?.to_owned()))
        });
        let mut kinds = Self::with(&drivers.collect::<Vec<_>>());
        let is_small = width.max(height) <= MOST.0 && width.min(height) <= MOST.1;
        kinds.push(if is_small { Self::OpenH264 } else { Self::X264 });
        kinds
    }

    /// Those of the GPUs. The one of a processor comes first, since the other may sleep.
    fn with(drivers: &[(String, String)]) -> Vec<Self> {
        let of = |names: &'static [&str]| drivers.iter().filter(|(_, driver)| names.contains(&driver.as_str()));
        let vaapi = of(&["amdgpu", "i915", "xe"]).map(|(node, _)| Self::Vaapi(format!("/dev/dri/{node}")));
        vaapi.chain(of(&["nvidia"]).take(1).map(|_| Self::Nvenc)).collect()
    }
}

pub(crate) enum Encoder {
    Software(Box<Software>),
    Child(Child),
}

impl Encoder {
    /// Packets of another program come to `tell`.
    pub fn new(kind: &Kind, size: (usize, usize), tell: &Sender<Heard>) -> Result<Self> {
        Ok(match kind {
            Kind::OpenH264 => Self::Software(Box::new(Software::new(size)?)),
            _ => Self::Child(Child::new(kind, size, tell)?),
        })
    }
}

/// OpenH264. Made for video calls, it takes a third of what x264 does at the same size of the file.
pub(crate) struct Software(openh264::encoder::Encoder);

impl Software {
    fn new((width, height): (usize, usize)) -> Result<Self> {
        // A thread for each, and for a small picture none is worth it.
        let slices = (height / 256).clamp(1, 4) as u16;
        // Its mode for screens is three times slower, and that is only worth it at a low bit rate.
        let config = openh264::encoder::EncoderConfig::new()
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Off)
            .complexity(Complexity::Low)
            .max_frame_rate(FrameRate::from_hz(RATE as f32))
            .bitrate(BitRate::from_bps(40_000_000))
            .skip_frames(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .scene_change_detect(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(KEYS))
            .vui(VuiConfig::bt709())
            .num_threads(slices);
        let mut encoder = openh264::encoder::Encoder::with_api_config(OpenH264API::from_source(), config)?;
        // The wrapper has no word for what follows, and there is an encoder behind it only after the first picture.
        let black = Picture::new(Part::whole((width, height)));
        encoder.encode(&planes(&black))?;
        let mut all = SEncParamExt::default();
        // SAFETY: the option takes and gives exactly this structure, and both calls only read or write it.
        let answers = unsafe {
            let raw = encoder.raw_api();
            let read = raw.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut all).cast());
            let layer = &mut all.sSpatialLayers[0];
            layer.iDLayerQp = COARSE;
            if slices > 1 {
                layer.sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
                layer.sSliceArgument.uiSliceNum = slices.into();
            }
            [read, raw.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut all).cast())]
        };
        ensure!(answers == [0, 0], "OpenH264 does not take its parameters: {answers:?}");
        encoder.force_intra_frame();
        Ok(Self(encoder))
    }

    pub fn encode(&mut self, picture: &Picture) -> Result<(Vec<u8>, bool)> {
        let stream = self.0.encode(&planes(picture)).context("OpenH264 takes no picture")?;
        Ok((stream.to_vec(), matches!(stream.frame_type(), FrameType::IDR | FrameType::I)))
    }
}

fn planes(picture: &Picture) -> YUVSlices<'_> {
    let [bright, blue, red] = &picture.planes;
    let (width, _) = picture.size;
    YUVSlices::new((bright, blue, red), picture.size, (width, width / 2, width / 2))
}

#[cfg(test)]
mod tests {
    use openh264::{decoder::Decoder, formats::YUVSource};

    use super::*;
    use crate::{capture::Shot, h264};

    fn bar(size: (usize, usize), at: usize) -> Picture {
        let mut pixels = [60, 90, 120, 0].repeat(size.0 * size.1);
        for row in pixels.chunks_exact_mut(size.0 * 4) {
            row[at * 4..(at + 10) * 4].fill(230);
        }
        let mut picture = Picture::new(Part::whole(size));
        picture.take(&Shot::of(&pixels, size, Part::whole(size), Part::whole(size)));
        picture
    }

    #[test]
    fn what_was_encoded_is_what_is_decoded() {
        for size in [(16, 16), (320, 200), (1280, 720)] {
            let mut encoder = Software::new(size).unwrap();
            let mut decoder = Decoder::new().unwrap();
            for step in 0..5 {
                let picture = bar(size, step);
                let (packet, is_key) = encoder.encode(&picture).unwrap();
                assert_eq!(is_key, step == 0);
                let kinds: Vec<_> = h264::units(&packet).map(h264::kind).collect();
                assert_eq!(kinds.contains(&h264::SEQUENCE) && kinds.contains(&h264::PICTURE), is_key, "{kinds:?}");
                let shown = decoder.decode(&packet).unwrap().expect("no picture comes at once");
                assert_eq!(shown.dimensions(), size);
                let rows = shown.y().chunks(shown.strides().0).zip(picture.planes[0].chunks(size.0));
                let far = rows.flat_map(|(shown, wanted)| shown.iter().zip(wanted).map(|(a, b)| a.abs_diff(*b)));
                let squares: u64 = far.map(|far| u64::from(far).pow(2)).sum();
                let mean = squares as f64 / (size.0 * size.1) as f64;
                // 38 dB, where the eye sees no difference any more.
                assert!(mean < 10., "the picture is {mean} off at {size:?}");
            }
        }
    }

    #[test]
    fn a_gpu_is_asked_only_where_its_driver_has_an_encoder() {
        let with = |drivers: &[(&str, &str)]| {
            let drivers: Vec<_> = drivers.iter().map(|(node, driver)| ((*node).into(), (*driver).into())).collect();
            Kind::with(&drivers).iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        assert!(with(&[("renderD128", "asahi")]).is_empty());
        assert_eq!(
            with(&[("renderD128", "nvidia"), ("renderD129", "amdgpu")]),
            ["VA-API on /dev/dri/renderD129", "NVENC"]
        );
    }

    #[test]
    fn a_picture_that_is_too_large_for_openh264_goes_to_x264() {
        let last = |size| Kind::all(size).pop().unwrap().to_string();
        assert_eq!(last((3840, 2160)), "OpenH264");
        assert_eq!(last((2160, 3840)), "OpenH264");
        assert_eq!(last((5120, 2880)), "x264");
    }
}

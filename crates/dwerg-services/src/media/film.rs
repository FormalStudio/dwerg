//! The pictures of a moving cover, one for each time it is asked for one.
//!
//! The bar shows a few dozen pixels. To decode the whole video for that takes as much work as for the panel, so a small copy is
//! made once: its pictures as JPEG, each after its length.

use std::{
    collections::VecDeque,
    fs,
    io::{self, Cursor},
    ops::Range,
    path::Path,
    sync::Arc,
    time::Duration,
};

use image::{
    DynamicImage, ImageFormat, RgbaImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};
use openh264::{
    OpenH264API,
    decoder::{DecodedYUV, Decoder, DecoderConfig, Flush},
    formats::YUVSource,
};
use re_mp4::{Mp4, Sample, StsdBoxContent, TrackKind};

/// What a small copy begins with. Another number is another way to write it.
const MAGIC: &[u8; 8] = b"dwergms1";

/// The side of a small copy, and how many pictures a second it has at most.
const SMALL: u32 = 96;
const SMALL_RATE: f64 = 15.;
/// The same for the panel.
const LARGE_RATE: f64 = 30.;

/// What the decoder has before each part.
const BEGINS: [u8; 3] = [0, 0, 1];

const LONGEST: Duration = Duration::from_secs(300);
/// How far a time that is a sum of steps can be from the picture that it is for.
const OFF: Duration = Duration::from_millis(1);

/// Why there is no picture.
#[derive(Debug, thiserror::Error)]
pub enum NoPicture {
    /// The file can not be read.
    #[error("{0}")]
    Read(#[from] io::Error),
    /// It is no video as Apple Music has them.
    #[error("it is {0}")]
    Other(&'static str),
    /// It is no mp4.
    #[error("{0}")]
    File(#[from] re_mp4::Error),
    /// The video is broken.
    #[error("{0}")]
    Video(#[from] openh264::Error),
    /// A picture of the small copy is broken.
    #[error("{0}")]
    Small(#[from] image::ImageError),
}

/// A film that begins again after its end.
pub struct Film {
    /// How long it is.
    pub length: Duration,
    /// How long each of its pictures is shown.
    pub step: Duration,
    pictures: Pictures,
}

enum Pictures {
    Video(Box<Video>),
    /// The JPEGs of a small copy.
    Small(Vec<Vec<u8>>),
}

impl Film {
    /// Opens a video. It blocks, as all of this does.
    pub fn open(file: &Path) -> Result<Self, NoPicture> {
        let video = Video::new(fs::read(file)?)?;
        let (count, length) = (video.samples.len(), video.length);
        if length.is_zero() || length > LONGEST {
            return Err(NoPicture::Other("too short or too long"));
        }
        let step = Duration::from_secs_f64((length.as_secs_f64() / count as f64).max(1. / LARGE_RATE));
        Ok(Self { length, step, pictures: Pictures::Video(Box::new(video)) })
    }

    /// Opens the small copy of a video, which is made when there is none.
    pub fn open_small(file: &Path) -> Result<Self, NoPicture> {
        let copy = file.with_extension("small");
        match fs::read(&copy) {
            Ok(bytes) => {
                if let Some(film) = Self::read_small(&bytes) {
                    return Ok(film);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mut large = Self::open(file)?;
        let step = large.step.max(Duration::from_secs_f64(1. / SMALL_RATE));
        let count = (large.length.as_secs_f64() / step.as_secs_f64()).round().max(1.) as u32;
        // They fill the length to its end, so that it does not halt where it begins again.
        let step = large.length / count;
        let mut bytes = MAGIC.to_vec();
        bytes.extend((step.as_nanos() as u32).to_le_bytes());
        let mut pictures = Vec::new();
        for i in 0..count {
            let picture = imageops::resize(&*large.at(step * i)?, SMALL, SMALL, FilterType::Triangle);
            let mut jpeg = Vec::new();
            let plain = DynamicImage::from(picture).into_rgb8();
            JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&plain)?;
            bytes.extend((jpeg.len() as u32).to_le_bytes());
            bytes.extend(&jpeg);
            pictures.push(jpeg);
        }
        super::apple::write(&copy, &bytes)?;
        Ok(Self { length: large.length, step, pictures: Pictures::Small(pictures) })
    }

    fn read_small(bytes: &[u8]) -> Option<Self> {
        let (step, mut rest) = number(bytes.strip_prefix(MAGIC)?)?;
        let step = Duration::from_nanos(step.into());
        let mut pictures = Vec::new();
        while !rest.is_empty() {
            let (size, after) = number(rest)?;
            let (picture, after) = after.split_at_checked(size as usize)?;
            pictures.push(picture.to_vec());
            rest = after;
        }
        let length = step * u32::try_from(pictures.len()).ok()?;
        (!length.is_zero()).then_some(Self { length, step, pictures: Pictures::Small(pictures) })
    }

    /// The picture at a time, which is the last one from its length on. The next one is cheap. Another one has the video
    /// decoded from the last place before it where that can begin. The memory of one that nobody has any more is taken for a
    /// later one.
    pub fn at(&mut self, time: Duration) -> Result<Arc<RgbaImage>, NoPicture> {
        match &mut self.pictures {
            Pictures::Video(video) => video.at(time),
            Pictures::Small(pictures) => {
                let i = (time.as_nanos() / self.step.as_nanos().max(1)) as usize;
                let jpeg = &pictures[i.min(pictures.len() - 1)];
                Ok(image::load(Cursor::new(jpeg), ImageFormat::Jpeg)?.into_rgba8().into())
            }
        }
    }
}

/// A number, and what comes after it.
fn number(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (number, rest) = bytes.split_first_chunk()?;
    Some((u32::from_le_bytes(*number), rest))
}

struct Video {
    bytes: Vec<u8>,
    /// Where each picture is in it, in the order in which they are decoded. Those from which that can begin are in `starts`. All
    /// before one of them are shown before it too.
    samples: Vec<Range<usize>>,
    starts: Vec<usize>,
    /// When each picture is shown, in the order in which they are shown.
    times: Vec<Duration>,
    length: Duration,
    /// What a decoder needs before the first of them, and whether it has that.
    head: Vec<u8>,
    is_new: bool,
    /// Of how many bytes the length before each part of a sample is.
    lengths: usize,
    decoder: Decoder,
    /// The next sample for the decoder, and how many pictures have come out.
    next: usize,
    given: usize,
    /// The pictures at the end of the video, which come all at once, and whether they have.
    last: VecDeque<RgbaImage>,
    is_over: bool,
    /// The one asked for last, by its number, and the one before it.
    shown: Option<(usize, Arc<RgbaImage>)>,
    before: Option<Arc<RgbaImage>>,
}

impl Video {
    fn new(bytes: Vec<u8>) -> Result<Self, NoPicture> {
        let mp4 = Mp4::read_bytes(&bytes)?;
        let track = mp4.tracks().values().find(|track| track.kind == Some(TrackKind::Video));
        let track = track.ok_or(NoPicture::Other("without a picture"))?;
        let StsdBoxContent::Avc1(about) = &track.trak(&mp4).mdia.minf.stbl.stsd.contents else {
            return Err(NoPicture::Other("no H.264"));
        };
        let mut head = Vec::new();
        for part in about.avcc.sequence_parameter_sets.iter().chain(&about.avcc.picture_parameter_sets) {
            head.extend(BEGINS);
            head.extend(&part.bytes);
        }
        let scale = track.timescale.max(1) as f64;
        let time = |units: f64| Duration::try_from_secs_f64((units / scale).max(0.)).unwrap_or_default();
        // In the file it is a number with a sign, which the reader takes for one without.
        let shift = |sample: &Sample| (sample.composition_timestamp - sample.decode_timestamp) as i32;
        let mut times: Vec<_> =
            track.samples.iter().map(|sample| sample.decode_timestamp + i64::from(shift(sample))).collect();
        times.sort_unstable();
        // Those of Apple Music begin at 10 s.
        let (Some(first), Some(last)) = (times.first().copied(), times.last().copied()) else {
            return Err(NoPicture::Other("a video without a picture"));
        };
        let times: Vec<_> = times.into_iter().map(|at| time((at - first) as f64)).collect();
        // The last one is shown as long as the others are on average.
        let length = time((last - first) as f64 * times.len() as f64 / (times.len() as f64 - 1.).max(1.));
        Ok(Self {
            starts: (0..).zip(&track.samples).filter(|(_, sample)| sample.is_sync).map(|(i, _)| i).collect(),
            samples: track.samples.iter().map(Sample::byte_range).collect(),
            times,
            length,
            head,
            is_new: true,
            lengths: usize::from(about.avcc.length_size_minus_one) + 1,
            decoder: decoder()?,
            next: 0,
            given: 0,
            last: VecDeque::new(),
            is_over: false,
            shown: None,
            before: None,
            bytes,
        })
    }

    fn at(&mut self, time: Duration) -> Result<Arc<RgbaImage>, NoPicture> {
        let wanted = self.times.partition_point(|begins| *begins <= time + OFF).saturating_sub(1);
        if let Some((_, picture)) = self.shown.as_ref().filter(|(number, _)| *number == wanted) {
            return Ok(picture.clone());
        }
        let start = self.starts.iter().copied().take_while(|start| *start <= wanted).last().unwrap_or(0);
        if wanted < self.given || start > self.next {
            self.decoder = decoder()?;
            (self.next, self.given, self.is_over, self.is_new) = (start, start, false, true);
            self.last.clear();
        }
        let picture = loop {
            if self.next == self.samples.len() && !self.is_over {
                self.is_over = true;
                let last = self.decoder.flush_remaining()?;
                self.last = last.iter().filter_map(|picture| square(picture, Vec::new())).collect();
            }
            let number = self.given;
            if self.is_over {
                match self.last.pop_front() {
                    Some(picture) => {
                        self.given += 1;
                        if number == wanted {
                            break Some(picture);
                        }
                    }
                    None => break None,
                }
                continue;
            }
            let packet = self.packet();
            self.next += 1;
            if let Some(picture) = self.decoder.decode(&packet)? {
                self.given += 1;
                if number == wanted {
                    let free = self.before.take().and_then(|before| Arc::try_unwrap(before).ok());
                    break square(&picture, free.map(RgbaImage::into_raw).unwrap_or_default());
                }
            }
        };
        // One that lacks its last pictures halts at its end.
        let picture = picture.map(Arc::new).or_else(|| self.shown.take().map(|(_, picture)| picture));
        let picture = picture.ok_or(NoPicture::Other("a video without a picture"))?;
        self.before = self.shown.replace((wanted, picture.clone())).map(|(_, picture)| picture);
        Ok(picture)
    }

    /// The next sample as the decoder takes it: each part after a mark, in place of its length.
    fn packet(&mut self) -> Vec<u8> {
        let mut packet = if std::mem::take(&mut self.is_new) { self.head.clone() } else { Vec::new() };
        let mut rest = self.bytes.get(self.samples[self.next].clone()).unwrap_or_default();
        while let Some((size, after)) = rest.split_at_checked(self.lengths) {
            let size = size.iter().fold(0, |size, byte| size << 8 | usize::from(*byte));
            let Some((part, after)) = after.split_at_checked(size) else { break };
            packet.extend(BEGINS);
            packet.extend(part);
            rest = after;
        }
        packet
    }
}

/// The middle of a picture. The colours of these videos are BT.709 in the narrow range, and the decoder's own conversion is for
/// another. It is written over other pixels, which are opaque too.
fn square(picture: &DecodedYUV<'_>, mut pixels: Vec<u8>) -> Option<RgbaImage> {
    let ((width, height), strides) = (picture.dimensions(), picture.strides());
    let side = width.min(height);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    pixels.resize(side * side * 4, 255);
    for (y, row) in (top..).zip(pixels.chunks_exact_mut(side * 4)) {
        let bright = picture.y().get(y * strides.0..)?.get(left..left + side)?;
        let [blue, red] = [(picture.u(), strides.1), (picture.v(), strides.2)]
            .map(|(plane, stride)| plane.get(y / 2 * stride + left / 2..));
        // Two pixels beside each other have one colour. The first one of a middle that begins between two has it alone.
        let colours = blue?.iter().zip(red?).flat_map(|colour| [colour; 2]).skip(left % 2);
        for ((pixel, bright), (blue, red)) in row.as_chunks_mut::<4>().0.iter_mut().zip(bright).zip(colours) {
            let bright = 298 * (i32::from(*bright) - 16) + 128;
            let (blue, red) = (i32::from(*blue) - 128, i32::from(*red) - 128);
            let parts = [bright + 459 * red, bright - 55 * blue - 136 * red, bright + 541 * blue];
            for (to, part) in pixel.iter_mut().zip(parts) {
                *to = (part >> 8).clamp(0, 255) as u8;
            }
        }
    }
    RgbaImage::from_raw(side as u32, side as u32, pixels)
}

fn decoder() -> Result<Decoder, openh264::Error> {
    Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new().flush_after_decode(Flush::NoFlush))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 24 pictures of 384 by 256 at 12 a second, of which each is a little lighter than the one before, from 20 to 204 by 8,
    /// with red above them. Decoding can begin at every eighth. It has pictures between others, so they are not decoded in the order in which they are
    /// shown.
    const STEPS: &[u8] = include_bytes!("../../tests/steps.mp4");

    fn steps() -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("steps.mp4");
        fs::write(&file, STEPS).unwrap();
        (folder, file)
    }

    /// Which picture it is.
    #[track_caller]
    fn number(picture: &RgbaImage) -> u32 {
        let [red, green, blue, 255] = picture.get_pixel(picture.width() / 2, picture.height() / 2).0 else { panic!() };
        assert!(red.abs_diff(green) < 6 && green.abs_diff(blue) < 6, "it is grey");
        ((f64::from(green) - 20.) / 8.).round() as u32
    }

    #[test]
    fn each_time_has_its_picture_and_it_begins_again() {
        let (_folder, file) = steps();
        let mut film = Film::open(&file).unwrap();
        assert_eq!(film.length, Duration::from_secs(2));
        assert_eq!(film.step.as_millis(), 83);
        for round in 0..2 {
            for i in 0..24 {
                let picture = film.at(film.step * i + Duration::from_millis(2)).unwrap();
                assert_eq!(picture.dimensions(), (256, 256), "the middle of it");
                assert_eq!(number(&picture), i, "round {round}");
                let [red, green, blue, _] = picture.get_pixel(30, 4).0;
                assert!(red > 240 && green < 12 && blue < 12, "{red} {green} {blue}");
            }
        }
        for (at, is) in [(500, 6), (505, 6), (1900, 22), (100, 1), (9000, 23)] {
            assert_eq!(number(&film.at(Duration::from_millis(at)).unwrap()), is, "at {at} ms");
        }
    }

    #[test]
    fn a_picture_that_nobody_has_gives_its_memory_to_a_later_one() {
        let (_folder, file) = steps();
        let mut film = Film::open(&file).unwrap();
        let mut at = |i| film.at(film.step * i + Duration::from_millis(2)).unwrap();
        let first = at(0);
        let places: Vec<_> = (1..7).map(|i| at(i).as_ptr()).collect();
        assert_eq!(number(&first), 0, "it is still had");
        assert_eq!(places[2..4], places[4..6], "two take turns");
    }

    #[test]
    fn the_small_copy_has_the_same_pictures_and_is_made_once() {
        let (_folder, file) = steps();
        for _ in 0..2 {
            let mut film = Film::open_small(&file).unwrap();
            assert_eq!(film.length.as_millis().div_ceil(10), 200);
            for i in [0, 5, 23, 7] {
                let picture = film.at(film.step * i + Duration::from_millis(1)).unwrap();
                assert_eq!((picture.width(), number(&picture)), (SMALL, i));
            }
            // The next one opens the copy.
            fs::write(&file, "gone").unwrap();
        }
        fs::write(file.with_extension("small"), "dwergms1 cut off").unwrap();
        assert!(Film::open_small(&file).is_err(), "it is made again from the video");
    }

    #[test]
    fn what_is_broken_is_an_error() {
        let (_folder, file) = steps();
        for wrong in [&b""[..], b"no video", &STEPS[..STEPS.len() / 4]] {
            fs::write(&file, wrong).unwrap();
            assert!(Film::open(&file).and_then(|mut film| film.at(Duration::ZERO)).is_err());
        }
    }
}

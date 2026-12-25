//! The wallpaper: decoded and scaled on the worker, once for each size of a display, and faded in over what was there.

mod kept;

use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{OutputId, Rect};
use dwerg_scene::{Blur, Content, ContentId, Node, NodeId, Value};
use dwerg_settings::{Either, Picture};
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageReader, Limits,
    error::{DecodingError, ImageFormatHint, LimitError, LimitErrorKind},
    imageops::FilterType,
    metadata::Orientation,
};
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, JxlThreadPool, RenderingIntent};

use self::kept::Kept;
use super::upload::Pixels;
use crate::State;

/// How a wallpaper comes in over the plain colour or over another one.
const FADE: Style = Style::new(500, Curve::EaseOutQuad);
/// The largest picture that is read, a side in pixels, and all that a decoder may take for it.
const SIDE: u32 = 16_384;
const MEMORY: u64 = 1 << 29;
/// The largest file that is opened as one, in bytes.
const LARGEST_FILE: u64 = 64 << 20;

/// Behind the overview, in logical pixels.
const RADIUS: f64 = 30.;

type Pixel = (i32, i32);

#[derive(Debug, Default)]
pub(super) struct Wallpaper {
    picture: Option<Picture>,
    /// The one while the settings name none.
    usual: Option<PathBuf>,
    /// Where the pictures are kept as they are shown, or none for nowhere.
    cache: Option<PathBuf>,
    /// Counts the changes, so that a picture that comes late is known.
    change: u64,
    /// The pictures of the one in use, by their size.
    papers: BTreeMap<Pixel, ContentId>,
    /// Those that the worker has.
    wanted: Vec<Pixel>,
    /// The ones before, until nothing of them is seen.
    old: Vec<ContentId>,
    asked: bool,
}

/// The wallpaper that a node shows.
fn paper_of(node: &Node) -> Option<ContentId> {
    match node.content {
        Content::Picture { id, .. } | Content::Wallpaper { id, .. } => Some(id),
        _ => None,
    }
}

/// Reads a picture the right way up, unless that takes more memory than this.
fn read(path: &Path, memory: u64) -> Result<DynamicImage, ImageError> {
    // What a decoder keeps of the file beside the picture is in no count.
    if std::fs::metadata(path)?.len() > LARGEST_FILE {
        return Err(ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)));
    }
    if is_jpeg_xl(path)? {
        // Its decoder works in floats: GNOME's own wallpapers, 4096 pixels wide and high, take more than half a gigabyte.
        return read_jpeg_xl(path, memory * 2);
    }
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::no_limits();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(SIDE), Some(SIDE), Some(memory));
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    // A decoder counts what it needs itself, and not the picture it makes, nor the copy that is turned.
    limits.reserve(decoder.total_bytes())?;
    if orientation != Orientation::NoTransforms {
        limits.reserve(decoder.total_bytes())?;
    }
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// Whether a file is JPEG XL, which GNOME's own wallpapers are and `image` does not read: the bare picture or a box.
fn is_jpeg_xl(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(start.starts_with(b"\xff\x0a") || start == *b"\0\0\0\x0cJXL \r\n\x87\n")
}

fn read_jpeg_xl(path: &Path, memory: u64) -> Result<DynamicImage, ImageError> {
    let wrong = |error: Box<dyn std::error::Error + Send + Sync>| {
        ImageError::Decoding(DecodingError::new(ImageFormatHint::Name("JPEG XL".into()), error))
    };
    let tracker = AllocTracker::with_limit(usize::try_from(memory).unwrap_or(usize::MAX));
    let builder = JxlImage::builder().pool(JxlThreadPool::none()).alloc_tracker(tracker);
    let mut image = builder.open(path).map_err(wrong)?;
    let (width, height) = (image.width(), image.height());
    if width > SIDE || height > SIDE {
        return Err(ImageError::Limits(LimitError::from_kind(LimitErrorKind::DimensionError)));
    }
    if image.pixel_format().has_black() {
        return Err(wrong("it is in the colours of a printer".into()));
    }
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(memory);
    limits.reserve(u64::from(width) * u64::from(height) * image.pixel_format().channels() as u64)?;
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    // It is the right way up already.
    let render = image.render_frame(0).map_err(wrong)?;
    let mut stream = render.stream();
    let mut data = vec![0; width as usize * height as usize * stream.channels() as usize];
    stream.write_to_buffer(&mut data);
    let picture = match stream.channels() {
        1 => image::GrayImage::from_raw(width, height, data).map(Into::into),
        2 => image::GrayAlphaImage::from_raw(width, height, data).map(Into::into),
        3 => image::RgbImage::from_raw(width, height, data).map(Into::into),
        4 => image::RgbaImage::from_raw(width, height, data).map(Into::into),
        _ => None,
    };
    picture.ok_or_else(|| wrong("it has other channels than a picture".into()))
}

/// The picture for a display of each size: those that are in the cache folder, and the others are made and kept there.
fn load(picture: &Picture, sizes: &[Pixel], cache: Option<&Path>) -> Result<Vec<(Pixel, Pixels)>, ImageError> {
    let (Either::That(path), Some(cache)) = (picture, cache) else { return make(picture, sizes) };
    // What is wrong with the file is told when it is read.
    let Ok(kept) = Kept::of(cache, path) else { return make(picture, sizes) };
    let (mut all, mut missing) = (Vec::new(), Vec::new());
    for size in sizes {
        match kept.read(*size) {
            Some(data) => all.push((*size, Pixels { size: (size.0 as u32, size.1 as u32), data })),
            None => missing.push(*size),
        }
    }
    if missing.is_empty() {
        return Ok(all);
    }
    let made = make(picture, &missing)?;
    // Another program can have written the file while it was read.
    if Kept::of(cache, path).is_ok_and(|now| now == kept) {
        let done = made.iter().try_for_each(|(size, pixels)| kept.keep(*size, &pixels.data));
        if let Err(error) = done {
            tracing::warn!(%error, folder = %cache.display(), "a wallpaper is not kept, and is made again each time");
        }
    }
    all.extend(made);
    Ok(all)
}

/// Fills a display of each size with the picture, and cuts off what is too wide or too high.
fn make(picture: &Picture, sizes: &[Pixel]) -> Result<Vec<(Pixel, Pixels)>, ImageError> {
    let picture = match picture {
        Either::This(colour) => image::RgbaImage::from_pixel(1, 1, image::Rgba(colour.rgba())).into(),
        Either::That(path) => read(path, MEMORY)?,
    };
    let fill = |size: &Pixel| {
        let (width, height) = (size.0.max(1) as u32, size.1.max(1) as u32);
        let fits = (picture.width(), picture.height()) == (width, height);
        let filled = if fits { picture.to_rgba8() } else { cut(&picture, width, height) };
        let mut data = filled.into_raw();
        // Nothing is behind it that could be seen through it.
        for pixel in data.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            pixel.iter_mut().for_each(|part| *part = (u32::from(*part) * alpha / 255) as u8);
            pixel[3] = 255;
        }
        (*size, Pixels { size: (width, height), data })
    };
    Ok(sizes.iter().map(fill).collect())
}

/// Cuts before it scales: a picture a thousand times as wide as it is high would take all memory the other way round.
fn cut(picture: &DynamicImage, width: u32, height: u32) -> image::RgbaImage {
    let (across, down) = (u64::from(picture.width()), u64::from(picture.height()));
    let (wide, high) = (u64::from(width), u64::from(height));
    // What is seen of it, in its own pixels.
    let part = ((down * wide / high).clamp(1, across) as u32, (across * high / wide).clamp(1, down) as u32);
    let corner = ((picture.width() - part.0) / 2, (picture.height() - part.1) / 2);
    let part = picture.crop_imm(corner.0, corner.1, part.0, part.1);
    part.resize_exact(width, height, FilterType::CatmullRom).to_rgba8()
}

impl State {
    /// Keeps the pictures in this folder as they are shown.
    pub(crate) fn keep_wallpapers(&mut self, folder: Option<PathBuf>) {
        self.desktop.wallpaper.cache = folder;
    }

    /// Has this picture behind the windows while the settings name none, or a plain colour.
    pub fn set_wallpaper(&mut self, path: Option<PathBuf>) {
        self.desktop.wallpaper.usual = path;
        self.show_wallpaper();
    }

    /// Shows the picture that the settings have for the style of now. It is there as soon as it is read, and until then
    /// what was there is.
    pub(crate) fn show_wallpaper(&mut self) {
        let picture = self.settings.appearance.picture().cloned();
        let wallpaper = &mut self.desktop.wallpaper;
        let picture = picture.or_else(|| wallpaper.usual.clone().map(Either::That));
        if wallpaper.picture == picture {
            return;
        }
        wallpaper.picture = picture;
        wallpaper.change += 1;
        wallpaper.wanted.clear();
        let before = std::mem::take(&mut wallpaper.papers);
        wallpaper.old.extend(before.into_values());
        if wallpaper.picture.is_none() {
            let outputs = self.outputs.with_coming();
            outputs.into_iter().for_each(|output| self.hang(output, None));
        }
        self.want_wallpaper();
    }

    /// Has the blurred wallpaper behind the overview as strong as the settings have it. At 0 the overview is of one colour.
    pub(crate) fn show_backdrops(&mut self) {
        let strength = self.settings.appearance.blur.clamp(0., 1.);
        self.desktop.show_blurred(&mut self.scene, strength);
    }

    /// Has the pictures made that a display needs and that are not there, once for all displays that came together.
    pub(crate) fn want_wallpaper(&mut self) {
        if self.desktop.wallpaper.picture.is_some() && !std::mem::replace(&mut self.desktop.wallpaper.asked, true) {
            self.at(self.now(), State::load_wallpaper);
        }
    }

    fn load_wallpaper(&mut self) {
        let outputs = self.outputs.with_coming();
        let mut sizes: Vec<_> = outputs.iter().filter_map(|id| self.outputs.info(*id)).map(|info| info.size).collect();
        sizes.sort_unstable();
        sizes.dedup();
        let wallpaper = &mut self.desktop.wallpaper;
        wallpaper.asked = false;
        sizes.retain(|size| !wallpaper.papers.contains_key(size) && !wallpaper.wanted.contains(size));
        for output in outputs {
            let size = self.outputs.info(output).map(|info| info.size);
            if let Some(paper) = size.and_then(|size| self.desktop.wallpaper.papers.get(&size).copied()) {
                self.hang(output, Some(paper));
            }
        }
        let wallpaper = &mut self.desktop.wallpaper;
        let Some(picture) = wallpaper.picture.clone().filter(|_| !sizes.is_empty()) else { return };
        wallpaper.wanted.extend(&sizes);
        let (change, cache) = (wallpaper.change, wallpaper.cache.clone());
        self.work(
            move || load(&picture, &sizes, cache.as_deref()).map_err(|error| (picture, error)),
            move |state, loaded| match loaded {
                Ok(pictures) => pictures.into_iter().for_each(|(size, pixels)| state.send_paper(change, size, pixels)),
                Err((picture, error)) => {
                    tracing::warn!(?picture, %error, "the wallpaper could not be read");
                    if change == state.desktop.wallpaper.change {
                        // No display waits for it any more.
                        state.desktop.wallpaper.wanted.clear();
                        state.look_at_all_soon();
                    }
                }
            },
        );
    }

    fn send_paper(&mut self, change: u64, size: Pixel, pixels: Pixels) {
        if change != self.desktop.wallpaper.change {
            return;
        }
        self.upload_picture(pixels, true, move |state, paper| {
            if change != state.desktop.wallpaper.change {
                return state.remove_picture(paper);
            }
            state.desktop.wallpaper.wanted.retain(|other| *other != size);
            state.desktop.wallpaper.papers.insert(size, paper);
            let outputs = state.outputs.with_coming();
            let of_size = |id: &OutputId| state.outputs.info(*id).is_some_and(|info| info.size == size);
            let outputs: Vec<_> = outputs.into_iter().filter(of_size).collect();
            outputs.into_iter().for_each(|output| state.hang(output, Some(paper)));
        });
    }

    /// Whether an output has the wallpaper behind it, or never will.
    pub(crate) fn has_wallpaper(&self, output: OutputId) -> bool {
        let wallpaper = &self.desktop.wallpaper;
        let comes = |size| wallpaper.asked || wallpaper.wanted.contains(&size);
        wallpaper.picture.is_none() || self.outputs.info(output).is_none_or(|info| !comes(info.size))
    }

    /// Fades a picture in on an output, in all its workspaces, or fades the one there out. On one that is dark it is there at
    /// once, and if it comes after the first picture it waits for the light.
    fn hang(&mut self, output: OutputId, paper: Option<ContentId>) {
        if self.outputs.has_first(output) {
            return;
        }
        let now = self.moment();
        let dark = self.outputs.is_waiting(output);
        for holder in self.desktop.holders(output) {
            let children = self.scene.children(holder).to_vec();
            let Some(last) = children.last().and_then(|node| self.scene.node(*node)) else { continue };
            let content = match paper {
                Some(id) => {
                    if paper_of(last) == Some(id) {
                        continue;
                    }
                    let size = self.outputs.info(output).map(|info| info.size).unwrap_or_default();
                    let source = Rect::new(0., 0., f64::from(size.0), f64::from(size.1));
                    if self.desktop.is_blurred(holder) {
                        let blur = Blur { radius: RADIUS, brightness: 1. };
                        Content::Wallpaper { id, source, blur, blurred: 1.0.into() }
                    } else {
                        Content::Picture { id, source: source.into() }
                    }
                }
                None => Content::Color(super::PLAIN.into()),
            };
            let mut opacity = Motion::at(if dark { 1. } else { 0. });
            if !dark {
                opacity.to(now, 1., FADE);
            }
            let node =
                Node { opacity: Value::Own(opacity), input: last.input, ..Node::new(last.rect.clone(), content) };
            self.scene.insert(holder, node);
        }
        self.at(now + FADE.duration, State::take_down);
        self.redraw(output);
    }

    /// Takes away what the pictures in front hide now.
    fn take_down(&mut self) {
        let now = self.now();
        for holder in self.outputs.with_coming().into_iter().flat_map(|output| self.desktop.holders(output)) {
            let children = self.scene.children(holder).to_vec();
            let there = |node: &NodeId| match self.scene.node(*node).map(|node| &node.opacity) {
                Some(Value::Own(opacity)) => opacity.is_settled(now) && opacity.target() == 1.,
                _ => false,
            };
            let hidden = children.iter().rposition(there).unwrap_or(0);
            children[..hidden].iter().for_each(|node| self.scene.remove(*node));
        }
        self.drop_papers();
    }

    /// Lets go of the pictures that no output has.
    pub(crate) fn drop_papers(&mut self) {
        let outputs = self.outputs.with_coming();
        let sizes: Vec<_> = outputs.iter().filter_map(|id| self.outputs.info(*id)).map(|info| info.size).collect();
        let nodes = outputs.iter().flat_map(|output| self.desktop.holders(*output));
        let nodes = nodes.flat_map(|holder| self.scene.children(holder).to_vec());
        let shown: Vec<_> = nodes.filter_map(|node| paper_of(self.scene.node(node)?)).collect();
        let wallpaper = &mut self.desktop.wallpaper;
        let mut gone: Vec<_> = wallpaper.old.extract_if(.., |id| !shown.contains(id)).collect();
        gone.extend(
            wallpaper.papers.extract_if(.., |size, id| !sizes.contains(size) && !shown.contains(id)).map(|of| of.1),
        );
        gone.into_iter().for_each(|id| self.remove_picture(id));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    /// Red on the left half and blue on the right one.
    pub(super) fn picture(width: u32, height: u32) -> image::RgbaImage {
        let half = |x: u32| if x < width / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
        image::RgbaImage::from_fn(width, height, |x, _| image::Rgba(half(x)))
    }

    #[test]
    fn a_wallpaper_fills_a_display_of_any_shape_and_keeps_its_own() {
        let cut = |width, height| cut(&DynamicImage::from(picture(400, 100)), width, height);
        let wide = cut(200, 50);
        assert_eq!((wide.width(), wide.height()), (200, 50));
        // The middle hundred of it.
        let square = cut(100, 100);
        assert_eq!((square.get_pixel(10, 50).0, square.get_pixel(90, 50).0), ([255, 0, 0, 255], [0, 0, 255, 255]));
        let high = cut(50, 200);
        assert_eq!((high.get_pixel(5, 0).0, high.get_pixel(45, 199).0), ([255, 0, 0, 255], [0, 0, 255, 255]));
    }

    #[test]
    fn a_thread_of_a_picture_takes_no_more_than_the_display() {
        let strip = DynamicImage::from(picture(SIDE, 1));
        for (width, height) in [(1920, 1080), (1080, 1920)] {
            let filled = cut(&strip, width, height);
            assert_eq!((filled.width(), filled.height()), (width, height));
        }
    }

    #[test]
    fn a_small_file_with_a_large_picture_in_it_is_refused() {
        let file = std::env::temp_dir().join(format!("dwerg-large-picture-{}.png", std::process::id()));
        image::RgbaImage::new(2000, 2000).save(&file).unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() < 100_000);
        let (enough, less) = (read(&file, 16_000_000), read(&file, 15_999_999));
        std::fs::remove_file(&file).unwrap();
        assert!(enough.is_ok());
        assert!(matches!(less, Err(image::ImageError::Limits(_))), "{less:?}");
    }

    /// Four pixels by two, the left half red and the right one blue, as `cjxl -d 0` makes it.
    const JPEG_XL: [u8; 31] = [
        0xff, 0x0a, 0x08, 0x70, 0x10, 0x50, 0x5c, 0x08, 0x08, 0x00, 0x01, 0x00, 0x44, 0x00, 0x4b, 0x18, 0x8b, 0x15,
        0xc2, 0x41, 0xc2, 0xe1, 0x05, 0x02, 0x00, 0x18, 0x61, 0x20, 0xb5, 0x21, 0x00,
    ];

    #[test]
    fn a_file_larger_than_any_picture_is_refused_unread() {
        let file = std::env::temp_dir().join(format!("dwerg-large-file-{}.png", std::process::id()));
        picture(4, 4).save(&file).unwrap();
        assert!(read(&file, MEMORY).is_ok());
        File::options().append(true).open(&file).unwrap().set_len(LARGEST_FILE + 1).unwrap();
        let read = read(&file, MEMORY);
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(read, Err(ImageError::Limits(_))));
    }

    #[test]
    fn a_jpeg_xl_is_read_bare_and_in_a_box() {
        let file = std::env::temp_dir().join(format!("dwerg-jpeg-xl-{}", std::process::id()));
        let boxed = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl \0\0\0\x27jxlc";
        for start in [&[][..], boxed] {
            std::fs::write(&file, [start, &JPEG_XL].concat()).unwrap();
            assert_eq!(read(&file, MEMORY).unwrap().to_rgba8(), picture(4, 2));
            assert!(matches!(read(&file, 11), Err(ImageError::Limits(_) | ImageError::Decoding(_))));
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_colour_fills_a_display() {
        let colour = Either::This("#36363a".to_owned().try_into().unwrap());
        let filled = &load(&colour, &[(3, 2)], None).unwrap()[0].1;
        assert_eq!((filled.size, &*filled.data), ((3, 2), &*[0x36, 0x36, 0x3a, 255].repeat(6)));
    }

    #[test]
    fn what_is_no_picture_is_an_error() {
        let file = std::env::temp_dir().join(format!("dwerg-no-picture-{}", std::process::id()));
        std::fs::write(&file, b"\x89PNG\r\n\x1a\nand then nothing of the kind").unwrap();
        let load = || load(&Either::That(file.clone()), &[(10, 10)], None);
        assert!(load().is_err());
        // A JPEG XL that ends after its first bytes.
        std::fs::write(&file, &JPEG_XL[..20]).unwrap();
        assert!(load().is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(load().is_err());
    }
}

//! The wallpaper: decoded and scaled on the worker, once for each size of a display, and faded in over what was there.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{OutputId, Rect};
use dwerg_scene::{Blur, Content, ContentId, Node, NodeId, Value};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, imageops::FilterType, metadata::Orientation};

use super::upload::Pixels;
use crate::State;

/// How a wallpaper comes in over the plain colour or over another one.
const FADE: Style = Style::new(500, Curve::EaseOutQuad);
/// The largest picture that is read, a side in pixels, and all that a decoder may take for it.
const SIDE: u32 = 16_384;
const MEMORY: u64 = 1 << 29;

/// Behind the overview, in logical pixels.
const RADIUS: f64 = 30.;

type Pixel = (i32, i32);

#[derive(Debug, Default)]
pub(super) struct Wallpaper {
    path: Option<PathBuf>,
    /// The one while the settings name none.
    usual: Option<PathBuf>,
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
fn read(path: &Path, memory: u64) -> Result<DynamicImage, image::ImageError> {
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

/// Fills a display of each size with the picture, and cuts off what is too wide or too high.
fn load(path: &Path, sizes: &[Pixel]) -> Result<Vec<(Pixel, Pixels)>, image::ImageError> {
    let picture = read(path, MEMORY)?;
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
    /// Has this picture behind the windows while the settings name none, or a plain colour.
    pub fn set_wallpaper(&mut self, path: Option<PathBuf>) {
        self.desktop.wallpaper.usual = path;
        self.show_wallpaper();
    }

    /// Shows the picture that the settings have for the style of now. It is there as soon as it is read, and until then
    /// what was there is.
    pub(crate) fn show_wallpaper(&mut self) {
        let path = self.settings.appearance.picture().map(Path::to_owned);
        let wallpaper = &mut self.desktop.wallpaper;
        let path = path.or_else(|| wallpaper.usual.clone());
        if wallpaper.path == path {
            return;
        }
        wallpaper.path = path;
        wallpaper.change += 1;
        wallpaper.wanted.clear();
        let before = std::mem::take(&mut wallpaper.papers);
        wallpaper.old.extend(before.into_values());
        if wallpaper.path.is_none() {
            let outputs = self.outputs.ids();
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
    pub(super) fn want_wallpaper(&mut self) {
        if self.desktop.wallpaper.path.is_some() && !std::mem::replace(&mut self.desktop.wallpaper.asked, true) {
            self.at(self.now(), State::load_wallpaper);
        }
    }

    fn load_wallpaper(&mut self) {
        let outputs = self.outputs.ids();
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
        let Some(path) = wallpaper.path.clone().filter(|_| !sizes.is_empty()) else { return };
        wallpaper.wanted.extend(&sizes);
        let change = wallpaper.change;
        self.work(
            move || load(&path, &sizes).map_err(|error| (path, error)),
            move |state, loaded| match loaded {
                Ok(pictures) => pictures.into_iter().for_each(|(size, pixels)| state.send_paper(change, size, pixels)),
                Err((path, error)) => tracing::warn!(?path, %error, "the wallpaper could not be read"),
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
            let outputs = state.outputs.ids();
            let of_size = |id: &OutputId| state.outputs.info(*id).is_some_and(|info| info.size == size);
            let outputs: Vec<_> = outputs.into_iter().filter(of_size).collect();
            outputs.into_iter().for_each(|output| state.hang(output, Some(paper)));
        });
    }

    /// Fades a picture in on an output, in all its workspaces, or fades the one there out.
    fn hang(&mut self, output: OutputId, paper: Option<ContentId>) {
        let now = self.moment();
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
            let mut opacity = Motion::at(0.);
            opacity.to(now, 1., FADE);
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
        for holder in self.outputs.ids().into_iter().flat_map(|output| self.desktop.holders(output)) {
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
    pub(super) fn drop_papers(&mut self) {
        let outputs = self.outputs.ids();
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
    fn picture(width: u32, height: u32) -> image::RgbaImage {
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

    #[test]
    fn what_is_no_picture_is_an_error() {
        let file = std::env::temp_dir().join(format!("dwerg-no-picture-{}", std::process::id()));
        std::fs::write(&file, b"\x89PNG\r\n\x1a\nand then nothing of the kind").unwrap();
        assert!(load(&file, &[(10, 10)]).is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(load(&file, &[(10, 10)]).is_err());
    }
}

//! The wallpaper: decoded and scaled on the worker, once for each size of a display, and faded in over what was there.

mod kept;
mod look;
mod place;

use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{OutputId, Rect};
use dwerg_render::DeviceId;
use dwerg_scene::{Blur, Color, Content, ContentId, Node, NodeId, Time, Value};
use dwerg_settings::{Either, Fit, Picture, Settings};
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageReader, Limits,
    error::{DecodingError, ImageFormatHint, LimitError, LimitErrorKind},
    metadata::Orientation,
};
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, JxlThreadPool, RenderingIntent};

use self::{
    kept::{Cache, Kept},
    look::Curtain,
    place::Part,
};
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

/// The colour around and behind the picture, and where there is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Ground([u8; 3]);

impl Ground {
    /// Nothing is behind it, so it is never see-through.
    pub fn of(settings: &Settings) -> Self {
        let [red, green, blue, _] = settings.appearance.background_colour.rgba();
        Self([red, green, blue])
    }

    pub fn color(self) -> Color {
        let [r, g, b] = self.0.map(|part| f32::from(part) / 255.);
        Color { r, g, b, a: 1. }
    }
}

impl Default for Ground {
    fn default() -> Self {
        Self::of(&Settings::default())
    }
}

/// How a picture goes on the displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Way {
    fit: Fit,
    ground: Ground,
}

#[derive(Debug, Default)]
pub(super) struct Wallpaper {
    picture: Option<(Picture, Way)>,
    ground: Ground,
    /// The one while the settings name none.
    usual: Option<PathBuf>,
    backgrounds: Option<PathBuf>,
    /// Where the pictures are kept as they are shown, or none for nowhere.
    cache: Option<PathBuf>,
    /// Counts the changes, so that a picture that comes late is known.
    change: u64,
    /// The pictures of the one in use, by the GPU they are on and what they show.
    papers: BTreeMap<(DeviceId, Part), ContentId>,
    /// Those that the worker has.
    wanted: Vec<(DeviceId, Part)>,
    /// The ones before, until nothing of them is seen.
    old: Vec<ContentId>,
    asked: bool,
    curtain: Curtain,
}

impl Wallpaper {
    /// Whether there can be something other than the plain colour.
    fn has_picture(&self) -> bool {
        self.picture.is_some() || self.curtain.guest.is_some()
    }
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

/// What there is of a wallpaper at once, and what has to be made.
struct Found {
    kept: Vec<(Part, Pixels)>,
    source: Option<Arc<Source>>,
}

/// A picture as it is in its file, for the displays whose own is in no cache.
struct Source {
    picture: DynamicImage,
    way: Way,
    missing: Vec<Part>,
    keep: Option<Arc<Keep>>,
}

/// Where the made ones are kept, for the file as it was before it was read.
struct Keep {
    cache: Cache,
    path: PathBuf,
    way: Way,
    kept: Kept,
}

/// Those of these that are in the cache folder, and the picture that the others are made of.
fn find(picture: &Picture, way: Way, parts: &[Part], cache: Option<Cache>) -> Result<Found, ImageError> {
    let path = match picture {
        // There is nothing to place.
        Either::This(colour) => {
            let picture = image::RgbaImage::from_pixel(1, 1, image::Rgba(colour.rgba())).into();
            let way = Way { fit: Fit::Fill, ..way };
            let source = Source { picture, way, missing: parts.to_vec(), keep: None };
            return Ok(Found { kept: Vec::new(), source: Some(Arc::new(source)) });
        }
        Either::That(path) => path,
    };
    // What is wrong with the file is told when it is read.
    let keep = cache.and_then(|cache| {
        let kept = Kept::of(&cache, path, way).ok()?;
        Some(Arc::new(Keep { cache, path: path.clone(), way, kept }))
    });
    let (mut all, mut missing) = (Vec::new(), Vec::new());
    for part in parts {
        match keep.as_ref().and_then(|keep| keep.kept.read(part)) {
            Some(data) => all.push((*part, Pixels { size: (part.size.0 as u32, part.size.1 as u32), data })),
            None => missing.push(*part),
        }
    }
    let source = if missing.is_empty() {
        None
    } else {
        Some(Arc::new(Source { picture: read(path, MEMORY)?, way, missing, keep }))
    };
    Ok(Found { kept: all, source })
}

impl Source {
    fn make(&self, part: &Part) -> Pixels {
        let filled = place::fill(&self.picture, self.way.fit, part, self.way.ground.0);
        Pixels { size: filled.dimensions(), data: filled.into_raw() }
    }
}

impl Keep {
    fn keep(&self, part: &Part, pixels: &Pixels) {
        // Another program can have written the file while it was read.
        if Kept::of(&self.cache, &self.path, self.way).ok().as_ref() != Some(&self.kept) {
            return;
        }
        if let Err(error) = self.kept.keep(part, &pixels.data) {
            tracing::warn!(%error, folder = ?self.cache, "a wallpaper is not kept, and is made again each time");
        }
    }
}

impl State {
    /// Where to keep scaled pictures and where to find the originals.
    pub(crate) fn keep_wallpapers(
        &mut self,
        cache: Option<PathBuf>,
        backgrounds: Option<PathBuf>,
        curtain: Option<PathBuf>,
    ) {
        self.desktop.wallpaper.curtain.was_there = curtain.as_deref().is_some_and(Path::exists);
        self.desktop.wallpaper.curtain.socket = curtain;
        self.desktop.wallpaper.cache = cache;
        self.desktop.wallpaper.backgrounds = backgrounds;
    }

    /// Uses this picture in place of the installed one while the settings name none.
    pub fn set_wallpaper(&mut self, path: Option<PathBuf>) {
        self.desktop.wallpaper.usual = path;
        self.show_wallpaper();
    }

    /// Shows the picture that the settings have for the style of now. It is there as soon as it is read, and until then
    /// what was there is.
    pub(crate) fn show_wallpaper(&mut self) {
        // The login screen has no settings.
        let usual = self.has_usual_paper().then(Settings::default);
        let settings = usual.as_ref().unwrap_or(&self.settings);
        let picture = settings.appearance.picture().cloned();
        let wallpaper = &mut self.desktop.wallpaper;
        let installed = || settings.appearance.style.wallpaper_in(wallpaper.backgrounds.as_deref()?);
        let picture = picture.or_else(|| wallpaper.usual.clone().or_else(installed).map(Either::That));
        let ground = Ground::of(settings);
        let way = Way { fit: settings.appearance.wallpaper_fit, ground };
        let picture = picture.map(|picture| (picture, way));
        if wallpaper.picture == picture && wallpaper.ground == ground {
            return;
        }
        (wallpaper.picture, wallpaper.ground) = (picture, ground);
        self.renew_wallpaper();
    }

    /// Has another picture made in place of what is there.
    fn renew_wallpaper(&mut self) {
        let wallpaper = &mut self.desktop.wallpaper;
        wallpaper.change += 1;
        wallpaper.wanted.clear();
        let before = std::mem::take(&mut wallpaper.papers);
        wallpaper.old.extend(before.into_values());
        if !wallpaper.has_picture() {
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
        self.look_changed();
        if self.desktop.wallpaper.has_picture() && !std::mem::replace(&mut self.desktop.wallpaper.asked, true) {
            self.at(self.now(), State::load_wallpaper);
        }
    }

    /// Which picture an output needs, and on which GPU.
    fn paper_for(&self, output: OutputId) -> Option<(DeviceId, Part)> {
        Some((self.outputs.info(output)?.device, self.part_of(output)?))
    }

    /// What an output shows of the picture.
    fn part_of(&self, output: OutputId) -> Option<Part> {
        let info = self.outputs.info(output)?;
        let fit = self.desktop.wallpaper.picture.as_ref().map(|(_, way)| way.fit);
        // A guest's can be the parts of one picture, which are told apart by where they are.
        let has_parts = matches!(fit, Some(Fit::Tile | Fit::Span)) || self.desktop.wallpaper.curtain.guest.is_some();
        let place = has_parts.then(|| {
            // One on its way has the part that is its own once it is lit.
            let mut on: Vec<_> = self.outputs.ids();
            on.extend(Some(output).filter(|id| !on.contains(id)));
            let rects = on.into_iter().filter_map(|id| self.outputs.rect(id));
            place::on_desktop(rects, self.outputs.rect(output).unwrap_or_default(), info.scale)
        });
        Some(Part { size: info.size, place })
    }

    fn load_wallpaper(&mut self) {
        let outputs = self.outputs.with_coming();
        let mut missing: Vec<_> = outputs.iter().filter_map(|id| self.paper_for(*id)).collect();
        missing.sort_unstable();
        missing.dedup();
        let wallpaper = &mut self.desktop.wallpaper;
        wallpaper.asked = false;
        missing.retain(|paper| !wallpaper.papers.contains_key(paper) && !wallpaper.wanted.contains(paper));
        for output in outputs {
            let paper = self.paper_for(output).and_then(|paper| self.desktop.wallpaper.papers.get(&paper).copied());
            if let Some(paper) = paper {
                self.hang(output, Some(paper));
            }
        }
        let displays = self.outputs.with_coming().len();
        let wallpaper = &mut self.desktop.wallpaper;
        if missing.is_empty() || !wallpaper.has_picture() {
            return;
        }
        let usual = wallpaper.picture.clone();
        wallpaper.wanted.extend(&missing);
        let mut parts: Vec<_> = missing.iter().map(|(_, part)| *part).collect();
        parts.sort_unstable();
        parts.dedup();
        let change = wallpaper.change;
        let cache = wallpaper.cache.clone().map(|folder| Cache { folder, displays });
        let curtain = &wallpaper.curtain;
        let guest = curtain.socket.clone().zip(curtain.guest);
        self.work(
            move || {
                let guest = guest.and_then(|(socket, user)| {
                    let found = look::of_guest(&socket, user, &parts);
                    found.inspect_err(|error| tracing::info!(%error, user, "the usual wallpaper is shown")).ok()
                });
                let find = |(picture, way): (Picture, Way)| {
                    find(&picture, way, &parts, cache).map_err(|error| (picture, error))
                };
                guest.map(Ok).or_else(|| usual.map(find))
            },
            move |state, found| match found {
                None => state.show_none(change),
                Some(Ok(Found { kept, source })) => {
                    for (part, pixels) in kept {
                        state.send_papers(change, &missing, part, &Arc::new(pixels));
                    }
                    if let Some(source) = source {
                        state.make_papers(change, &missing, &source);
                    }
                }
                Some(Err((picture, error))) => {
                    tracing::warn!(?picture, %error, "the wallpaper could not be read");
                    state.show_ground(change);
                }
            },
        );
    }

    /// Makes the pictures one after the other. Each is shown as soon as it is there, and kept when all of them are.
    fn make_papers(&mut self, change: u64, wanted: &[(DeviceId, Part)], source: &Arc<Source>) {
        if change != self.desktop.wallpaper.change {
            return;
        }
        for part in source.missing.iter().copied() {
            let (wanted, by, keep) = (wanted.to_vec(), source.clone(), source.keep.clone());
            self.work(
                move || Arc::new(by.make(&part)),
                move |state, pixels| {
                    state.send_papers(change, &wanted, part, &pixels);
                    if let Some(keep) = keep {
                        state.work(move || keep.keep(&part, &pixels), |_, ()| ());
                    }
                },
            );
        }
    }

    /// Sends a picture to each GPU that wants it.
    fn send_papers(&mut self, change: u64, wanted: &[(DeviceId, Part)], part: Part, pixels: &Arc<Pixels>) {
        for place in wanted.iter().filter(|(_, of)| *of == part) {
            self.send_paper(change, *place, pixels.clone());
        }
    }

    /// The wallpaper of an output, blurred by this much of what the overview has.
    pub(crate) fn blurred_paper(&self, output: OutputId, blurred: Value) -> Option<Content> {
        let place = self.paper_for(output)?;
        let (id, (_, part)) = (*self.desktop.wallpaper.papers.get(&place)?, place);
        let source = Rect::new(0., 0., f64::from(part.size.0), f64::from(part.size.1));
        Some(Content::Wallpaper { id, source, blur: Blur { radius: RADIUS, brightness: 1. }, blurred })
    }

    /// The colour where there is no wallpaper.
    pub(crate) fn ground(&self) -> Color {
        self.desktop.wallpaper.ground.color()
    }

    /// Has the plain colour of now where no picture is, after one that could not be read. It also takes the place of one that
    /// may not be seen any more.
    fn show_ground(&mut self, change: u64) {
        let hides = self.has_usual_paper() || self.is_login_screen();
        let wallpaper = &mut self.desktop.wallpaper;
        if change != wallpaper.change {
            return;
        }
        // No display waits for it any more.
        wallpaper.wanted.clear();
        if hides || (wallpaper.papers.is_empty() && wallpaper.old.is_empty()) {
            self.outputs.with_coming().into_iter().for_each(|output| self.hang(output, None));
        }
        self.look_at_all_soon();
    }

    /// Has the plain colour in place of the wallpaper of somebody else, where there is no usual one.
    fn show_none(&mut self, change: u64) {
        if change == self.desktop.wallpaper.change {
            self.desktop.wallpaper.wanted.clear();
            self.outputs.with_coming().into_iter().for_each(|output| self.hang(output, None));
            self.look_at_all_soon();
        }
    }

    /// How many pictures are kept for the displays.
    #[cfg(feature = "test-control")]
    pub(crate) fn wallpapers(&self) -> usize {
        let wallpaper = &self.desktop.wallpaper;
        wallpaper.papers.len() + wallpaper.old.len()
    }

    /// Those that were on a GPU that is closed, or on their way there.
    pub(crate) fn forget_papers_on(&mut self, device: DeviceId) {
        let wallpaper = &mut self.desktop.wallpaper;
        wallpaper.papers.retain(|(on, _), _| *on != device);
        wallpaper.wanted.retain(|(on, _)| *on != device);
    }

    fn send_paper(&mut self, change: u64, place: (DeviceId, Part), pixels: Arc<Pixels>) {
        if change != self.desktop.wallpaper.change {
            return;
        }
        self.upload_picture(place.0, pixels, true, move |state, paper| {
            if change != state.desktop.wallpaper.change {
                return state.remove_picture(paper);
            }
            state.desktop.wallpaper.wanted.retain(|other| *other != place);
            state.desktop.wallpaper.papers.insert(place, paper);
            let mut outputs = state.outputs.with_coming();
            outputs.retain(|id| state.paper_for(*id) == Some(place));
            if outputs.is_empty() {
                // The displays changed since it was asked for.
                return state.drop_papers();
            }
            outputs.into_iter().for_each(|output| state.hang(output, Some(paper)));
        });
    }

    /// Whether an output has the wallpaper behind it, or never will.
    pub(crate) fn has_wallpaper(&self, output: OutputId) -> bool {
        let wallpaper = &self.desktop.wallpaper;
        let comes = |paper| wallpaper.asked || wallpaper.wanted.contains(&paper);
        !wallpaper.has_picture() || self.paper_for(output).is_none_or(|paper| !comes(paper))
    }

    /// Whether an output shows its picture, or the plain colour, and nothing of what was there before.
    pub(crate) fn paper_is_there(&self, output: OutputId, at: Time) -> bool {
        let is_settled = |holder: NodeId| {
            let last = self.scene.children(holder).last().and_then(|node| self.scene.node(*node));
            last.is_none_or(|node| !matches!(&node.opacity, Value::Own(opacity) if !opacity.is_settled(at)))
        };
        self.has_wallpaper(output) && self.desktop.holders(output).into_iter().all(is_settled)
    }

    /// How far the picture of an output has come in over the one before or the plain colour, or none while there is only
    /// that.
    pub(crate) fn paper_comes(&self, output: OutputId) -> Option<(Option<ContentId>, Motion)> {
        let holder = *self.desktop.holders(output).first()?;
        let mut nodes = self.scene.children(holder).iter().rev().filter_map(|node| self.scene.node(*node));
        let last = nodes.next().filter(|node| paper_of(node).is_some())?;
        let before = nodes.next().and_then(paper_of);
        let Value::Own(opacity) = &last.opacity else { return Some((before, Motion::at(1.))) };
        Some((before, *opacity))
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
                None => Content::Color(self.desktop.wallpaper.ground.color().into()),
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
        self.lock_paper_changed(output);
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
        // The last picture counts once the one before is out of it, and nothing else may move then.
        if self.is_ending() {
            self.redraw_all();
        }
    }

    /// Lets go of the pictures that no output has.
    pub(crate) fn drop_papers(&mut self) {
        let outputs = self.outputs.with_coming();
        let needed: Vec<_> = outputs.iter().filter_map(|id| self.paper_for(*id)).collect();
        let nodes = outputs.iter().flat_map(|output| self.desktop.holders(*output));
        let nodes = nodes.flat_map(|holder| self.scene.children(holder).to_vec());
        let shown: Vec<_> = nodes.filter_map(|node| paper_of(self.scene.node(node)?)).collect();
        let wallpaper = &mut self.desktop.wallpaper;
        let mut gone: Vec<_> = wallpaper.old.extract_if(.., |id| !shown.contains(id)).collect();
        gone.extend(
            wallpaper.papers.extract_if(.., |paper, id| !needed.contains(paper) && !shown.contains(id)).map(|of| of.1),
        );
        gone.into_iter().for_each(|id| self.remove_picture(id));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use image::ImageEncoder;

    use super::*;

    /// Red on the left half and blue on the right one.
    pub(super) fn picture(width: u32, height: u32) -> image::RgbaImage {
        let half = |x: u32| if x < width / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
        image::RgbaImage::from_fn(width, height, |x, _| image::Rgba(half(x)))
    }

    /// All that is shown of a picture, after which it is in the cache.
    pub(super) fn load(
        picture: &Picture,
        way: Way,
        parts: &[Part],
        cache: Option<&Cache>,
    ) -> Result<Vec<(Part, Pixels)>, ImageError> {
        let Found { mut kept, source } = find(picture, way, parts, cache.cloned())?;
        if let Some(source) = source {
            let made: Vec<_> = source.missing.iter().map(|part| (*part, source.make(part))).collect();
            source.keep.iter().for_each(|keep| made.iter().for_each(|(part, pixels)| keep.keep(part, pixels)));
            kept.extend(made);
        }
        Ok(kept)
    }

    pub(super) fn way(fit: Fit) -> Way {
        Way { fit, ground: Ground::default() }
    }

    /// As a camera writes it that was held upright: the picture lies on its side, and a tag says so.
    #[test]
    fn a_picture_is_turned_as_its_file_says() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut file);
        // One entry: the orientation, a number of 16 bits, which is 6 for a quarter turn to the right.
        encoder.set_exif_metadata(b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec()).unwrap();
        let lying = picture(4, 2);
        encoder.write_image(&lying, 4, 2, image::ExtendedColorType::Rgba8).unwrap();
        let turned = read(file.path(), MEMORY).unwrap().into_rgba8();
        assert_eq!(turned.dimensions(), (2, 4));
        assert_eq!([turned.get_pixel(0, 0).0, turned.get_pixel(1, 3).0], [[255, 0, 0, 255], [0, 0, 255, 255]]);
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
        let filled = &load(&colour, way(Fit::Centre), &[Part::of((3, 2))], None).unwrap()[0].1;
        assert_eq!((filled.size, &*filled.data), ((3, 2), &*[0x36, 0x36, 0x3a, 255].repeat(6)));
    }

    #[test]
    fn what_is_no_picture_is_an_error() {
        let file = std::env::temp_dir().join(format!("dwerg-no-picture-{}", std::process::id()));
        std::fs::write(&file, b"\x89PNG\r\n\x1a\nand then nothing of the kind").unwrap();
        let load = || load(&Either::That(file.clone()), way(Fit::Fill), &[Part::of((10, 10))], None);
        assert!(load().is_err());
        // A JPEG XL that ends after its first bytes.
        std::fs::write(&file, &JPEG_XL[..20]).unwrap();
        assert!(load().is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(load().is_err());
    }
}

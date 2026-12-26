//! Small pictures that apps hand over for the bar and for menus: by name, as a file or as pixels. One in shades of a single
//! grey is drawn in the ink of what is around it, since an app cannot know what that is.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Cursor, Read, Seek},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};

use dwerg_services::tray::{Pixmap, closest_pixmap};
use dwerg_ui::gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, ParentElement, Pixels, RenderImage, Rgba, Styled, Window, div,
    img,
};
use image::{
    Frame, ImageFormat, ImageReader, RgbaImage,
    imageops::{self, FilterType},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;
use resvg::{
    tiny_skia::{Pixmap as Canvas, Transform},
    usvg::{ImageHrefResolver, ImageKind, Options, Tree},
};

/// The largest file, as an app can name any on the disk.
const LARGEST: u64 = 16 << 20;
/// The longest side of a picture, as a small file can hold a huge one.
const LONGEST: u32 = 4096;
/// The folders of an app's own icon theme: the theme, a size, a kind.
const DEEPEST: u32 = 3;
const MOST_FILES: usize = 4096;

/// Where a picture may be.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// By its name or path, in a folder of the app's own or else in the icon theme.
    Named { name: String, folder: String },
    /// In several sizes.
    Pixels(Vec<Pixmap>),
    /// As a file.
    File(Vec<u8>),
}

/// A picture that can become another one while it is shown.
pub struct Picture {
    /// The first one that there is something at counts.
    sources: Arc<[Source]>,
    /// By the length of its side in pixels of a display, and the ink around it.
    made: HashMap<(u32, [u8; 3]), Made>,
}

#[derive(Clone)]
enum Made {
    Soon,
    There(Arc<RenderImage>),
    /// None of the sources has one.
    Missing,
}

impl Picture {
    pub fn new(sources: Vec<Source>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|picture, cx| {
            for made in picture.made.drain().map(|(_, made)| made) {
                forget(made, cx);
            }
        })
        .detach();
        Self { sources: sources.into(), made: HashMap::new() }
    }

    /// Makes it another picture. What was seen before stays until that is ready.
    pub fn set(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        if *self.sources != *sources {
            self.sources = sources.into();
            self.made.keys().copied().collect::<Vec<_>>().into_iter().for_each(|want| self.make(want, cx));
        }
    }

    fn at(&mut self, side: u32, ink: Hsla, cx: &mut Context<Self>) -> Made {
        let ink = Rgba::from(ink);
        let want = (side, [ink.r, ink.g, ink.b].map(|part| (part * 255.).round() as u8));
        if let Some(made) = self.made.get(&want) {
            return made.clone();
        }
        self.made.insert(want, Made::Soon);
        self.make(want, cx);
        Made::Soon
    }

    fn make(&self, (side, ink): (u32, [u8; 3]), cx: &mut Context<Self>) {
        let sources = self.sources.clone();
        let of = sources.clone();
        let made = cx.background_executor().spawn(async move { make(&of, side, ink) });
        cx.spawn(async move |picture, cx| {
            let made = made.await.map_or(Made::Missing, |made| Made::There(drawable(made)));
            let done = |picture: &mut Self, cx: &mut Context<Self>| {
                // Another one is on its way by now.
                if Arc::ptr_eq(&picture.sources, &sources) {
                    if let Some(before) = picture.made.insert((side, ink), made) {
                        forget(before, cx);
                    }
                    cx.notify();
                }
            };
            picture.update(cx, done).ok();
        })
        .detach();
    }
}

fn forget(made: Made, cx: &mut App) {
    if let Made::There(picture) = made {
        cx.drop_image(picture, None);
    }
}

/// Draws a picture in a square, or an app's window where there is none.
pub fn draw(picture: &Entity<Picture>, side: Pixels, ink: Hsla, window: &Window, cx: &mut App) -> AnyElement {
    let device = (side.as_f32() * window.scale_factor()).round().max(1.) as u32;
    let square = div().flex_none().size(side);
    match picture.update(cx, |picture, cx| picture.at(device, ink, cx)) {
        Made::Soon => square.into_any_element(),
        Made::There(picture) => square.child(img(picture).size(side).opacity(ink.a)).into_any_element(),
        Made::Missing => glyph(Glyph::of(Icon::AppWindow), side, ink, nd_adwaita::button::STROKE),
    }
}

fn drawable(mut picture: RgbaImage) -> Arc<RenderImage> {
    // GPUI has them blue first.
    picture.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![Frame::new(picture)]))
}

/// The picture in a file that an app has named, in a square of this many pixels, or its shape in an ink. It blocks.
pub fn of_file(path: &Path, side: u32, ink: Option<[u8; 3]>) -> Option<Arc<RenderImage>> {
    let mut picture = read(&bytes_of(path)?, side)?;
    if let Some(ink) = ink {
        dye(&mut picture, ink);
    }
    Some(drawable(picture))
}

fn dye(picture: &mut RgbaImage, ink: [u8; 3]) {
    picture.pixels_mut().for_each(|pixel| pixel.0[..3].copy_from_slice(&ink));
}

fn make(sources: &[Source], side: u32, ink: [u8; 3]) -> Option<RgbaImage> {
    let mut picture = sources.iter().find_map(|source| match source {
        Source::Named { name, folder } => read(&bytes_of(&find(name, folder, side)?)?, side),
        Source::Pixels(all) => {
            let one = closest_pixmap(all, side as i32, side as i32)?;
            Some(fit(RgbaImage::from_raw(one.width as u32, one.height as u32, one.rgba.clone())?, side))
        }
        Source::File(bytes) => read(bytes, side),
    })?;
    if is_one_grey(&picture) {
        dye(&mut picture, ink);
    }
    Some(picture)
}

/// A file that does not have its reader wait, as a pipe would, and that is not too large.
fn open(path: &Path) -> Option<File> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    file.metadata().is_ok_and(|file| file.is_file() && file.len() <= LARGEST).then_some(file)
}

fn dimensions(file: impl BufRead + Seek) -> Option<(u32, u32)> {
    ImageReader::new(file).with_guessed_format().ok()?.into_dimensions().ok()
}

fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.take(LARGEST).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The kind of a picture that is not too large to be drawn.
fn kind(bytes: &[u8]) -> Option<ImageFormat> {
    let (width, height) = dimensions(Cursor::new(bytes))?;
    image::guess_format(bytes).ok().filter(|_| width.max(height) <= LONGEST)
}

/// A picture in the bytes of a file, as large as it is shown.
fn read(bytes: &[u8], side: u32) -> Option<RgbaImage> {
    if let Some(kind) = kind(bytes) {
        return Some(fit(image::load_from_memory_with_format(bytes, kind).ok()?.into_rgba8(), side));
    }
    // Pictures in it are part of the file: one elsewhere on the disk is not the app's to show.
    let inside = |_: &str, bytes: Arc<Vec<u8>>, _: &Options| match kind(&bytes)? {
        ImageFormat::Png => Some(ImageKind::PNG(bytes)),
        ImageFormat::Jpeg => Some(ImageKind::JPEG(bytes)),
        ImageFormat::WebP => Some(ImageKind::WEBP(bytes)),
        _ => None,
    };
    let image_href_resolver =
        ImageHrefResolver { resolve_data: Box::new(inside), resolve_string: Box::new(|_, _| None) };
    // Not from the bytes, which can be a compressed text without an end. A word of its own can stand for a long text, and be
    // written many times.
    let text = str::from_utf8(bytes).ok().filter(|text| !text.contains("<!ENTITY"))?;
    let tree = Tree::from_str(text, &Options { image_href_resolver, ..Options::default() });
    let tree = tree.ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let share = side as f32 / width.max(height);
    let [left, top] = [width, height].map(|length| (side as f32 - length * share) / 2.);
    let mut canvas = Canvas::new(side, side)?;
    resvg::render(&tree, Transform::from_scale(share, share).post_translate(left, top), &mut canvas.as_mut());
    let pixels = canvas.pixels().iter().map(|pixel| pixel.demultiply());
    RgbaImage::from_raw(side, side, pixels.flat_map(|p| [p.red(), p.green(), p.blue(), p.alpha()]).collect())
}

/// In the middle of a square, and all of it.
fn fit(mut picture: RgbaImage, side: u32) -> RgbaImage {
    if picture.dimensions() == (side, side) {
        return picture;
    }
    let share = side as f32 / picture.width().max(picture.height()).max(1) as f32;
    let [width, height] =
        [picture.width(), picture.height()].map(|length| ((length as f32 * share).round() as u32).clamp(1, side));
    // The colour of what cannot be seen would come in at the edges.
    let by_alpha = |part: u8, alpha: u8| (u16::from(part) * u16::from(alpha) / 255) as u8;
    picture
        .pixels_mut()
        .for_each(|image::Rgba([r, g, b, a])| [r, g, b].into_iter().for_each(|c| *c = by_alpha(*c, *a)));
    let mut picture = imageops::resize(&picture, width, height, FilterType::CatmullRom);
    let undone = |part: u8, alpha: u8| (u16::from(part) * 255 / u16::from(alpha.max(1))).min(255) as u8;
    picture.pixels_mut().for_each(|image::Rgba([r, g, b, a])| [r, g, b].into_iter().for_each(|c| *c = undone(*c, *a)));
    let mut square = RgbaImage::new(side, side);
    imageops::replace(&mut square, &picture, i64::from((side - width) / 2), i64::from((side - height) / 2));
    square
}

/// Whether a picture is a shape in one colour that is none, as those that apps make for a dark or a light bar.
fn is_one_grey(picture: &RgbaImage) -> bool {
    let (mut least, mut most) = (u8::MAX, u8::MIN);
    for image::Rgba([r, g, b, _]) in picture.pixels().filter(|pixel| pixel.0[3] > 96) {
        let (low, high) = (*r.min(g).min(b), *r.max(g).max(b));
        if high - low > 24 {
            return false;
        }
        (least, most) = (least.min(low), most.max(high));
    }
    most.saturating_sub(least) <= 64
}

/// The file of a name.
fn find(name: &str, folder: &str, side: u32) -> Option<std::path::PathBuf> {
    if Path::new(name).is_absolute() {
        return Some(name.into());
    }
    let stem = [".png", ".svg"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
    let own = Path::new(folder).is_absolute().then(|| find_in(Path::new(folder), stem, side)).flatten();
    own.or_else(|| nd_icons::themed(stem, side, 1))
}

/// The best file of a name in a folder that an app has for its icons, which can be a theme or just the files.
fn find_in(folder: &Path, stem: &str, side: u32) -> Option<std::path::PathBuf> {
    let (mut folders, mut left) = (vec![(folder.to_owned(), 0)], MOST_FILES);
    let mut found: Option<((bool, u32), std::path::PathBuf)> = None;
    while let Some((folder, depth)) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            left = left.checked_sub(1)?;
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if depth < DEEPEST {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            if path.file_stem().is_none_or(|other| other != stem) {
                continue;
            }
            let far = match path.extension().and_then(|end| end.to_str()) {
                Some("svg") => (false, 0),
                Some("png") => {
                    let size = open(&path).and_then(|file| dimensions(BufReader::new(file)));
                    let wide = size.map_or(0, |(width, _)| width);
                    (wide < side, wide.abs_diff(side))
                }
                _ => continue,
            };
            if found.as_ref().is_none_or(|(best, _)| far < *best) {
                found = Some((far, path));
            }
        }
    }
    found.map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const NONE: [u8; 4] = [0; 4];

    fn pixmap(width: i32, height: i32, pixels: &[[u8; 4]]) -> Source {
        Source::Pixels(vec![Pixmap { width, height, rgba: pixels.concat() }])
    }

    #[test]
    fn a_shape_in_one_grey_takes_the_ink_and_one_with_colours_keeps_them() {
        let made = |pixels: &[[u8; 4]]| {
            let picture = make(&[pixmap(2, 2, pixels)], 2, [1, 2, 3]).unwrap();
            picture.pixels().map(|pixel| pixel.0).collect::<Vec<_>>()
        };
        let soft = [230, 230, 230, 128];
        assert_eq!(made(&[WHITE, NONE, soft, WHITE]), [[1, 2, 3, 255], [1, 2, 3, 0], [1, 2, 3, 128], [1, 2, 3, 255]]);
        for colours in [[[255, 0, 0, 255]; 4], [WHITE, WHITE, [0, 0, 0, 255], WHITE]] {
            assert_eq!(made(&colours), colours, "red says something, and black on white is a picture");
        }
    }

    #[test]
    fn a_wide_picture_is_whole_in_the_middle_and_its_edges_have_its_colour() {
        let red = [255, 0, 0, 255];
        let hidden = [0, 255, 0, 0];
        let row = [hidden, red, red, red, red, red, red, hidden];
        let picture = make(&[pixmap(8, 4, &row.repeat(4))], 4, [0; 3]).unwrap();
        assert_eq!([picture.get_pixel(1, 0).0, picture.get_pixel(1, 3).0], [NONE; 2]);
        assert_eq!(picture.get_pixel(1, 1).0, red);
        assert!(picture.pixels().all(|pixel| pixel.0[1] < 8), "nothing of what was hidden");
    }

    #[test]
    fn a_name_is_looked_for_in_the_folder_of_the_app_and_then_there_are_the_pixels() {
        let folder = tempfile::tempdir().unwrap();
        let save = |at: &str, side: u32, red: u8| {
            let path = folder.path().join(at);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            RgbaImage::from_pixel(side, side, image::Rgba([red, 0, 0, 255])).save(path).unwrap();
        };
        save("hicolor/16x16/apps/chat.png", 16, 100);
        save("hicolor/24x24/apps/chat.png", 24, 150);
        save("hicolor/64x64/apps/chat.png", 64, 200);
        let named = |name: &str| Source::Named { name: name.into(), folder: folder.path().to_str().unwrap().into() };
        let red = |sources: &[Source], side| make(sources, side, [0; 3]).map(|made| made.get_pixel(0, 0).0[0]);
        assert_eq!([16, 20, 40].map(|side| red(&[named("chat")], side)), [Some(100), Some(150), Some(200)]);
        assert_eq!(red(&[named("chat.png")], 16), Some(100));
        assert_eq!(red(&[named("no-such-icon-anywhere")], 16), None);
        let other = [named("no-such-icon-anywhere"), pixmap(1, 1, &[[90, 0, 0, 255]])];
        assert_eq!(red(&other, 16), Some(90));
    }

    #[test]
    fn a_name_that_is_no_picture_is_none_and_nothing_waits_for_it() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        rustix::fs::mkfifoat(rustix::fs::CWD, at("pipe.png"), rustix::fs::Mode::RWXU).unwrap();
        RgbaImage::new(LONGEST + 1, 1).save(at("long.png")).unwrap();
        File::create(at("large.png")).unwrap().set_len(LARGEST + 1).unwrap();
        for name in ["pipe", "long", "large"] {
            let folder = folder.path().to_str().unwrap().into();
            let there = Source::Named { name: at(&format!("{name}.png")), folder: String::new() };
            assert!(make(&[Source::Named { name: name.into(), folder }], 16, [0; 3]).is_none(), "{name}");
            assert!(make(&[there], 16, [0; 3]).is_none(), "{name} by its path");
        }
        assert!(make(&[Source::Named { name: "/dev/zero".into(), folder: String::new() }], 16, [0; 3]).is_none());
        assert!(of_file(Path::new("/dev/zero"), 16, None).is_none());
    }

    #[test]
    fn a_drawing_has_no_words_of_its_own() {
        let drawing = |words: &str, inside: &str| {
            let begin =
                format!("<!DOCTYPE svg [{words}]><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\">");
            read(format!("{begin}{inside}</svg>").as_bytes(), 4)
        };
        assert!(drawing("", "<path d=\"M0 0h4v4z\"/>").is_some());
        let long = format!("<!ENTITY a \"{}\">", "a".repeat(1 << 20));
        assert!(drawing(&long, &"<desc>&a;</desc>".repeat(1 << 12)).is_none(), "4 GB of them");
        assert!(drawing("<!ENTITY a \"a\">", "<desc>&a;</desc>").is_none());
    }

    #[test]
    fn a_drawing_shows_the_pictures_in_it_and_none_from_the_disk() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("red.png");
        RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])).save(&file).unwrap();
        let shows = |link: &str| {
            let drawing = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"2\"><rect width=\"4\" height=\"2\" \
                 fill=\"#0000ff\"/><image width=\"4\" height=\"2\" preserveAspectRatio=\"none\" href=\"{link}\"/></svg>"
            );
            let picture = make(&[Source::File(drawing.into_bytes())], 4, [0; 3]).unwrap();
            assert_eq!(picture.get_pixel(2, 0).0, NONE, "a wide one is in the middle");
            picture.get_pixel(2, 2).0
        };
        let bytes: String = fs::read(&file).unwrap().iter().map(|byte| format!("%{byte:02x}")).collect();
        assert_eq!(shows(&format!("data:image/png,{bytes}")), [255, 0, 0, 255]);
        assert_eq!(shows(file.to_str().unwrap()), [0, 0, 255, 255]);
    }
}

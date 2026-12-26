//! The icons of apps, sharp at every scale.

use std::{io::Cursor, path::Path, sync::Arc};

use dwerg_services::media::cover;
use dwerg_ui::gpui::{
    App, Asset, DevicePixels, Hsla, ImageCacheError, Img, Pixels, RenderImage, Rgba, SharedString, Styled, StyledImage,
    SvgSize, Window, img, size,
};
use image::{Frame, RgbaImage, imageops::FilterType};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::look::Look;

/// The icon of an app, which can be drawn any number of times. One that is not there is the theme's icon for a program.
#[derive(Clone)]
pub struct AppIcon {
    wanted: Wanted,
    side: Pixels,
    ink: Hsla,
}

impl AppIcon {
    /// By its name in the icon theme or its path, which an installed app has said.
    pub fn new(name: &SharedString, side: Pixels, window: &Window, cx: &App) -> Self {
        let device = (side.as_f32() * window.scale_factor()).round() as u32;
        let wanted = Wanted {
            name: name.clone(),
            theme: nd_icons::theme_name().into(),
            side: device,
            ink: None,
            by_anyone: false,
        };
        Self { wanted, side, ink: Look::of(cx).overview.shell.text }.ink(Look::of(cx).overview.shell.text)
    }

    /// The name came with a message, for which an app does not have to be installed.
    pub fn by_anyone(mut self) -> Self {
        self.wanted.by_anyone = true;
        self
    }

    /// In this colour, when it is one that takes the colour of the text.
    pub fn ink(mut self, ink: Hsla) -> Self {
        let is_symbolic = Path::new(&*self.wanted.name)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.trim_end_matches(".svg").ends_with("-symbolic"));
        self.ink = ink;
        self.wanted.ink = is_symbolic.then(|| {
            let Rgba { r, g, b, .. } = ink.to_rgb();
            [b, g, r].map(|part| (part * 255.).round() as u8)
        });
        self
    }

    /// Draws it.
    pub fn draw(&self) -> Img {
        let Self { wanted, side, ink } = self.clone();
        img(move |window: &mut Window, cx: &mut App| window.use_asset::<File>(&wanted, cx))
            .size(side)
            .with_fallback(move || glyph(Glyph::of(Icon::AppWindow), side, ink, nd_adwaita::button::STROKE))
    }
}

#[derive(Clone, Hash)]
struct Wanted {
    name: SharedString,
    theme: SharedString,
    /// In pixels of the display.
    side: u32,
    /// Blue, green and red of one that has no colours of its own.
    ink: Option<[u8; 3]>,
    /// Whether anybody can have said the name.
    by_anyone: bool,
}

enum File {}

impl Asset for File {
    type Source = Wanted;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(wanted: Wanted, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let missing = || ImageCacheError::Asset(format!("no icon {:?}", wanted.name).into());
            let read = |name: &str| {
                let file = nd_icons::app_icon(name, wanted.side, 1).ok_or_else(missing)?;
                let bytes = std::fs::read(&file).map_err(|error| ImageCacheError::Io(Arc::new(error)))?;
                Ok::<_, ImageCacheError>((file, bytes))
            };
            let (mut file, mut bytes) = read(&wanted.name)?;
            if wanted.by_anyone && Path::new(&*wanted.name).is_absolute() && is_svg(&file) && !is_plain(&bytes) {
                // The one of an app whose icon is missing.
                (file, bytes) = read("")?;
            }
            if !is_svg(&file) {
                return raster(&bytes, wanted.side).ok_or_else(missing);
            }
            // GPUI draws an SVG at the size it says it has, which is not this one.
            let side = DevicePixels(wanted.side as i32);
            let svg = renderer.parse_svg(&bytes)?;
            let image = renderer.render_parsed(&svg, SvgSize::Fit(size(side, side)))?;
            Ok(wanted.ink.and_then(|ink| inked(&image, ink)).unwrap_or(image))
        }
    }
}

/// A picture made of pixels, no larger than it is shown: it is kept for as long as the shell runs.
fn raster(bytes: &[u8], side: u32) -> Option<Arc<RenderImage>> {
    let whole = cover::picture(Cursor::new(bytes)).ok()?;
    let is_larger = whole.width().max(whole.height()) > side;
    let fits = if is_larger { whole.resize(side.max(1), side.max(1), FilterType::CatmullRom) } else { whole };
    let mut pixels = fits.into_rgba8();
    // GPUI has blue first.
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

/// The same shape in one colour.
fn inked(image: &RenderImage, ink: [u8; 3]) -> Option<Arc<RenderImage>> {
    let (size, mut pixels) = (image.size(0), image.as_bytes(0)?.to_vec());
    pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[..3].copy_from_slice(&ink));
    let pixels = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

/// Whether an SVG is as large as it looks and names no other file. One that is compressed, or has such a one in a picture or
/// a word of its own, can become as many bytes as there is memory for.
fn is_plain(svg: &[u8]) -> bool {
    const OTHERS: [&str; 5] = ["<image", ":image", "<feImage", ":feImage", "<!ENTITY"];
    std::str::from_utf8(svg).is_ok_and(|text| !OTHERS.iter().any(|other| text.contains(other)))
}

fn is_svg(file: &Path) -> bool {
    file.extension().is_some_and(|kind| kind == "svg" || kind == "svgz")
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, ImageFormat, Rgba};

    use super::*;

    #[test]
    fn an_svg_of_an_app_has_nothing_else_in_it() {
        let svg =
            |inside: &str| is_plain(format!("<svg xmlns:x=\"http://www.w3.org/1999/xlink\">{inside}</svg>").as_bytes());
        assert!(svg("<path d=\"M0 0h16v16z\"/>"));
        assert!(!svg("<image href=\"/dev/zero\"/>") && !svg("<s:image x:href=\"data:image/svg+xml;base64,H4sI\"/>"));
        assert!(!svg("<filter><feImage href=\"a.svg\"/></filter>"));
        assert!(!is_plain(b"<!DOCTYPE svg [<!ENTITY a \"&b;&b;\">]><svg/>"));
        assert!(!is_plain(&[0x1f, 0x8b, 8, 0]), "it is compressed");
    }

    #[test]
    fn a_picture_is_kept_no_larger_than_it_is_shown() {
        let drawn = |width, height| {
            let mut file = Cursor::new(Vec::new());
            let picture = RgbaImage::from_pixel(width, height, Rgba([200, 100, 50, 255]));
            DynamicImage::from(picture).write_to(&mut file, ImageFormat::Png).unwrap();
            raster(file.get_ref(), 48).map(|image| {
                let size = image.size(0);
                ([size.width.0, size.height.0], image.as_bytes(0).unwrap()[..4].to_vec())
            })
        };
        let blue_first = || vec![50, 100, 200, 255];
        assert_eq!(drawn(1000, 500), Some(([48, 24], blue_first())));
        assert_eq!(drawn(20, 30), Some(([20, 30], blue_first())));
    }
}

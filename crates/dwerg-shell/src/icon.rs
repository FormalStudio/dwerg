//! The icons of apps, sharp at every scale.

use std::{path::Path, sync::Arc};

use dwerg_ui::gpui::{
    App, Asset, DevicePixels, Hsla, Image, ImageCacheError, ImageFormat, Img, Pixels, RenderImage, Rgba, SharedString,
    Styled, StyledImage, SvgSize, Window, img, size,
};
use image::{Frame, RgbaImage};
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
    /// By its name in the icon theme or its path.
    pub fn new(name: &SharedString, side: Pixels, window: &Window, cx: &App) -> Self {
        let device = (side.as_f32() * window.scale_factor()).round() as u32;
        let wanted = Wanted { name: name.clone(), theme: nd_icons::theme_name().into(), side: device, ink: None };
        Self { wanted, side, ink: Look::of(cx).overview.shell.text }.ink(Look::of(cx).overview.shell.text)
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
}

enum File {}

impl Asset for File {
    type Source = Wanted;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(wanted: Wanted, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let missing = || ImageCacheError::Asset(format!("no icon {:?}", wanted.name).into());
            let file = nd_icons::app_icon(&wanted.name, wanted.side, 1).ok_or_else(missing)?;
            let bytes = std::fs::read(&file).map_err(|error| ImageCacheError::Io(Arc::new(error)))?;
            match format(&file) {
                // GPUI draws an SVG at the size it says it has, which is not this one.
                Some(ImageFormat::Svg) => {
                    let side = DevicePixels(wanted.side as i32);
                    let svg = renderer.parse_svg(&bytes)?;
                    let image = renderer.render_parsed(&svg, SvgSize::Fit(size(side, side)))?;
                    Ok(wanted.ink.and_then(|ink| inked(&image, ink)).unwrap_or(image))
                }
                Some(format) => {
                    let image = Image::from_bytes(format, bytes).to_image_data(renderer);
                    image.map_err(|error| ImageCacheError::Other(Arc::new(error)))
                }
                None => Err(missing()),
            }
        }
    }
}

/// The same shape in one colour.
fn inked(image: &RenderImage, ink: [u8; 3]) -> Option<Arc<RenderImage>> {
    let (size, mut pixels) = (image.size(0), image.as_bytes(0)?.to_vec());
    pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[..3].copy_from_slice(&ink));
    let pixels = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

fn format(file: &Path) -> Option<ImageFormat> {
    match file.extension()?.to_str()? {
        "svg" | "svgz" => Some(ImageFormat::Svg),
        "png" => Some(ImageFormat::Png),
        "webp" => Some(ImageFormat::Webp),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "ico" => Some(ImageFormat::Ico),
        _ => None,
    }
}

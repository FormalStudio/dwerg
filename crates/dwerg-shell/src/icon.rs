//! The icons of apps, sharp at every scale.

use std::{path::Path, sync::Arc};

use dwerg_ui::gpui::{
    App, Asset, DevicePixels, Image, ImageCacheError, ImageFormat, IntoElement, Pixels, RenderImage, SharedString,
    Styled, StyledImage, SvgSize, Window, img, size,
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::look::Look;

/// The icon of an app, by its name in the icon theme or its path. One that is not there is the theme's icon for a
/// program.
pub fn app_icon(name: &SharedString, side: Pixels, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let device = (side.as_f32() * window.scale_factor()).round() as u32;
    let wanted = Wanted { name: name.clone(), theme: nd_icons::theme_name().into(), side: device };
    let ink = Look::of(cx).overview.shell.text;
    img(move |window: &mut Window, cx: &mut App| window.use_asset::<AppIcon>(&wanted, cx)).size(side).with_fallback(
        move || glyph(Glyph::of(Icon::AppWindow), side, ink, nd_adwaita::button::STROKE).into_any_element(),
    )
}

#[derive(Clone, Hash)]
struct Wanted {
    name: SharedString,
    theme: SharedString,
    /// In pixels of the display.
    side: u32,
}

enum AppIcon {}

impl Asset for AppIcon {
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
                    Ok(renderer.render_parsed(&svg, SvgSize::Fit(size(side, side)))?)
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

//! Material colors for the shell. The caller supplies the accent or a thumbnail of the wallpaper.
#![warn(missing_docs)]

pub mod qt;
pub mod wallpaper;

pub use material_colors::dynamic_color::Variant;
use material_colors::{color::Rgb, dynamic_color::DynamicScheme, image::extract_color, scheme::Scheme};

/// Rank the colors in a small RGB thumbnail for use as a palette seed.
pub fn seed(pixels: impl Iterator<Item = [u8; 3]>) -> Option<[u8; 3]> {
    let pixels: Vec<_> = pixels.map(|[r, g, b]| Rgb::new(r, g, b)).collect();
    if pixels.is_empty() {
        return None;
    }
    let Rgb { red, green, blue } = extract_color(&pixels);
    Some([red, green, blue])
}

/// Paired backgrounds and foregrounds in the shell's token names.
pub fn palette([r, g, b]: [u8; 3], variant: Variant, dark: bool) -> impl Iterator<Item = (&'static str, String)> {
    let colors = Scheme::from(DynamicScheme::by_variant(Rgb::new(r, g, b), &variant, dark, None));
    [
        ("window", colors.surface),
        ("view", colors.surface_container_lowest),
        ("sidebar", colors.surface_container_low),
        ("window-card", colors.surface_container),
        ("surface", colors.surface_container),
        ("card", colors.surface_container_high),
        // The shell derives three distinct control states from the surface and its text.
        ("bar", colors.surface),
        ("on-bar", colors.on_surface),
        ("border", colors.outline_variant),
        ("text", colors.on_surface),
        ("text-second", colors.on_surface_variant),
        ("accent", colors.primary),
        ("on-accent", colors.on_primary),
        ("focus", colors.primary),
        ("danger", colors.error),
        // The volume and workspace indicators are dark in both schemes.
        ("osd", if dark { colors.surface_container_high } else { colors.inverse_surface }),
        ("on-osd", if dark { colors.on_surface } else { colors.inverse_on_surface }),
    ]
    .into_iter()
    .map(|(key, rgb)| (key, format!("#{:06x}", rgb.as_u32())))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn accent_and_surface_follow_style_and_scheme() {
        let from = |variant, dark| palette([255, 0, 0], variant, dark).collect::<BTreeMap<_, _>>();
        let light = from(Variant::Vibrant, false);
        let dark = from(Variant::Vibrant, true);
        let grey = from(Variant::Monochrome, true);
        assert!(light["surface"] > dark["surface"]);
        assert!(light["text"] < dark["text"]);
        assert_ne!(grey["accent"], dark["accent"]);
        assert_eq!(seed([[255, 0, 0]; 8].into_iter()), Some([255, 0, 0]));
        assert_eq!(seed(std::iter::empty()), None);
    }
}

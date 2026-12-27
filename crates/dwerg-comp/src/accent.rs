//! The colour of what the desktop draws itself for the user's hand and eye.

use dwerg_scene::Color;
use dwerg_settings::Appearance;

/// The theme's own, or else the user's.
pub(crate) fn of(appearance: &Appearance) -> Color {
    let of_theme = appearance.colours.get("accent").map(|colour| {
        let [red, green, blue, _] = colour.rgba();
        [red, green, blue]
    });
    let [r, g, b] = of_theme.unwrap_or_else(|| appearance.accent_rgb()).map(|part| f32::from(part) / 255.);
    Color { r, g, b, a: 1. }
}

/// The same on something dark: this much nearer to white.
pub(crate) fn on_dark(appearance: &Appearance) -> Color {
    let Color { r, g, b, a } = of(appearance);
    let lighter = |part: f32| part + (1. - part) * 0.22;
    Color { r: lighter(r), g: lighter(g), b: lighter(b), a }
}

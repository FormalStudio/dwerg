//! The colour of what the desktop draws itself for the user's hand and eye.

use dwerg_scene::Color;

/// GNOME's blue.
pub(crate) const ACCENT: Color = Color { r: 0.208, g: 0.518, b: 0.894, a: 1. };

/// The same on something dark: this much nearer to white.
pub(crate) const ON_DARK: Color = lighter(ACCENT, 0.22);

const fn lighter(color: Color, by: f32) -> Color {
    let Color { r, g, b, a } = color;
    Color { r: r + (1. - r) * by, g: g + (1. - g) * by, b: b + (1. - b) * by, a }
}

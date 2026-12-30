//! How high the dash is. The shell draws it and the overview leaves room for it, so both have it from here.

/// The sizes of icons. GNOME goes on down to 16, where one can hardly be told from another. Ours scroll instead.
const ICONS: [f64; 3] = [64., 48., 32.];
/// Between the dash's edge and a tile.
pub const PADDING: f64 = 12.;
/// Between an icon and its tile's edge.
pub const INSET: f64 = 6.;
/// Between the dash and the output's edges.
pub const FREE: f64 = 12.;
/// How much of the output's height the dash may take, with what is free under it.
const SHARE: f64 = 0.16;

/// The sizes that icons can have, up to `largest` (`dock.icon-size`), that one first.
pub fn icons(largest: Option<u32>) -> impl Iterator<Item = f64> {
    let largest = largest.map_or(ICONS[0], |largest| largest.max(16).into());
    std::iter::once(largest).chain(ICONS.into_iter().filter(move |icon| *icon < largest))
}

/// The size they have where none of those fits.
pub fn smallest(largest: Option<u32>) -> f64 {
    icons(largest).fold(f64::INFINITY, f64::min)
}

/// Whether a dash this high can be on an output this high.
pub fn fits(height: f64, output: f64) -> bool {
    height + FREE <= output * SHARE
}

/// What the dash takes of an output this high at most, with what is free under it.
pub fn room(output: f64, largest: Option<u32>) -> f64 {
    let height = |icon: f64| icon + 2. * (INSET + PADDING);
    let fitting = icons(largest).map(height).find(|height| fits(*height, output));
    fitting.unwrap_or_else(|| height(smallest(largest))) + FREE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_low_output_has_room_for_the_smallest_dash_too() {
        for (output, largest, takes) in [
            (1080., None, 112.),
            (690., None, 96.),
            (480., None, 80.),
            (360., None, 80.),
            (360., Some(24), 72.),
            (1080., Some(96), 144.),
            (800., Some(96), 112.),
        ] {
            assert_eq!(room(output, largest), takes, "{output} high, {largest:?}");
        }
    }
}

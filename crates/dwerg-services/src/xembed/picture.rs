//! What an icon window looks like, from what the X server has of it.

/// What is behind an icon without an alpha channel. An icon draws over it at its edges, so it is as dark as the bar, and few
/// pictures have this very colour.
pub(super) const BEHIND: u32 = 0x01_02_03;

/// A picture as the bus has it: width, height, and four bytes for each pixel with the alpha first.
pub(super) type Picture = (i32, i32, Vec<u8>);

/// Makes the picture of pixels in 32 bits each, or none where there is nothing to see. `has_alpha` for a window with 32 bits of
/// colour, which are premultiplied.
pub(super) fn picture(pixels: &[u32], width: usize, has_alpha: bool) -> Option<Picture> {
    if width == 0 || pixels.is_empty() || !pixels.len().is_multiple_of(width) {
        return None;
    }
    let height = pixels.len() / width;
    let straight: Vec<u32> = if !has_alpha {
        pixels.iter().map(|pixel| pixel & 0xff_ffff).map(|c| if c == BEHIND { 0 } else { c | 0xff00_0000 }).collect()
    } else if pixels.iter().any(|pixel| pixel >> 24 != 0) {
        pixels.iter().map(|pixel| divided(*pixel)).collect()
    } else {
        without_ground(pixels, width)
    };
    if straight.iter().all(|pixel| pixel >> 24 == 0) {
        return None;
    }
    let bytes = straight.into_iter().flat_map(u32::to_be_bytes).collect();
    Some((i32::try_from(width).ok()?, i32::try_from(height).ok()?, bytes))
}

fn divided(pixel: u32) -> u32 {
    let alpha = pixel >> 24;
    if alpha == 0 {
        return 0;
    }
    let part = |shift: u32| ((((pixel >> shift & 0xff) * 255 + alpha / 2) / alpha).min(255)) << shift;
    alpha << 24 | part(16) | part(8) | part(0)
}

/// Some programs take a window with an alpha channel and never write one. What is black from the edge on was not drawn there.
fn without_ground(pixels: &[u32], width: usize) -> Vec<u32> {
    let height = pixels.len() / width;
    let mut made: Vec<u32> = pixels.iter().map(|pixel| pixel | 0xff00_0000).collect();
    let is_edge = |i: &usize| {
        let (x, y) = (i % width, i / width);
        x == 0 || y == 0 || x + 1 == width || y + 1 == height
    };
    let mut open: Vec<usize> = (0..pixels.len()).filter(is_edge).collect();
    while let Some(i) = open.pop() {
        if pixels[i] != 0 || made[i] == 0 {
            continue;
        }
        made[i] = 0;
        let (x, y) = (i % width, i / width);
        let beside = [
            (x > 0).then(|| i - 1),
            (x + 1 < width).then(|| i + 1),
            (y > 0).then(|| i - width),
            (y + 1 < height).then(|| i + width),
        ];
        open.extend(beside.into_iter().flatten());
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(pixels: &[u32], width: usize, has_alpha: bool) -> Option<Vec<u32>> {
        let (_, _, bytes) = picture(pixels, width, has_alpha)?;
        Some(bytes.as_chunks().0.iter().copied().map(u32::from_be_bytes).collect())
    }

    #[test]
    fn a_window_with_an_alpha_channel_has_its_own_and_is_divided_by_it() {
        assert_eq!(made(&[0x8040_0000, 0, 0xff12_3456, 0], 2, true), Some(vec![0x8080_0000, 0, 0xff12_3456, 0]));
    }

    #[test]
    fn what_is_behind_an_icon_without_one_is_not_a_part_of_it() {
        // The upper byte of these is not a part of the pixel.
        let there = [BEHIND, 0x7700_0000, 0x00ff_0000, BEHIND | 0xff00_0000];
        assert_eq!(made(&there, 2, false), Some(vec![0, 0xff00_0000, 0xffff_0000, 0]));
    }

    #[test]
    fn an_alpha_channel_that_nobody_wrote_is_none() {
        const RED: u32 = 0xff_0000;
        let ring = [0, 0, 0, 0, 0, 0, RED, RED, RED, 0, 0, RED, 0, RED, 0, 0, RED, RED, RED, 0, 0, 0, 0, 0, 0];
        let is = made(&ring, 5, true).unwrap();
        assert_eq!((is[0], is[6], is[12]), (0, 0xffff_0000, 0xff00_0000), "the hole in the ring is black");
    }

    #[test]
    fn a_window_on_which_nothing_is_drawn_has_no_picture() {
        assert_eq!((made(&[BEHIND; 4], 2, false), made(&[0; 4], 2, true), made(&[], 0, true)), (None, None, None));
    }
}

//! Terminal cells move independently. Only the reveal runs at animation speed.
//! Each cycle ends on the exact shaped lettering, then sleeps until the next one.
use std::hash::{BuildHasher, RandomState};

use super::art::GLYPHS;
use crate::desktop::Pixels;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Effect {
    Decrypt,
    Rain,
    Expand,
    Slide,
    Scatter,
    Rings,
    Sweep,
    Waves,
    Beams,
    Pour,
}

impl Effect {
    pub(super) fn pick(previous: Option<Self>) -> Self {
        use Effect::*;
        let choices = [Decrypt, Rain, Expand, Slide, Scatter, Rings, Sweep, Waves, Beams, Pour];
        let count = choices.len() - usize::from(previous.is_some());
        let index = RandomState::new().hash_one(()) as usize % count;
        if Some(choices[index]) == previous { choices[count] } else { choices[index] }
    }
}

pub(super) struct Cell {
    pub x: usize,
    pub y: usize,
    pub glyph: usize,
    pub color: [u8; 3],
}

pub(super) struct Banner {
    pub size: (u32, u32),
    pub cells: Vec<Cell>,
}

impl Banner {
    pub fn paint(&self, effect: Effect, progress: f32) -> Pixels {
        use Effect::*;
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut data = vec![0; w * h * 4];
        let frame = (progress * 20.) as u32;
        for cell in &self.cells {
            let (x, y) = (cell.x as f32 / w as f32, cell.y as f32 / h as f32);
            let hash = |key: u32| {
                let mut n = key ^ (effect as u32 + 1).wrapping_mul(0x9e3779b9);
                n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
                n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
                n ^ (n >> 16)
            };
            let seed = hash((cell.y * w + cell.x) as u32);
            let random = seed as f32 / u32::MAX as f32;
            let col = hash(cell.x as u32) as f32 / u32::MAX as f32;
            let row = hash(cell.y as u32) as f32 / u32::MAX as f32;
            let distance = ((x - 0.5).hypot(y - 0.5) * 1.414).min(1.);
            let delay = match effect {
                Decrypt | Scatter => random,
                Rain => col * 0.45 + y * 0.55,
                Expand => (x * 2. - 1.).abs(),
                Slide => row,
                Rings => distance,
                Sweep => 0.75 * x + 0.25 * y,
                Waves => x * 0.7 + 0.15 * (1. + (y * 9.).sin()),
                Beams => col.min(row),
                Pour => 0.65 * (1. - y) + 0.35 * col,
            };
            let t = ((progress * 1.1 + 0.12 - 0.64 * delay) / 0.56).clamp(0., 1.);
            let remaining = 0.9 * (1. - t).powi(3);
            let (dx, dy) = match effect {
                Slide => (if row < 0.5 { -x } else { 1. - x }, 0.),
                Expand => (0.5 - x, 0.),
                Scatter => (col - x, row - y),
                Pour => (0., -y),
                Waves => (0., (y * 9. + progress * 13.).sin() * 0.22),
                Rings => (x - 0.5, y - 0.5),
                _ => (0., 0.),
            };
            let px = ((x + dx * remaining) * w as f32).round().clamp(0., (w - 5) as f32) as usize;
            let py = ((y + dy * remaining) * h as f32).round().clamp(0., (h - 7) as f32) as usize;
            let noise = matches!(effect, Decrypt | Rain | Beams) && t < 0.7;
            let glyph = if noise { 1 + (seed ^ frame) as usize % (GLYPHS.len() - 1) } else { cell.glyph };
            let light = match effect {
                Rain => [99, 255, 164],
                Beams => [255, 188, 82],
                Decrypt => [115, 222, 255],
                _ => [250, 246, 255],
            };
            let flare = 1. - (2. * t - 1.).abs();
            let gain = 0.18 + 0.82 * (t * 2.).min(1.);
            let mut color = [255; 4];
            for i in 0..3 {
                color[i] = ((cell.color[i] as f32 * (1. - flare) + light[i] as f32 * flare) * gain).round() as u8;
            }
            for (r, bits) in GLYPHS[glyph].iter().enumerate() {
                for c in 0..5 {
                    if bits & (1 << (4 - c)) != 0 {
                        let at = ((py + r) * w + px + c) * 4;
                        data[at..at + 4].copy_from_slice(&color);
                    }
                }
            }
        }
        Pixels { size: self.size, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;
    #[test]
    fn every_reveal_moves_then_settles_on_the_same_letters() {
        let banner = super::super::art::banner("Dwerg", 2);
        let target = banner.paint(Decrypt, 1.);
        let mut frames = std::collections::HashSet::new();
        for effect in [Decrypt, Rain, Expand, Slide, Scatter, Rings, Sweep, Waves, Beams, Pour] {
            assert_ne!(Effect::pick(Some(effect)), effect);
            let start = banner.paint(effect, 0.);
            let middle = banner.paint(effect, 0.42);
            assert_ne!(start.data, middle.data);
            assert_ne!(middle.data, target.data);
            assert!(frames.insert(middle.data));
            assert_eq!(banner.paint(effect, 1.).data, target.data);
        }
    }
}

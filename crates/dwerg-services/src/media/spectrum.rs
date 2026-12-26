//! What the six bars of Now Playing make of sound. `docs/design/now-playing/spec.md` has the numbers.
//!
//! The loudness curve is older than Dwerg and has a licence of its own, in `NOTICE.md` beside this file.

use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};

/// How many bars there are.
pub const BANDS: usize = 6;

/// Samples a second that the analysis takes.
pub const RATE: u32 = 24_000;

/// A height for each bar from the low tones to the high ones, 0 to 1.
pub type Heights = [f32; BANDS];

/// Samples that are looked at together, a power of two.
const WINDOW: usize = 1024;
/// The tones of the first bar begin at the one and those of the last end at the other.
const LOWEST: f32 = 50.;
const HIGHEST: f32 = 10_000.;

// The gain follows the loudest band, so that a quiet track fills the bars as well: up in this time, and down by 20 dB in that.
const ATTACK: f32 = 0.12;
const RELEASE: f32 = 4.;
const LEAST_GAIN: f32 = 0.01;
const LOUD: f32 = 0.8;
const KNEE: f32 = 0.6;
const POWER: f32 = 0.7;

const RISES: f32 = 0.03;
const FALLS: f32 = 0.09;
/// What is nearer to where it goes does not move any more.
const STILL: f32 = 0.002;

/// Hears one stream.
pub struct Spectrum {
    samples: [f32; WINDOW],
    /// Nothing before the first block.
    gain: Option<f32>,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self { samples: [0.; WINDOW], gain: None }
    }
}

impl Spectrum {
    /// Takes in what has come since the last time and says how high the bars are for it.
    pub fn hear(&mut self, block: &[f32]) -> Heights {
        let new = &block[block.len().saturating_sub(WINDOW)..];
        self.samples.copy_within(new.len().., 0);
        self.samples[WINDOW - new.len()..].copy_from_slice(new);
        let levels = bands(&self.samples);
        let peak = levels.into_iter().fold(0., f32::max);
        let seconds = new.len() as f32 / RATE as f32;
        let gain = match self.gain {
            None => peak,
            Some(gain) if peak > gain => gain + (peak - gain) * (1. - (-seconds / ATTACK).exp()),
            Some(gain) => peak.max(gain * 10_f32.powf(-seconds / RELEASE)),
        };
        let gain = gain.max(LEAST_GAIN);
        self.gain = Some(gain);
        levels.map(|level| height(level / gain))
    }
}

/// The loudest tone of each band, with 3 dB more an octave, since music has that much less.
fn bands(samples: &[f32; WINDOW]) -> Heights {
    let hann = |i: usize| 0.5 - 0.5 * (TAU * i as f32 / (WINDOW - 1) as f32).cos();
    let mut tones = [(0., 0.); WINDOW];
    for (i, (tone, sample)) in tones.iter_mut().zip(samples).enumerate() {
        tone.0 = sample * hann(i);
    }
    transform(&mut tones);
    let border = |band: usize| LOWEST * (HIGHEST / LOWEST).powf(band as f32 / BANDS as f32);
    let tone = |frequency: f32| (frequency * WINDOW as f32 / RATE as f32).round() as usize;
    std::array::from_fn(|band| {
        let (from, to) = (border(band), border(band + 1));
        let tones = &tones[tone(from)..tone(to).max(tone(from) + 1)];
        let loudest = tones.iter().map(|(re, im)| re.hypot(*im)).fold(0., f32::max);
        loudest * 4. / WINDOW as f32 * (from / LOWEST).sqrt()
    })
}

/// The Fourier transform, in place.
fn transform(values: &mut [(f32, f32); WINDOW]) {
    for i in 0..WINDOW {
        let j = i.reverse_bits() >> (usize::BITS - WINDOW.trailing_zeros());
        if i < j {
            values.swap(i, j);
        }
    }
    let mut half = 1;
    while half < WINDOW {
        for k in 0..half {
            let (sin, cos) = (-PI * k as f32 / half as f32).sin_cos();
            for i in (k..WINDOW).step_by(half * 2) {
                let ((re, im), (a, b)) = (values[i], values[i + half]);
                let (a, b) = (a * cos - b * sin, a * sin + b * cos);
                values[i] = (re + a, im + b);
                values[i + half] = (re - a, im - b);
            }
        }
        half *= 2;
    }
}

/// How high a bar is for a level, with 1 as loud as the gain.
fn height(level: f32) -> f32 {
    let height = level.powf(POWER) * LOUD;
    if height <= KNEE { height } else { KNEE + (1. - KNEE) * (1. - (-(height - KNEE) / (1. - KNEE)).exp()) }
}

/// Moves the bars towards where they go, by the time since the last step. Returns whether they are still on their way.
pub fn step(bars: &mut Heights, to: &Heights, since: Duration) -> bool {
    let mut moves = false;
    for (bar, to) in bars.iter_mut().zip(to) {
        let gap = to - *bar;
        *bar += gap * (1. - (-since.as_secs_f32() / if gap > 0. { RISES } else { FALLS }).exp());
        moves |= gap.abs() > STILL;
    }
    moves
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f32, loud: f32, samples: usize) -> Vec<f32> {
        (0..samples).map(|i| loud * (TAU * frequency * i as f32 / RATE as f32).sin()).collect()
    }

    #[track_caller]
    fn near(ours: Heights, theirs: Heights) {
        let is_near = ours.iter().zip(theirs).all(|(ours, theirs)| (ours - theirs).abs() < 0.006);
        assert!(is_near, "{ours:?} {theirs:?}");
    }

    /// The numbers of the extension's own code.
    #[test]
    fn a_tone_lights_its_band_as_in_the_extension() {
        let first = |frequency| Spectrum::default().hear(&tone(frequency, 1., WINDOW));
        near(first(200.), [0.01, 0.757, 0.04, 0., 0., 0.]);
        near(first(1000.), [0., 0., 0., 0.757, 0., 0.]);
        assert_eq!(Spectrum::default().hear(&[0.; 480]), [0.; BANDS]);
    }

    #[test]
    fn a_quiet_track_fills_the_bars_after_a_loud_one() {
        let mut spectrum = Spectrum::default();
        let mut hear = |loud, seconds: usize| {
            let sound = tone(1000., loud, RATE as usize * seconds);
            sound.chunks(480).map(|block| spectrum.hear(block)[3]).fold((0_f32, 0.), |(most, _), h| (most.max(h), h))
        };
        assert!((hear(0.5, 1).1 - 0.757).abs() < 0.01);
        // It is 20 dB quieter, so the gain needs its 4 seconds.
        assert!(hear(0.05, 1).1 < 0.4);
        assert!((hear(0.05, 4).1 - 0.757).abs() < 0.01);
        assert!(hear(0.5, 1).0 > 0.8, "a sudden loud one goes above for a moment");
    }

    #[test]
    fn a_block_larger_than_the_window_gives_its_end() {
        let mut long = tone(200., 1., 5000);
        long.extend(tone(1000., 1., WINDOW));
        near(Spectrum::default().hear(&long), [0., 0., 0., 0.757, 0., 0.]);
    }

    #[test]
    fn the_bars_rise_faster_than_they_fall_and_come_to_rest() {
        let since = Duration::from_millis(33);
        let mut bars = [0.; BANDS];
        assert!(step(&mut bars, &[1.; BANDS], since));
        assert!((bars[0] - 0.667).abs() < 0.001, "{bars:?}");
        let mut bars = [1.; BANDS];
        assert!(step(&mut bars, &[0.; BANDS], since));
        assert!((bars[0] - 0.693).abs() < 0.001, "{bars:?}");
        let steps = (0..100).take_while(|_| step(&mut bars, &[0.; BANDS], since)).count();
        assert_eq!(steps, 16);
    }
}

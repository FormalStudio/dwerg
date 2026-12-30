//! The profile of a display: which colours it has, and how it answers to a value.

use std::{fs::File, io::Read as _, path::Path};

use moxcms::{ColorProfile, DataColorSpace, ProfileClass, ToneReprCurve};

/// One with a table for everything has two megabytes. Whatever is larger than this is something else.
const MOST: u64 = 16 << 20;

/// How finely a curve is kept.
const POINTS: usize = 4096;

pub type Matrix = [[f64; 3]; 3];

/// Why a file cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum NoProfile {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("it is too large for a profile")]
    Large,
    #[error("it is not a profile: {0}")]
    Not(String),
    #[error("it is not of a display with red, green and blue and a curve for each")]
    Other,
}

/// A curve from 0 to 1 that never falls.
#[derive(Debug, PartialEq)]
struct Curve(Vec<f32>);

impl Curve {
    fn new(mut values: Vec<f32>) -> Option<Self> {
        let mut most = 0_f32;
        for value in &mut values {
            if !value.is_finite() {
                return None;
            }
            most = most.max(value.clamp(0., 1.));
            *value = most;
        }
        (values.len() > 1 && most > 0.).then_some(Self(values))
    }

    fn at(&self, x: f64) -> f64 {
        let last = self.0.len() - 1;
        let place = x.clamp(0., 1.) * last as f64;
        let (index, share) = ((place as usize).min(last - 1), place - (place as usize).min(last - 1) as f64);
        let (from, to) = (f64::from(self.0[index]), f64::from(self.0[index + 1]));
        from + (to - from) * share
    }

    /// Where it has this value.
    fn back(&self, y: f64) -> f64 {
        // Not every one gets as far as 1.
        let y = y * f64::from(self.0[self.0.len() - 1]);
        let index = self.0.partition_point(|value| f64::from(*value) < y).clamp(1, self.0.len() - 1);
        let (from, to) = (f64::from(self.0[index - 1]), f64::from(self.0[index]));
        let share = if to > from { ((y - from) / (to - from)).clamp(0., 1.) } else { 0. };
        ((index - 1) as f64 + share) / (self.0.len() - 1) as f64
    }
}

/// How the values of a picture are meant.
pub fn light(value: f64) -> f64 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

/// What is known of a display.
#[derive(Debug, PartialEq)]
pub struct Profile {
    /// The light it makes of a value, for each channel.
    answers: [Curve; 3],
    /// From the light of a picture to that of its own three colours.
    matrix: Matrix,
    /// What was measured to make its greys grey. It was in use while the rest was measured.
    corrects: Option<[Curve; 3]>,
}

impl Profile {
    /// Reads a file. That can take a while.
    pub fn read(path: &Path) -> Result<Self, NoProfile> {
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(NoProfile::Other);
        }
        let mut bytes = Vec::new();
        file.take(MOST + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MOST { Err(NoProfile::Large) } else { Self::parse(&bytes) }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, NoProfile> {
        let profile = ColorProfile::new_from_slice(bytes).map_err(|error| NoProfile::Not(error.to_string()))?;
        let is_displays = matches!(profile.profile_class, ProfileClass::DisplayDevice | ProfileClass::ColorSpace);
        if !is_displays || profile.color_space != DataColorSpace::Rgb || profile.pcs != DataColorSpace::Xyz {
            return Err(NoProfile::Other);
        }
        let curve = |curve: &Option<ToneReprCurve>| {
            let light = curve.as_ref()?.make_linear_evaluator().ok()?;
            Curve::new((0..POINTS).map(|point| light.evaluate_value(point as f32 / (POINTS - 1) as f32)).collect())
        };
        let own = invert(profile.colorant_matrix().v).ok_or(NoProfile::Other)?;
        let all = (curve(&profile.red_trc), curve(&profile.green_trc), curve(&profile.blue_trc));
        let (Some(red), Some(green), Some(blue)) = all else { return Err(NoProfile::Other) };
        Ok(Self {
            answers: [red, green, blue],
            matrix: times(own, ColorProfile::new_srgb().colorant_matrix().v),
            corrects: corrections(bytes),
        })
    }

    /// From the light of a picture to that of this display's colours.
    pub fn matrix(&self) -> Matrix {
        self.matrix
    }

    /// The value for a display that is to make this much light, from 0 to 1.
    pub fn value(&self, channel: usize, light: f64) -> f64 {
        let value = self.answers[channel].back(light.clamp(0., 1.));
        self.corrects.as_ref().map_or(value, |corrects| corrects[channel].at(value))
    }
}

pub fn times(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| (0..3).map(|at| a[row][at] * b[at][column]).sum()))
}

fn invert(m: Matrix) -> Option<Matrix> {
    let minor = |row: usize, column: usize| {
        let (r, c) = ([(row + 1) % 3, (row + 2) % 3], [(column + 1) % 3, (column + 2) % 3]);
        m[r[0]][c[0]] * m[r[1]][c[1]] - m[r[0]][c[1]] * m[r[1]][c[0]]
    };
    let whole: f64 = (0..3).map(|column| m[0][column] * minor(0, column)).sum();
    let there: Matrix = std::array::from_fn(|row| std::array::from_fn(|column| minor(column, row) / whole));
    (whole.abs() > 1e-6 && there.iter().flatten().all(|value| value.is_finite())).then_some(there)
}

/// The tag `vcgt`, which Apple has added to the format: either a table for each channel or a gamma with its two ends.
fn corrections(bytes: &[u8]) -> Option<[Curve; 3]> {
    let number =
        |bytes: &[u8], at: usize| Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let short = |bytes: &[u8], at: usize| Some(u16::from_be_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?));
    let tags = number(bytes, 128)?.min(200) as usize;
    let entry = (0..tags).map(|tag| 132 + tag * 12).find(|at| bytes.get(*at..at + 4) == Some(b"vcgt"))?;
    let (from, size) = (number(bytes, entry + 4)? as usize, number(bytes, entry + 8)? as usize);
    let tag = bytes.get(from..from.checked_add(size)?)?;
    if tag.get(..4)? != b"vcgt" {
        return None;
    }
    let curve = |channel: usize| match number(tag, 8)? {
        0 => {
            let [channels, count, wide] = [12, 14, 16].map(|at| short(tag, at).map(usize::from));
            let (channels, count, wide) = (channels?, count?, wide?);
            let first = 18 + if channels == 3 { channel * count * wide } else { 0 };
            let value = |at: usize| match wide {
                1 => tag.get(first + at).map(|value| f32::from(*value) / 255.),
                2 => short(tag, first + at * 2).map(|value| f32::from(value) / 65_535.),
                _ => None,
            };
            Curve::new((0..count).map(value).collect::<Option<_>>()?)
        }
        1 => {
            let fixed = |at: usize| Some(number(tag, 12 + channel * 12 + at * 4)? as i32 as f32 / 65_536.);
            let (gamma, least, most) = (fixed(0)?, fixed(1)?, fixed(2)?);
            let value = |point: usize| least + (most - least) * (point as f32 / 1023.).powf(gamma);
            Curve::new((0..1024).map(value).collect())
        }
        _ => None,
    };
    Some([curve(0)?, curve(1)?, curve(2)?])
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
pub mod tests {
    use super::*;

    /// A display whose colours are those of Display P3 and whose answer is a gamma for each channel.
    pub fn of_display(gammas: [f32; 3]) -> Vec<u8> {
        let mut profile = ColorProfile::new_display_p3();
        let curve = |gamma: f32| Some(ToneReprCurve::Lut(vec![(gamma * 256.) as u16]));
        (profile.red_trc, profile.green_trc, profile.blue_trc) = (curve(gammas[0]), curve(gammas[1]), curve(gammas[2]));
        profile.cicp = None;
        profile.encode().unwrap()
    }

    /// The same file with a tag more, at its end.
    pub fn with_tag(mut bytes: Vec<u8>, name: &[u8; 4], tag: &[u8]) -> Vec<u8> {
        let count = u32::from_be_bytes(bytes[128..132].try_into().unwrap());
        bytes[128..132].copy_from_slice(&(count + 1).to_be_bytes());
        for entry in 0..count as usize {
            let at = 132 + entry * 12 + 4;
            let from = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) + 12;
            bytes[at..at + 4].copy_from_slice(&from.to_be_bytes());
        }
        let end = 132 + count as usize * 12;
        let from = (bytes.len() + 12) as u32;
        let entry = [name.as_slice(), &from.to_be_bytes(), &(tag.len() as u32).to_be_bytes()].concat();
        bytes.splice(end..end, entry);
        bytes.extend(tag);
        let size = (bytes.len() as u32).to_be_bytes();
        bytes[..4].copy_from_slice(&size);
        bytes
    }

    /// A correction that leaves this much of each channel.
    pub fn table(tops: [f32; 3]) -> Vec<u8> {
        let mut tag = b"vcgt\0\0\0\0\0\0\0\0".to_vec();
        [3_u16, 256, 2].iter().for_each(|number| tag.extend(number.to_be_bytes()));
        for top in tops {
            (0..256).for_each(|at| tag.extend(((at as f32 / 255. * top * 65_535.) as u16).to_be_bytes()));
        }
        tag
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.002
    }

    #[test]
    fn the_profile_of_an_ordinary_display_changes_nothing() {
        let profile = Profile::parse(&ColorProfile::new_srgb().encode().unwrap()).unwrap();
        for (row, values) in profile.matrix().iter().enumerate() {
            assert!(values.iter().enumerate().all(|(column, value)| near(*value, f64::from(row == column))));
        }
        for step in 0..=255 {
            let value = f64::from(step) / 255.;
            assert!((0..3).all(|channel| near(profile.value(channel, light(value)), value)), "{value}");
        }
    }

    #[test]
    fn colours_and_curves_are_those_of_the_display() {
        let profile = Profile::parse(&of_display([1.8, 2.2, 2.4])).unwrap();
        for (channel, gamma) in [1.8, 2.2, 2.4].into_iter().enumerate() {
            for light in [0.01, 0.1, 0.5, 0.9, 1.] {
                let (got, expected) = (profile.value(channel, light), f64::powf(light, 1. / gamma));
                assert!(near(got, expected), "{channel} at {light}: {got} and not {expected}");
            }
        }
        // From sRGB to Display P3, as in CSS Color 4.
        let expected = [[0.8225, 0.1774, 0.], [0.0332, 0.9669, 0.], [0.0171, 0.0724, 0.9108]];
        for (got, said) in profile.matrix().iter().flatten().zip(expected.iter().flatten()) {
            assert!(near(*got, *said), "{:?}", profile.matrix());
        }
        let white: Vec<f64> = profile.matrix().iter().map(|row| row.iter().sum()).collect();
        assert!(white.iter().all(|sum| near(*sum, 1.)), "white stays white: {white:?}");
    }

    #[test]
    fn what_was_measured_for_grey_is_on_top() {
        let bytes = with_tag(of_display([2.2; 3]), b"vcgt", &table([1., 0.9, 0.8]));
        let profile = Profile::parse(&bytes).unwrap();
        for (channel, top) in [1., 0.9, 0.8].into_iter().enumerate() {
            assert!(near(profile.value(channel, 1.), top));
            assert!(near(profile.value(channel, 0.25), 0.25_f64.powf(1. / 2.2) * top));
        }
        let mut formula = b"vcgt\0\0\0\0\0\0\0\x01".to_vec();
        for number in [1., 0., 1., 2., 0., 1., 1., 0.1, 0.6_f32] {
            formula.extend(((number * 65_536.) as i32).to_be_bytes());
        }
        let profile = Profile::parse(&with_tag(of_display([1.; 3]), b"vcgt", &formula)).unwrap();
        assert!(
            near(profile.value(0, 0.5), 0.5) && near(profile.value(1, 0.5), 0.25) && near(profile.value(2, 0.5), 0.35)
        );
    }

    #[test]
    fn what_is_no_profile_of_a_display_is_refused() {
        assert!(matches!(Profile::parse(b"a picture"), Err(NoProfile::Not(_))));
        let whole = with_tag(of_display([2.2; 3]), b"vcgt", &table([1.; 3]));
        // A file that was cut off anywhere ends in an answer.
        (0..whole.len()).step_by(7).for_each(|end| drop(Profile::parse(&whole[..end])));
        let mut printer = whole;
        printer[12..16].copy_from_slice(b"prtr");
        assert!(matches!(Profile::parse(&printer), Err(NoProfile::Other)));
        assert!(matches!(Profile::read(Path::new("/nowhere/a.icc")), Err(NoProfile::Io(_))));
        assert!(matches!(Profile::read(Path::new("/proc")), Err(NoProfile::Other)));
    }
}

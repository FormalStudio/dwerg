//! White of another temperature.

/// White as it is without any of this.
pub const DAYLIGHT: f64 = 6500.;

/// What a display makes of its own light, so that its channels can be weakened by a number in the picture.
const GAMMA: f64 = 2.2;

/// How much of each of red, green and blue is left. For the values of a picture, as they are sent to a display.
pub type Gains = [f64; 3];

/// What is as far between two temperatures as it looks: people see steps of the same size in a million over them.
pub fn between(from: f64, to: f64, share: f64) -> f64 {
    1. / (1. / from + (1. / to - 1. / from) * share)
}

/// How far two temperatures are apart, in mireds. Less than five side by side are the same to people.
pub fn apart(one: f64, other: f64) -> f64 {
    (1e6 / one - 1e6 / other).abs()
}

/// The light of something that hot, in linear sRGB. Where it is on the diagram is by the cubic splines of Kim et al.
/// (US patent 7024034, expired), which are for 1667 to 25000 K.
fn glow(kelvin: f64) -> [f64; 3] {
    let t = 1000. / kelvin.clamp(1667., 25_000.);
    let x = if kelvin <= 4000. {
        ((-0.2661239 * t - 0.2343589) * t + 0.8776956) * t + 0.179910
    } else {
        ((-3.0258469 * t + 2.1070379) * t + 0.2226347) * t + 0.240390
    };
    let y = if kelvin <= 2222. {
        ((-1.1063814 * x - 1.34811020) * x + 2.18555832) * x - 0.20219683
    } else if kelvin <= 4000. {
        ((-0.9549476 * x - 1.37418593) * x + 2.09137015) * x - 0.16748867
    } else {
        ((3.0817580 * x - 5.87338670) * x + 3.75112997) * x - 0.37001483
    };
    let (x, z) = (x / y, (1. - x - y) / y);
    [
        3.2404542 * x - 1.5371385 - 0.4985314 * z,
        -0.9692660 * x + 1.8760108 + 0.0415560 * z,
        0.0556434 * x - 0.2040259 + 1.0572252 * z,
    ]
}

/// What turns the white of a display into this one, with nothing brighter than it was.
pub fn gains(kelvin: f64) -> Gains {
    let (here, day) = (glow(kelvin), glow(DAYLIGHT));
    let linear: [f64; 3] = std::array::from_fn(|channel| (here[channel] / day[channel]).max(0.));
    let most = linear.into_iter().fold(f64::MIN_POSITIVE, f64::max);
    linear.map(|gain| (gain / most).powf(1. / GAMMA))
}

/// The same for light itself, which is what a display without its curve gets.
pub fn linear(gains: Gains) -> Gains {
    gains.map(|gain| gain.powf(GAMMA))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// They are Planck's law integrated with the CIE 1931 observer, in steps of 5 nm, by a program of its own.
    #[test]
    fn white_has_the_colour_of_something_that_hot() {
        for (kelvin, expected) in [
            (1700., [1., 0.487, 0.]),
            (2700., [1., 0.6942, 0.3517]),
            (4000., [1., 0.8491, 0.6453]),
            (4700., [1., 0.9049, 0.7671]),
            (6500., [1., 1., 1.]),
            (10_000., [0.7963, 0.8671, 1.]),
        ] {
            let got = gains(kelvin);
            let far = got.iter().zip(expected).map(|(got, said)| (got - said).abs()).fold(0., f64::max);
            assert!(far < 0.013, "{kelvin} K: {got:?} and not {expected:?}");
        }
    }

    #[test]
    fn warmer_is_never_bluer_and_there_is_no_jump() {
        let all: Vec<_> = (1700..=10_000).step_by(10).map(|kelvin| gains(kelvin.into())).collect();
        for pair in all.windows(2) {
            let ratio = |gains: Gains| gains[2] / gains[0];
            assert!(ratio(pair[1]) >= ratio(pair[0]));
            assert!(pair[0].iter().zip(pair[1]).all(|(a, b)| (a - b).abs() < 0.06), "{pair:?}");
        }
    }

    #[test]
    fn the_middle_is_where_it_looks_like_the_middle() {
        assert_eq!(between(6500., 2700., 0.), 6500.);
        assert!((between(6500., 2700., 1.) - 2700.).abs() < 1e-9);
        let middle = between(6500., 2700., 0.5);
        assert!((apart(6500., middle) - apart(middle, 2700.)).abs() < 1e-9 && middle < 4600.);
    }
}

//! The drawing of a fingerprint: eight ridges that fill from the middle outwards. It is the same for every finger.

use nd::prelude::*;

/// How large the drawing is in its own units.
const SIDE: f32 = 96.;

type Point = (f32, f32);
type Curve = [Point; 4];

/// The ridges from the middle outwards.
const RIDGES: [&[Curve]; 8] = [
    &[[(47., 46.), (47., 61.), (42., 76.), (31., 86.)]],
    &[
        [(21., 79.), (32., 68.), (35., 58.), (35., 46.)],
        [(35., 46.), (35., 38.), (40., 33.), (47., 33.)],
        [(47., 33.), (54., 33.), (59., 38.), (59., 46.)],
        [(59., 46.), (59., 51.), (58.6, 55.), (58., 59.)],
    ],
    &[[(55., 71.), (52.6, 79.), (48., 86.), (43., 91.)]],
    &[
        [(12., 69.), (20., 61.), (23., 54.), (23., 46.)],
        [(23., 46.), (23., 32.), (33., 21.), (47., 21.)],
        [(47., 21.), (51., 21.), (55., 22.), (58., 23.6)],
    ],
    &[[(67., 32.), (70., 36.), (71., 41.), (71., 47.)], [(71., 47.), (71., 64.), (66., 79.), (57., 90.)]],
    &[[(6., 57.), (10., 53.), (11., 50.), (11., 45.)], [(11., 45.), (11., 39.), (12.5, 34.), (15., 29.)]],
    &[
        [(23., 19.), (29., 13.), (38., 9.), (47., 9.)],
        [(47., 9.), (68., 9.), (83., 25.), (83., 46.)],
        [(83., 46.), (83., 59.), (80., 70.), (76., 78.)],
    ],
    &[[(69., 3.5), (79., 8.5), (87., 17.), (90.5, 28.)]],
];

/// How the drawing looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    /// The ridges that are to come.
    pub guide: Hsla,
    /// Those that are there.
    pub done: Hsla,
    /// Whether those to come are dots and the others thicker, so that no colour has to tell them apart.
    pub is_plain: bool,
    /// What is behind it, for a line through a drawing that means the reader can not be used.
    pub struck: Option<Hsla>,
}

/// The share of all ridges without the last one.
pub fn before_the_last() -> f32 {
    let last = RIDGES.last().map_or(0., |ridge| length(ridge));
    1. - last / RIDGES.iter().map(|ridge| length(ridge)).sum::<f32>()
}

/// The drawing, of which this share is done.
pub fn print(side: Pixels, share: f32, ink: Ink) -> Canvas {
    canvas(move |bounds, painter, _| {
        let scale = bounds.size.width.as_f32() / SIDE;
        let mut left = share.clamp(0., 1.) * RIDGES.iter().map(|ridge| length(ridge)).sum::<f32>();
        for ridge in RIDGES {
            if ink.is_plain {
                dots(painter, ridge, 8., 3., scale, ink.guide);
            } else {
                stroke(painter, ridge, 4., scale, ink.guide);
            }
        }
        for ridge in RIDGES {
            let whole = length(ridge);
            // A round end alone would be a dot.
            if left <= 0.01 {
                break;
            }
            stroke(painter, &first(ridge, left), if ink.is_plain { 5. } else { 4. }, scale, ink.done);
            left -= whole;
        }
        if let Some(behind) = ink.struck {
            stroke(painter, &[line((5., 5.), (91., 91.))], 12., scale, behind);
            stroke(painter, &[line((11., 11.), (85., 85.))], if ink.is_plain { 5. } else { 4. }, scale, ink.done);
        }
    })
    .size(side)
}

fn line(from: Point, to: Point) -> Curve {
    [from, between(from, to, 1. / 3.), between(from, to, 2. / 3.), to]
}

fn at(point: Point, scale: f32) -> nd::prelude::Point<Pixels> {
    nd::prelude::point(px(point.0 * scale), px(point.1 * scale))
}

/// Draws curves that follow each other. The backend cuts a stroke off where it ends, so its round ends are circles, and the
/// ink may not let anything through.
fn stroke(painter: &mut Painter, ridge: &[Curve], width: f32, scale: f32, ink: Hsla) {
    let (Some([from, ..]), Some([.., to])) = (ridge.first(), ridge.last()) else { return };
    let path = ridge.iter().fold(CanvasPath::new().move_to(at(*from, scale)), |path, curve| {
        path.cubic_to(at(curve[1], scale), at(curve[2], scale), at(curve[3], scale))
    });
    painter.stroke_path(path, px(width * scale), ink);
    for end in [from, to] {
        painter.fill_circle(at(*end, scale), px(width / 2. * scale), ink);
    }
}

fn dots(painter: &mut Painter, ridge: &[Curve], every: f32, width: f32, scale: f32, ink: Hsla) {
    let count = (length(ridge) / every) as usize;
    for dot in 0..=count {
        let to = first(ridge, dot as f32 * every);
        if let Some([.., to]) = to.last() {
            painter.fill_circle(at(*to, scale), px(width / 2. * scale), ink);
        }
    }
}

fn between(from: Point, to: Point, share: f32) -> Point {
    (from.0 + (to.0 - from.0) * share, from.1 + (to.1 - from.1) * share)
}

/// The part of a curve before this share of its parameter.
fn part(curve: &Curve, share: f32) -> Curve {
    let [a, b, c, d] = *curve;
    let [ab, bc, cd] = [(a, b), (b, c), (c, d)].map(|(from, to)| between(from, to, share));
    let [abc, bcd] = [(ab, bc), (bc, cd)].map(|(from, to)| between(from, to, share));
    [a, ab, abc, between(abc, bcd, share)]
}

const PIECES: usize = 32;

/// How far it is to the end of each of so many pieces of a curve.
fn lengths(curve: &Curve) -> [f32; PIECES] {
    let (mut before, mut sum) = (curve[0], 0.);
    std::array::from_fn(|piece| {
        let [.., to] = part(curve, (piece + 1) as f32 / PIECES as f32);
        sum += (to.0 - before.0).hypot(to.1 - before.1);
        before = to;
        sum
    })
}

fn length(ridge: &[Curve]) -> f32 {
    ridge.iter().map(|curve| lengths(curve)[PIECES - 1]).sum()
}

/// The first of a ridge, as long as this.
fn first(ridge: &[Curve], mut left: f32) -> Vec<Curve> {
    let mut all = Vec::new();
    for curve in ridge {
        let lengths = lengths(curve);
        if left >= lengths[PIECES - 1] {
            all.push(*curve);
            left -= lengths[PIECES - 1];
            continue;
        }
        let piece = lengths.iter().position(|length| *length > left).unwrap_or(PIECES - 1);
        let before = if piece == 0 { 0. } else { lengths[piece - 1] };
        let share = (piece as f32 + (left - before) / (lengths[piece] - before)) / PIECES as f32;
        all.push(part(curve, share));
        break;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ridge_is_cut_where_its_length_says() {
        for ridge in RIDGES {
            let whole = length(ridge);
            for share in [0.1, 0.5, 0.9, 1.] {
                let cut = length(&first(ridge, whole * share));
                assert!((cut - whole * share).abs() < 0.05, "{cut} of {whole} for {share}");
            }
        }
        assert!((length(RIDGES[6]) - 117.409).abs() < 0.1);
        assert!((before_the_last() - 0.93).abs() < 0.01);
    }
}

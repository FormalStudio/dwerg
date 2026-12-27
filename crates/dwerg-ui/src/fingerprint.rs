//! The fingerprint, the one sign for a reader wherever there is one: small below a password, large where a finger is added.
//! It is a drawing, the same for everybody, and never made from a scan. What it looks like and how it moves is in
//! `docs/design/touch-id/spec.md`.
//!
//! The strokes are outlines that are filled, and not strokes of GPUI's: one that is cut short, or cut through where the
//! slash goes, keeps what is behind it visible.

use std::{f32::consts::PI, ops::Range, sync::LazyLock};

use nd_gesture::SpringMotion;
use nd_gpui::gpui::{
    Bounds, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, Rgba, Styled, Window, canvas, div, point, px,
};

use crate::{spring::SETTLE, style::Style};

/// The side of the drawing that the numbers below are in.
const SIDE: f32 = 96.;

/// The ridges in the order in which they are filled, each a start and then cubic curves of three points.
const RIDGES: [&[[f32; 2]]; 8] = [
    &[[47., 46.], [47., 61.], [42., 76.], [31., 86.]],
    &[
        [21., 79.],
        [32., 68.],
        [35., 58.],
        [35., 46.],
        [35., 38.],
        [40., 33.],
        [47., 33.],
        [54., 33.],
        [59., 38.],
        [59., 46.],
        [59., 51.],
        [58.6, 55.],
        [58., 59.],
    ],
    &[[55., 71.], [52.6, 79.], [48., 86.], [43., 91.]],
    &[
        [12., 69.],
        [20., 61.],
        [23., 54.],
        [23., 46.],
        [23., 32.],
        [33., 21.],
        [47., 21.],
        [51., 21.],
        [55., 22.],
        [58., 23.6],
    ],
    &[[67., 32.], [70., 36.], [71., 41.], [71., 47.], [71., 64.], [66., 79.], [57., 90.]],
    &[[6., 57.], [10., 53.], [11., 50.], [11., 45.], [11., 39.], [12.5, 34.], [15., 29.]],
    &[
        [23., 19.],
        [29., 13.],
        [38., 9.],
        [47., 9.],
        [68., 9.],
        [83., 25.],
        [83., 46.],
        [83., 59.],
        [80., 70.],
        [76., 78.],
    ],
    &[[69., 3.5], [79., 8.5], [87., 17.], [90.5, 28.]],
];
/// How many of them are the core and the middle. The others are the edge.
const CORE: usize = 3;
const MIDDLE: usize = 5;

/// The slash and what is taken away beside it, on the diagonal.
const SLASH: [f32; 2] = [11., 85.];

/// Seconds between the core, the middle and the edge when a finger touches the reader, and for each of them.
const STAGGER: f64 = 0.022;
const BRIGHTENS: f64 = 0.066;
/// One side to the other of a finger that is wrong, as far as the password dialog's entry and as fast.
const SHAKE: [f32; 6] = [0., -6., 6., -6., 6., 0.];
const SHAKE_STEP: f64 = 0.065;

/// What a reader is doing, for the small sign.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sign {
    /// It waits for a finger.
    #[default]
    Rests,
    /// A finger is on it.
    Reads,
    /// A finger was wrong.
    Wrong,
    /// It takes no finger.
    Blocked,
}

/// The small sign, which knows since when it shows what it does.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fingerprint {
    sign: Sign,
    since: Option<f64>,
}

/// The colours of the small sign.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    /// While the reader waits, or takes no finger.
    pub rest: Hsla,
    /// While it reads, and after a wrong finger.
    pub full: Hsla,
}

impl Fingerprint {
    /// Shows something else from now on, by [`Style::time`]. A wrong finger after a wrong one shakes once more.
    pub fn shows(&mut self, sign: Sign, style: &Style) {
        if self.sign != sign || sign == Sign::Wrong {
            (self.sign, self.since) = (sign, style.time());
        }
    }

    /// What it shows.
    pub fn sign(&self) -> Sign {
        self.sign
    }

    /// Seconds since then, or nothing where nothing moves.
    fn time(&self, style: &Style) -> Option<f64> {
        Some(style.time()? - self.since?)
    }

    /// How strong each ridge is between the two colours of [`Ink`], and how far to the side all of it stands.
    fn at(sign: Sign, time: Option<f64>) -> ([f32; 8], f32) {
        let end = f64::INFINITY;
        let time = time.unwrap_or(end).max(0.);
        let strong = |ridge: usize| match sign {
            Sign::Rests | Sign::Blocked => 0.,
            Sign::Wrong => 1.,
            Sign::Reads => {
                let part = if ridge < CORE {
                    0.
                } else if ridge < MIDDLE {
                    1.
                } else {
                    2.
                };
                let t = ((time - part * STAGGER) / BRIGHTENS).clamp(0., 1.);
                (1. - (1. - t) * (1. - t)) as f32
            }
        };
        let step = time / SHAKE_STEP;
        let shift = match SHAKE.get(step.min(9.) as usize..) {
            Some([from, to, ..]) if sign == Sign::Wrong => from + (to - from) * step.fract() as f32,
            _ => 0.,
        };
        (std::array::from_fn(strong), shift)
    }

    /// Whether it still moves.
    fn moves(sign: Sign, time: Option<f64>) -> bool {
        let ends = match sign {
            Sign::Reads => STAGGER * 2. + BRIGHTENS,
            Sign::Wrong => SHAKE_STEP * (SHAKE.len() - 1) as f64,
            Sign::Rests | Sign::Blocked => return false,
        };
        time.is_some_and(|time| time < ends)
    }

    /// The sign, as high as a line of text and a quarter more. It asks for its own frames while it moves.
    ///
    /// `contrast` is for a user who asked for more of it.
    pub fn draw(&self, ink: Ink, contrast: bool, style: &Style) -> impl IntoElement + use<> {
        let (sign, time) = (self.sign, self.time(style).filter(|_| !contrast || self.sign == Sign::Wrong));
        let (strong, shift) = Self::at(sign, time);
        let side = style.em(24.);
        let weight = if contrast { 7. } else { 6. };
        let drawing = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                for (ridge, strong) in strong.into_iter().enumerate() {
                    let heavy = if sign == Sign::Reads && ridge < CORE { 1. } else { 0. };
                    let colour = if contrast { ink.full } else { mix(ink.rest, ink.full, strong) };
                    let cut = if sign == Sign::Blocked { Cut::Slash(17.) } else { Cut::None };
                    paint(ridge, WHOLE, weight + heavy, cut, colour, bounds, window);
                }
                if sign == Sign::Blocked {
                    slash(weight, if contrast { ink.full } else { ink.rest }, bounds, window);
                }
                if Self::moves(sign, time) {
                    window.request_animation_frame();
                }
            },
        );
        div().flex_none().relative().left(px(shift)).size(side).child(drawing.size_full())
    }
}

/// How much of a finger is known, for the large sign where one is added. The ridges are filled from the middle out.
#[derive(Clone, Debug)]
pub struct Progress {
    accepted: f32,
    /// How long the filled part is, in the numbers of the drawing: a spring of shares is at rest before it moves.
    motion: SpringMotion,
    drawn: bool,
}

/// What the reader does with the finger that is added.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Adding {
    /// It waits for a touch.
    #[default]
    Waits,
    /// The finger is on it.
    Reads,
    /// It cannot begin.
    Blocked,
}

/// The colours of the large sign.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    /// The ridges that are not known yet. They are fainter than this.
    pub text: Hsla,
    /// Those that are.
    pub accent: Hsla,
}

impl Default for Progress {
    fn default() -> Self {
        Self { accepted: 0., motion: SETTLE.start(0., 0., 0., 0.), drawn: false }
    }
}

impl Progress {
    /// So many of all touches have been accepted. `total` is none where the reader does not say how many there are. Only
    /// [`Progress::complete`] finishes the last ridge.
    pub fn accept(&mut self, touches: u32, total: Option<u32>, style: &Style) {
        let share = match total {
            Some(total) if total > 1 => touches.min(total - 1) as f32 / total as f32,
            Some(_) => 0.,
            None => (1. - 0.5_f32.powi(touches.min(24) as i32)) * (1. - LENGTHS[7] / all()),
        };
        self.go_to(share.max(self.accepted), style);
    }

    /// The finger is known.
    pub fn complete(&mut self, style: &Style) {
        self.go_to(1., style);
    }

    /// The share that is accepted, for a screen reader: it does not wait for the drawing.
    pub fn accepted(&self) -> f32 {
        self.accepted
    }

    fn go_to(&mut self, share: f32, style: &Style) {
        self.accepted = share;
        self.drawn = style.time().is_none();
        if let Some(now) = style.time() {
            let (at, speed) = self.motion.sample(now);
            self.motion = SETTLE.start(at, f64::from(share * all()), speed, now);
        }
    }

    /// The share that is drawn, and whether that still grows.
    fn at(&self, now: Option<f64>) -> (f32, bool) {
        match now {
            Some(now) if !self.drawn && !self.motion.settled(now) => {
                ((self.motion.sample(now).0 as f32 / all()).clamp(0., self.accepted), true)
            }
            _ => (self.accepted, false),
        }
    }

    /// The sign, `side` large.
    pub fn draw(
        &self,
        adding: Adding,
        guide: Guide,
        contrast: bool,
        side: Pixels,
        style: &Style,
    ) -> impl IntoElement + use<> {
        let (share, grows) = self.at(style.time());
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                if adding == Adding::Blocked {
                    let weight = if contrast { 5. } else { 4. };
                    (0..RIDGES.len()).for_each(|ridge| {
                        paint(ridge, WHOLE, weight, Cut::Slash(12.), guide.text, bounds, window);
                    });
                    return slash(weight, guide.text, bounds, window);
                }
                let mut left = share * all();
                for (ridge, length) in LENGTHS.iter().copied().enumerate() {
                    let filled = left.min(length);
                    left = (left - length).max(0.);
                    if contrast {
                        paint(ridge, WHOLE, 3., Cut::Dots, guide.text, bounds, window);
                    } else {
                        let faint = guide.text.opacity(if adding == Adding::Reads { 0.4 } else { 0.22 });
                        paint(ridge, WHOLE, 4., Cut::None, faint, bounds, window);
                    }
                    if filled > 0. {
                        let (weight, colour) = if contrast { (5., guide.text) } else { (4., guide.accent) };
                        paint(ridge, 0.0..filled, weight, Cut::None, colour, bounds, window);
                    }
                }
                if grows {
                    window.request_animation_frame();
                }
            },
        )
        .flex_none()
        .size(side)
    }
}

/// All of a ridge.
const WHOLE: Range<f32> = 0.0..f32::INFINITY;

/// What is left out of a ridge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    None,
    /// So much around the slash.
    Slash(f32),
    /// All but dots.
    Dots,
}

/// Points, with how far along the line each one is.
type Line = Vec<([f32; 2], f32)>;

/// The ridges as points close to each other, with how far each is from the start.
static LINES: LazyLock<[Line; 8]> = LazyLock::new(|| {
    const STEPS: usize = 32;
    RIDGES.map(|ridge| {
        let mut line = vec![(ridge[0], 0.)];
        for curve in 0..ridge.len() / 3 {
            let points = &ridge[curve * 3..];
            for step in 1..=STEPS {
                let t = step as f32 / STEPS as f32;
                let u = 1. - t;
                let share = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
                let at = [0, 1].map(|axis| (0..4).map(|i| share[i] * points[i][axis]).sum::<f32>());
                let (last, long) = line[line.len() - 1];
                line.push((at, long + (at[0] - last[0]).hypot(at[1] - last[1])));
            }
        }
        line
    })
});
static LENGTHS: LazyLock<[f32; 8]> =
    LazyLock::new(|| std::array::from_fn(|ridge| LINES[ridge][LINES[ridge].len() - 1].1));

/// How long all ridges are.
fn all() -> f32 {
    LENGTHS.iter().sum()
}

/// The part of a ridge between two lengths.
fn part(ridge: usize, range: Range<f32>) -> Vec<[f32; 2]> {
    let line = &LINES[ridge];
    let at = |length: f32| {
        let next = line.partition_point(|(_, long)| *long < length).clamp(1, line.len() - 1);
        let ((from, before), (to, after)) = (line[next - 1], line[next]);
        let t = ((length - before) / (after - before)).clamp(0., 1.);
        [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]
    };
    let (start, end) = (range.start, range.end.min(LENGTHS[ridge]));
    let between = line.iter().filter(|(_, long)| *long > start && *long < end).map(|(at, _)| *at);
    std::iter::once(at(start)).chain(between).chain([at(end)]).collect()
}

/// What a round pen of this weight draws along a line.
fn outline(line: &[[f32; 2]], weight: f32) -> Vec<[f32; 2]> {
    const ROUND: usize = 8;
    let radius = weight / 2.;
    let last = line.len() - 1;
    let angle = |at: usize| {
        let (from, to) = (line[at.saturating_sub(1)], line[(at + 1).min(last)]);
        (to[1] - from[1]).atan2(to[0] - from[0])
    };
    let beside = |at: usize, angle: f32| [line[at][0] + radius * angle.cos(), line[at][1] + radius * angle.sin()];
    let cap = |at: usize, from: f32| (0..=ROUND).map(move |i| beside(at, from + PI * i as f32 / ROUND as f32));
    let one = (1..last).map(|at| beside(at, angle(at) - PI / 2.));
    let other = (1..last).rev().map(|at| beside(at, angle(at) + PI / 2.));
    one.chain(cap(last, angle(last) - PI / 2.)).chain(other).chain(cap(0, angle(0) + PI / 2.)).collect()
}

/// What of a shape is this far or farther from the diagonal, on the side that `side` says.
fn beyond(shape: &[[f32; 2]], side: f32, far: f32) -> Vec<[f32; 2]> {
    let over = |at: [f32; 2]| side * (at[0] - at[1]) / 2_f32.sqrt() - far;
    let mut left = Vec::with_capacity(shape.len() + 2);
    for (i, to) in shape.iter().enumerate() {
        let from = shape[(i + shape.len() - 1) % shape.len()];
        let (before, after) = (over(from), over(*to));
        if (before < 0.) != (after < 0.) {
            let t = before / (before - after);
            left.push([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
        }
        if after >= 0. {
            left.push(*to);
        }
    }
    left
}

/// The shapes that are filled for a ridge.
fn shapes(ridge: usize, range: Range<f32>, weight: f32, cut: Cut) -> Vec<Vec<[f32; 2]>> {
    const DOTS: f32 = 8.1;
    match cut {
        Cut::None => vec![outline(&part(ridge, range), weight)],
        Cut::Slash(wide) => {
            let whole = outline(&part(ridge, range), weight);
            [1., -1.].into_iter().map(|side| beyond(&whole, side, wide / 2.)).filter(|left| left.len() > 2).collect()
        }
        Cut::Dots => {
            let dots = (LENGTHS[ridge] / DOTS) as usize;
            (0..=dots).map(|dot| dot as f32 * DOTS).map(|at| outline(&part(ridge, at..at + 0.1), weight)).collect()
        }
    }
}

fn paint(
    ridge: usize,
    range: Range<f32>,
    weight: f32,
    cut: Cut,
    colour: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    fill(&shapes(ridge, range, weight, cut), colour, bounds, window);
}

fn slash(weight: f32, colour: Hsla, bounds: Bounds<Pixels>, window: &mut Window) {
    fill(&[outline(&SLASH.map(|at| [at, at]), weight)], colour, bounds, window);
}

fn fill(shapes: &[Vec<[f32; 2]>], colour: Hsla, bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = bounds.size.width / SIDE;
    let place = |at: &[f32; 2]| -> Point<Pixels> { bounds.origin + point(scale * at[0], scale * at[1]) };
    let mut path = PathBuilder::fill();
    for shape in shapes {
        path.add_polygon(&shape.iter().map(place).collect::<Vec<_>>(), true);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

/// A colour on the way from one to another.
fn mix(from: Hsla, to: Hsla, at: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let between = |from: f32, to: f32| from + (to - from) * at;
    Rgba { r: between(from.r, to.r), g: between(from.g, to.g), b: between(from.b, to.b), a: between(from.a, to.a) }
        .into()
}

/// What the readers of the machine are called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Apple's, which is in the power key.
    TouchId,
    /// Any other.
    #[default]
    Fingerprint,
}

/// Why a reader takes no finger before a password was right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// None was written since the machine started.
    AfterBoot,
    /// Too many fingers were wrong.
    LockedOut,
    /// None was written for a long time.
    Late,
    /// It does not say.
    Unknown,
}

/// What there is to say of a reader beside a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    /// A finger will do.
    Ready,
    /// A finger is on it.
    Reads,
    /// A finger was wrong, and it takes another one or none.
    Wrong {
        /// Whether it does.
        again: bool,
    },
    /// It takes none before a password was right.
    WantsPassword(Why),
    /// It was there, and is not any more.
    Gone,
}

impl Says {
    /// All of it, for whoever has to have room for it.
    pub const ALL: [Self; 9] = [
        Self::Ready,
        Self::Reads,
        Self::Wrong { again: true },
        Self::Wrong { again: false },
        Self::WantsPassword(Why::AfterBoot),
        Self::WantsPassword(Why::LockedOut),
        Self::WantsPassword(Why::Late),
        Self::WantsPassword(Why::Unknown),
        Self::Gone,
    ];
}

impl Kind {
    /// `dwerg_settings::is_touch_id` knows it from the name of the reader.
    pub fn of(is_touch_id: bool) -> Self {
        if is_touch_id { Self::TouchId } else { Self::Fingerprint }
    }

    /// The line below the sign.
    pub fn words(self, says: Says) -> &'static str {
        let apple = self == Self::TouchId;
        match says {
            Says::Ready if apple => "Use Touch ID or enter your password.",
            Says::Ready => "Use your fingerprint or enter your password.",
            Says::Reads => "Reading…",
            Says::Wrong { again: true } => "Finger not recognized. Try again.",
            Says::Wrong { again: false } => "Finger not recognized. Use your password.",
            Says::WantsPassword(Why::AfterBoot) => "Enter your password after restarting.",
            Says::WantsPassword(Why::LockedOut) => "Too many tries. Enter your password.",
            Says::WantsPassword(Why::Late) => "It’s been a while. Enter your password.",
            Says::WantsPassword(Why::Unknown) if apple => "Enter your password to use Touch ID again.",
            Says::WantsPassword(Why::Unknown) => "Enter your password to use your fingerprint again.",
            Says::Gone if apple => "Touch ID is unavailable. Use your password.",
            Says::Gone => "Fingerprint unavailable. Use your password.",
        }
    }
}

impl From<Says> for Sign {
    fn from(says: Says) -> Self {
        match says {
            Says::Ready => Self::Rests,
            Says::Reads => Self::Reads,
            Says::Wrong { .. } => Self::Wrong,
            Says::WantsPassword(_) | Says::Gone => Self::Blocked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleOptions;

    fn area(shapes: &[Vec<[f32; 2]>]) -> f32 {
        let twice = |shape: &Vec<[f32; 2]>| -> f32 {
            let next = shape.iter().cycle().skip(1);
            shape.iter().zip(next).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum()
        };
        shapes.iter().map(|shape| twice(shape).abs() / 2.).sum()
    }

    /// Of `docs/design/touch-id/spec.md`.
    #[test]
    fn the_ridges_are_as_long_as_the_drawings() {
        let theirs = [44.347, 89.818, 23.555, 76.353, 61.924, 30.096, 117.409, 33.488];
        for (ours, theirs) in LENGTHS.iter().zip(theirs) {
            assert!((ours - theirs).abs() < 0.1, "{ours} and {theirs}");
        }
    }

    #[test]
    fn a_ridge_is_as_wide_as_its_pen_with_round_ends_wherever_it_ends() {
        for ridge in 0..RIDGES.len() {
            for long in [0.5, 10., LENGTHS[ridge]] {
                let should = long * 4. + PI * 4.;
                let is = area(&shapes(ridge, 0.0..long, 4., Cut::None));
                assert!((is - should).abs() < should * 0.04, "{ridge} to {long}: {is} and {should}");
            }
        }
    }

    #[test]
    fn nothing_is_drawn_around_the_slash() {
        let mut taken = 0;
        for ridge in 0..RIDGES.len() {
            let left = shapes(ridge, WHOLE, 6., Cut::Slash(17.));
            let near = |at: &[f32; 2]| (at[0] - at[1]).abs() / 2_f32.sqrt() < 8.49;
            assert!(!left.iter().flatten().any(near), "{ridge}");
            taken += usize::from(area(&left) < area(&shapes(ridge, WHOLE, 6., Cut::None)) - 1.);
        }
        assert!(taken >= 4, "{taken}");
    }

    #[test]
    fn a_touch_brightens_it_from_the_middle_and_a_wrong_one_shakes_it_once() {
        let (strong, _) = Fingerprint::at(Sign::Reads, Some(0.033));
        assert_eq!((strong[0], strong[7]), (0.75, 0.));
        assert!(strong[3] > 0. && strong[3] < strong[0]);
        assert_eq!(Fingerprint::at(Sign::Reads, None).0, [1.; 8]);
        assert!(Fingerprint::moves(Sign::Reads, Some(0.1)) && !Fingerprint::moves(Sign::Reads, Some(0.111)));
        for (time, shift) in [(0., 0.), (0.065, -6.), (0.13, 6.), (0.195, -6.), (0.26, 6.), (0.325, 0.), (9., 0.)] {
            let is = Fingerprint::at(Sign::Wrong, Some(time)).1;
            assert!((is - shift).abs() < 0.01, "{is} at {time}");
        }
        assert_eq!(Fingerprint::at(Sign::Wrong, None).1, 0., "with reduced motion");
    }

    #[test]
    fn only_the_end_finishes_the_last_ridge() {
        let style = Style::new(&StyleOptions { reduced_motion: true, ..StyleOptions::default() });
        for total in [Some(8), Some(1), None] {
            let mut progress = Progress::default();
            let mut last = 0.;
            for touch in 1..=40 {
                progress.accept(touch, total, &style);
                assert!(progress.accepted() >= last && progress.accepted() < 1., "{total:?} after {touch}");
                last = progress.accepted();
            }
            progress.complete(&style);
            assert_eq!((progress.accepted(), progress.at(style.time())), (1., (1., false)));
        }
        let mut eight = Progress::default();
        eight.accept(3, Some(8), &style);
        eight.accept(2, Some(8), &style);
        assert_eq!(eight.accepted(), 3. / 8.);
    }

    #[test]
    fn a_touch_fills_its_part_little_by_little() {
        let style = Style::new(&StyleOptions::default());
        let mut progress = Progress::default();
        progress.accept(1, Some(8), &style);
        let now = style.time().unwrap();
        let (share, grows) = progress.at(Some(now + 0.03));
        assert!(share > 0.01 && share < 0.12 && grows, "{share}");
        assert_eq!(progress.at(Some(now + 1.)), (0.125, false));
    }

    #[test]
    fn only_apples_reader_is_called_touch_id() {
        for says in [Says::Ready, Says::WantsPassword(Why::Unknown), Says::Gone] {
            assert!(Kind::TouchId.words(says).contains("Touch ID"));
            assert!(!Kind::Fingerprint.words(says).contains("Touch ID"));
        }
    }
}

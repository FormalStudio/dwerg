use std::time::Duration;

use crate::{Hand, Motion, Pace, Place, Release, Sample, Spring, Time};

/// What the object is over (`docs/design/drag-and-drop.md`, "Over a target").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Over {
    /// Nothing, or the place it came from.
    #[default]
    Nothing,
    /// A thing that takes it, like a folder. The object gets out of its way.
    Thing,
    /// A place that takes it, like a list.
    Place,
    /// Something that takes nothing.
    Refused,
}

/// Why the hand let go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// It was accepted and goes to its new place.
    SetDown,
    /// It goes back to where it came from. Slower, since it has further to go.
    Home,
}

/// One picture of the object at a moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sheet {
    /// Its middle, to the right.
    pub x: f64,
    /// Its middle, down.
    pub y: f64,
    /// Its size as a share of what it had where it lay.
    pub scale: f64,
    /// Its height over the surface, 0 when it lies there and 1 when it is lifted.
    pub height: f64,
    /// How far it is from its place in the stack. Far apart it needs a shadow of its own.
    pub apart: f64,
}

/// ω of the ways, the pressed sheet first.
const GATHER: [f64; 3] = [30., 24., 20.];
const SET_DOWN: [f64; 3] = [25., 22.5, 20.5];
const HOME: [f64; 3] = [16.5, 15.2, 14.1];
/// How far each sheet lies right and down of the one over it.
const STEP: f64 = 7.;
/// How far a lower sheet trails at most, and by how many seconds of the hand's way.
const TRAIL: [(f64, f64); 3] = [(1., 0.), (13., 0.013), (20., 0.022)];
/// The count appears when the second sheet is this near to its place.
const GATHERED: f64 = 26.;
/// Milliseconds after which the second sheet has arrived from anywhere, at the slowest pace.
const SEARCH: u64 = 2100;
/// Counts as far apart: a sheet in flight is in no stack.
const APART: f64 = 200.;

/// How small a picture that hangs is as it comes in.
const COMES: f64 = 0.92;

impl Over {
    /// Scale, height, how far the sheets are spread, and opacity.
    fn look(self, hangs: bool) -> (f64, f64, f64, f64) {
        match self {
            Self::Refused if hangs => (0.86, 0., 1., 0.72),
            _ if hangs => (1., 0., 1., 1.),
            Self::Nothing => (1.06, 1., 1., 1.),
            Self::Thing => (0.6, 0.55, 0.8, 1.),
            Self::Place => (1.06, 0.9, 1., 1.),
            Self::Refused => (0.86, 0.3, 0.45, 0.72),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Carried {
    /// Its way to its place in the stack while it is held, and its place on the screen in flight. Held, it is only
    /// what is left of the way, so the hand can move on.
    place: Place,
    scale: Motion,
    height: Motion,
}

/// A flight's scale and height follow the way that is left, not the clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Flight {
    way: f64,
    scale: f64,
    height: f64,
}

/// The object a drag has in the hand: up to three pictures, how they are lifted and gathered, what they do over a
/// target, and their flight to a place.
///
/// Guaranteed: the first sheet is under the hand without lag once it is there, whatever the scale, and no sheet jumps at
/// [`lift`](Self::lift), [`over`](Self::over), [`release`](Self::release) or [`catch`](Self::catch). Asking for a
/// moment allocates nothing, and moments can be asked for in any order from the last event on. Lengths are logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carry {
    hand: Hand,
    /// From the middle of the first sheet to the hand, at scale 1.
    grab: (f64, f64),
    sheets: [Carried; 3],
    count: usize,
    spread: Motion,
    opacity: Motion,
    badge: Motion,
    /// When the second sheet is near enough for the count, and how that appears from then on.
    gathered: Option<(Time, Motion)>,
    flight: Option<[Flight; 3]>,
    over: Over,
    /// It has its size and its shadow already.
    hangs: bool,
    pace: Pace,
}

impl Carry {
    /// Things leave the places where they lie, `middles`, the pressed one first. What comes after the third is not
    /// shown. `pressed` is where the button went down, which is not where the hand is by now.
    pub fn lift(now: Time, hand: Hand, pressed: (f64, f64), middles: &[(f64, f64)], pace: Pace) -> Self {
        let first = middles.first().copied().unwrap_or(pressed);
        let rest = Carried { scale: Motion::at(1.), ..Carried::default() };
        let mut carry = Self {
            hand,
            grab: (pressed.0 - first.0, pressed.1 - first.1),
            sheets: [rest; 3],
            count: middles.len().min(3),
            spread: Motion::at(1.),
            opacity: Motion::at(1.),
            badge: Motion::at(0.),
            gathered: None,
            flight: None,
            over: Over::Nothing,
            hangs: false,
            pace,
        };
        for (i, middle) in middles.iter().take(3).enumerate() {
            let stack = carry.in_stack(i, now);
            carry.sheets[i].place = Place::at(middle.0 - stack.0, middle.1 - stack.1);
        }
        carry.gather(now);
        carry.dress(now);
        carry
    }

    /// One picture that was made for the hand and hangs from it by a point, and that point is what the places are of. It
    /// comes in where it is, in its own size, and throws no shadow.
    pub fn hang(now: Time, hand: Hand, pace: Pace) -> Self {
        let mut carry = Self { hangs: true, ..Self::lift(now, hand, hand.position(), &[hand.position()], pace) };
        let (scale, height, _, opacity) = carry.over.look(true);
        let first = &mut carry.sheets[0];
        first.height.jump(height);
        first.scale.jump(COMES);
        first.scale.pull(now, scale, Spring::OPEN.at(pace));
        carry.opacity.jump(0.);
        carry.opacity.pull(now, opacity, Spring::OPEN.at(pace));
        carry
    }

    /// The hand is at another point.
    pub fn moved(&mut self, now: Time, x: f64, y: f64) {
        self.hand.moved(now, x, y);
    }

    /// The hand.
    pub fn hand(&self) -> &Hand {
        &self.hand
    }

    /// What is under the object is something else now. Changes nothing in flight.
    pub fn over(&mut self, now: Time, over: Over) {
        if self.flight.is_none() && self.over != over {
            self.over = over;
            self.dress(now);
        }
    }

    /// The hand let go: each sheet flies to its place in `to`, with the hand's speed. One without a place goes to the
    /// last one. In flight they go there from where they are, with the speed they have. Changes nothing without any place.
    pub fn release(&mut self, now: Time, way: Way, to: &[(f64, f64)]) {
        let Some(last) = to.last() else { return };
        let hand = if self.flight.is_some() { (0., 0.) } else { self.hand.speed(now) };
        let mut flight = [Flight::default(); 3];
        for (i, flight) in flight.iter_mut().enumerate().take(self.count) {
            let at = self.sheet(i, now);
            let to = to.get(i).unwrap_or(last);
            let sheet = &mut self.sheets[i];
            let (x, y) = sheet.place.sample(now);
            let omega = if way == Way::Home { HOME[i] } else { SET_DOWN[i] };
            sheet.place = Place::at(at.x, at.y);
            let speed = (x.speed + hand.0, y.speed + hand.1);
            sheet.place.throw(now, speed, *to, Spring::with_omega(omega).at(self.pace));
            let way = (at.x - to.0).hypot(at.y - to.1).clamp(1., 110.);
            *flight = Flight { way, scale: at.scale, height: at.height };
        }
        self.opacity.pull(now, 1., Spring::MOVE.at(self.pace));
        if self.flight.replace(flight).is_some() {
            return;
        }
        self.badge = *self.count_at(now);
        self.gathered = None;
        self.badge.pull(now, 0., Spring::QUICK.at(self.pace));
    }

    /// A press on the object in flight takes it back into the hand, from where it is and with the speed it has.
    pub fn catch(&mut self, now: Time, hand: Hand) {
        let Some(flights) = self.flight else { return };
        self.hand = hand;
        self.over = Over::Nothing;
        let speed = hand.speed(now);
        for (i, flight) in flights.into_iter().enumerate().take(self.count) {
            let place = self.sheets[i].place.sample(now);
            let (scale, height) = self.in_flight(i, flight, now);
            if i == 0 {
                let (x, y) = hand.position();
                self.grab = ((x - place.0.value) / scale.value, (y - place.1.value) / scale.value);
            }
            let (to_scale, to_height, ..) = self.over.look(self.hangs);
            let spring = Spring::MOVE.at(self.pace);
            let sheet = &mut self.sheets[i];
            sheet.scale.jump(scale.value);
            sheet.scale.release(now, Release { target: to_scale, speed: scale.speed, spring });
            sheet.height.jump(height.value);
            sheet.height.release(now, Release { target: to_height, speed: height.speed, spring });
            let stack = self.in_stack(i, now);
            let speed = (place.0.speed - speed.0, place.1.speed - speed.1);
            let sheet = &mut self.sheets[i];
            sheet.place = Place::at(place.0.value - stack.0, place.1.value - stack.1);
            sheet.place.throw(now, speed, (0., 0.), Spring::with_omega(GATHER[i]).at(self.pace));
        }
        self.flight = None;
        self.gather(now);
        self.dress(now);
    }

    /// How many sheets there are, 3 at most.
    pub fn sheets(&self) -> usize {
        self.count
    }

    /// A sheet at a moment, the pressed one being 0 and in front.
    pub fn sheet(&self, i: usize, time: Time) -> Sheet {
        let Some(sheet) = self.sheets.get(i) else { return Sheet::default() };
        let (x, y) = sheet.place.sample(time);
        let (x, y) = (x.value, y.value);
        if let Some(flight) = self.flight {
            let (scale, height) = self.in_flight(i, flight[i], time);
            return Sheet { x, y, scale: scale.value, height: height.value, apart: APART };
        }
        let stack = self.in_stack(i, time);
        let (scale, height) = (sheet.scale.sample(time).value, sheet.height.sample(time).value);
        Sheet { x: stack.0 + x, y: stack.1 + y, scale, height, apart: x.hypot(y) }
    }

    /// The opacity of the whole object.
    pub fn opacity(&self, time: Time) -> f64 {
        self.opacity.sample(time).value
    }

    /// How much of the circle with the count is there, from 0 to 1. One thing alone has none.
    pub fn badge(&self, time: Time) -> f64 {
        self.count_at(time).sample(time).value
    }

    fn count_at(&self, time: Time) -> &Motion {
        self.gathered.as_ref().filter(|(from, _)| time >= *from).map_or(&self.badge, |(_, appears)| appears)
    }

    /// Whether a released sheet lies in its place, so the target can draw the real thing there.
    pub fn has_landed(&self, i: usize, time: Time) -> bool {
        let (Some(_), Some(sheet)) = (self.flight, self.sheets.get(i)) else { return false };
        let ((x, y), to) = (sheet.place.sample(time), sheet.place.target());
        (x.value - to.0).hypot(y.value - to.1) < 0.25 && x.speed.hypot(y.speed) < 6.
    }

    /// Whether nothing changes any more after `time` unless something happens.
    pub fn is_settled(&self, time: Time) -> bool {
        let still = |motion: &Motion| motion.is_settled(time);
        let speed = self.hand.speed(time);
        let hand = self.flight.is_some() || speed.0.hypot(speed.1) < 1.;
        hand && still(&self.spread)
            && still(&self.opacity)
            && self.gathered.is_none_or(|(from, _)| time >= from)
            && still(self.count_at(time))
            && self.sheets.iter().all(|s| s.place.is_settled(time) && still(&s.scale) && still(&s.height))
    }

    /// The middle of a sheet's place in the stack.
    fn in_stack(&self, i: usize, time: Time) -> (f64, f64) {
        let (hand, speed) = (self.hand.position(), self.hand.speed(time));
        let scale = self.sheets[i].scale.sample(time).value;
        let step = i as f64 * STEP * self.spread.sample(time).value;
        let (most, seconds) = TRAIL[i];
        let fast = speed.0.hypot(speed.1).max(1.);
        let trail = most * (fast * seconds / most).tanh() / fast;
        (hand.0 - self.grab.0 * scale + step - speed.0 * trail, hand.1 - self.grab.1 * scale + step - speed.1 * trail)
    }

    /// Scale and height in flight, which end where the way ends.
    fn in_flight(&self, i: usize, flight: Flight, time: Time) -> (Sample, Sample) {
        let place = &self.sheets[i].place;
        let ((x, y), to) = (place.sample(time), place.target());
        let (away_x, away_y) = (x.value - to.0, y.value - to.1);
        let left = away_x.hypot(away_y);
        let (share, change) = if left < flight.way && left > 0. {
            (left / flight.way, (away_x * x.speed + away_y * y.speed) / left / flight.way)
        } else {
            ((left / flight.way).min(1.), 0.)
        };
        let up = Sample { value: share * (2. - share), speed: 2. * (1. - share) * change };
        let part = |from: f64, to: f64| Sample { value: to + (from - to) * up.value, speed: (from - to) * up.speed };
        (part(flight.scale, 1.), part(flight.height, 0.))
    }

    fn gather(&mut self, now: Time) {
        for (sheet, omega) in self.sheets.iter_mut().zip(GATHER) {
            sheet.place.pull(now, (0., 0.), Spring::with_omega(omega).at(self.pace));
        }
        if self.count < 2 {
            return;
        }
        let near = |time: Time| {
            let (x, y) = self.sheets[1].place.sample(time);
            x.value.hypot(y.value) < GATHERED
        };
        let after = |ms| now + Duration::from_millis(ms);
        let arrives = (0..SEARCH).map(after).find(|time| near(*time)).unwrap_or(after(SEARCH));
        let mut appears = self.badge;
        appears.pull(arrives, 1., Spring::OPEN.at(self.pace));
        self.gathered = Some((arrives, appears));
    }

    fn dress(&mut self, now: Time) {
        let (scale, height, spread, opacity) = self.over.look(self.hangs);
        let spring = Spring::MOVE.at(self.pace);
        for sheet in &mut self.sheets {
            sheet.scale.pull(now, scale, spring);
            sheet.height.pull(now, height, spring);
        }
        self.spread.pull(now, spread, spring);
        self.opacity.pull(now, opacity, spring);
    }
}

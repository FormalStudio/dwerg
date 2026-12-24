//! A progress, and how what follows it passes its stops without a corner in its way.

use dwerg_anim::{Motion, Release, Sample, Spring, Time};

/// Parts of what a value is at places of its progress, which add up to what it is: how much, and where.
pub(crate) type Places = Vec<(f64, f64)>;

#[derive(Debug)]
pub(crate) struct Progress {
    pub motion: Motion,
    turn: Option<Turn>,
}

/// From the moment it was sent elsewhere until it rests. Without one a value is what it is at the place of the progress.
#[derive(Debug)]
struct Turn {
    /// Past the stops on the way, or none for a way along them.
    straight: Option<Straight>,
    /// How far everything was from the new way when it began, and how fast it went away from that. Both fade.
    away: Places,
    parts: Places,
    fades: [Motion; 2],
    /// How near everything was to its place of rest.
    near: f64,
}

#[derive(Debug)]
struct Straight {
    from: Places,
    at: f64,
    to: f64,
}

/// What a frame needs of a progress on such a way.
#[derive(Clone, Debug)]
pub(crate) struct Turned {
    pub places: Places,
    pub near: f64,
    pub moving: bool,
}

/// So little of a way that its direction there is that of the whole.
const STEP: f64 = 1e-4;

fn near(at: f64) -> f64 {
    1. - 2. * (at - at.round()).abs()
}

/// All of these lists, each with a factor, in one.
fn sum(lists: &[(f64, &Places)]) -> Places {
    let mut all: Places =
        lists.iter().flat_map(|(by, list)| list.iter().map(move |(part, at)| (by * part, *at))).collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    all.dedup_by(|next, first| {
        let same = next.1 == first.1;
        first.0 += if same { next.0 } else { 0. };
        same
    });
    all.retain(|(part, _)| part.abs() > 1e-9);
    all
}

impl Straight {
    fn share(&self, at: f64) -> f64 {
        (at - self.at) / (self.to - self.at)
    }

    fn near(&self, at: f64) -> f64 {
        (1. - 2. * (at - self.to).abs()).max(0.)
    }
}

/// What follows a progress on one of the two ways, and how fast that changes.
fn on(way: Option<&Straight>, now: Sample) -> (Places, Places) {
    match way {
        Some(way) => {
            let (share, to) = (way.share(now.value), vec![(1., way.to)]);
            let speed = now.speed / (way.to - way.at);
            (sum(&[(1. - share, &way.from), (share, &to)]), sum(&[(-speed, &way.from), (speed, &to)]))
        }
        None => {
            let here = vec![(1., now.value)];
            let before = vec![(1., now.value - STEP.copysign(now.speed))];
            let speed = now.speed.abs() / STEP;
            (here.clone(), sum(&[(speed, &here), (-speed, &before)]))
        }
    }
}

impl Turn {
    fn places(&self, now: Sample, time: Time) -> (Places, Places) {
        let (at, speed) = on(self.straight.as_ref(), now);
        let [away, parts] = self.fades.each_ref().map(|fades| fades.sample(time));
        (
            sum(&[(1., &at), (away.value, &self.away), (parts.value, &self.parts)]),
            sum(&[(1., &speed), (away.speed, &self.away), (parts.speed, &self.parts)]),
        )
    }

    fn near(&self, at: f64, time: Time) -> f64 {
        let to = self.straight.as_ref().map_or_else(|| near(at), |way| way.near(at));
        let before = self.fades[0].sample(time).value;
        to * (1. - before) + self.near * before
    }
}

impl Progress {
    pub fn new(motion: Motion) -> Self {
        Self { motion, turn: None }
    }

    pub fn turned(&self, time: Time) -> Option<Turned> {
        let turn = self.turn.as_ref()?;
        let now = self.motion.sample(time);
        let moving = !turn.fades.iter().all(|fades| fades.is_settled(time));
        Some(Turned { places: turn.places(now, time).0, near: turn.near(now.value, time), moving })
    }

    pub fn turn(&mut self, now: Time, to: Option<f64>) {
        let at = self.motion.sample(now);
        let to = to.filter(|to| {
            let (low, high) = (at.value.min(*to), at.value.max(*to));
            (low + STEP).ceil() < high - STEP
        });
        if to.is_none() && self.turn.is_none() {
            return;
        }
        let before = self.turn.as_ref();
        let (places, speeds) = before.map_or_else(|| on(None, at), |turn| turn.places(at, now));
        let near = before.map_or_else(|| near(at.value), |turn| turn.near(at.value, now));
        let straight = to.map(|to| Straight { from: places.clone(), at: at.value, to });
        let (new, new_speeds) = on(straight.as_ref(), at);
        let mut fades = [Motion::at(1.), Motion::at(0.)];
        for (fades, speed) in fades.iter_mut().zip([0., 1.]) {
            fades.release(now, Release { target: 0., speed, spring: Spring::MOVE });
        }
        let away = sum(&[(1., &places), (-1., &new)]);
        let parts = sum(&[(1., &speeds), (-1., &new_speeds)]);
        self.turn = Some(Turn { straight, away, parts, fades, near });
    }

    pub fn end_turn(&mut self) {
        self.turn = None;
    }
}

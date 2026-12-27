//! What the login screen does between two states of it. Whatever turns round goes on from where it is and as fast as it was.
//! What is on its way out is only a picture: the keyboard and the pointer have what is there next from the first frame on.

use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use dwerg_anim::{Curve, Motion, Spring, Style, Time};
use dwerg_ui::gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, px,
};

/// Without anything that travels.
const STILL: Way = Way::Curve(quad(100));
pub const OPENS: [Way; 2] = [Way::Spring(Spring::OPEN), Way::Spring(Spring::CLOSE)];
pub const NOTES: [Way; 2] = [Way::Curve(quad(120)), Way::Curve(quad(90))];
pub const CORNER: [Way; 2] = [Way::Curve(quad(140)); 2];
pub const BUSY: [Way; 2] = [Way::Curve(quad(90)); 2];
/// The machine ends, or does not.
pub const VEIL: [Way; 2] = [Way::Curve(Style::new(400, Curve::EaseOutCubic)), Way::Curve(quad(140))];
/// How long the prompt takes to go once somebody is let in.
pub const LET_IN: Style = quad(140);
pub const GOES: [Way; 2] = [Way::InTime(LET_IN); 2];

/// The first picture after a boot, and the time in it.
const BEGINS: [Style; 2] = [Style::new(400, Curve::EaseOutQuad), quad(220)];
/// One question of the prompt after another.
pub const STEPS: [Way; 2] = [Way::Curve(quad(110)); 2];
/// The fill of a row that is not beside the last one.
const JUMP: Style = quad(75);

/// How large a card or a menu is when it begins to open.
const SMALL: f64 = 0.96;
/// How far below its place what comes begins, after the time alone and after the list.
const RISE: f64 = 8.;
const RISE_BESIDE: f64 = 6.;

const fn quad(milliseconds: u32) -> Style {
    Style::new(milliseconds, Curve::EaseOutQuad)
}

/// The time that everything here goes by.
pub fn now() -> Time {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    Time::from_start(BEGAN.get_or_init(Instant::now).elapsed())
}

/// How something gets to where it goes.
#[derive(Clone, Copy, Debug)]
pub enum Way {
    Spring(Spring),
    Curve(Style),
    /// Along a curve that is over in time also when it turns something round.
    InTime(Style),
}

impl Way {
    fn go(self, motion: &mut Motion, from: Time, to: f64) {
        match self {
            Self::Spring(spring) => motion.pull(from, to, spring),
            Self::Curve(style) => motion.to(from, to, style),
            Self::InTime(style) if motion.target() != to => {
                *motion = Motion::at(motion.sample(from).value);
                motion.to(from, to, style);
            }
            Self::InTime(_) => {}
        }
    }
}

fn share(motion: &Motion, now: Time) -> f32 {
    motion.sample(now).value.clamp(0., 1.) as f32
}

/// Things that come and go in one place, by what they are. The one that is there is last.
#[derive(Debug)]
pub struct Fade<K, T> {
    all: Vec<(K, T, Motion)>,
}

impl<K, T> Default for Fade<K, T> {
    fn default() -> Self {
        Self { all: Vec::new() }
    }
}

impl<K: PartialEq, T> Fade<K, T> {
    /// With this there from the first.
    pub fn at(key: K, thing: T) -> Self {
        Self { all: vec![(key, thing, Motion::at(1.))] }
    }

    /// This is there now, and nothing else. The ways are in and out.
    pub fn go(&mut self, to: Option<(K, T)>, [comes, goes]: [Way; 2], is_still: bool, now: Time) {
        let [comes, goes] = if is_still { [STILL; 2] } else { [comes, goes] };
        let mut there = Motion::at(0.);
        if let Some((key, _)) = &to
            && let Some(at) = self.all.iter().position(|(other, ..)| other == key)
        {
            there = self.all.remove(at).2;
        }
        for (.., motion) in &mut self.all {
            goes.go(motion, now, 0.);
        }
        self.all.retain(|(.., motion)| !motion.is_settled(now));
        if let Some((key, thing)) = to {
            comes.go(&mut there, now, 1.);
            self.all.push((key, thing, there));
        }
    }

    /// All that is seen, how well, and whether it is there and not on its way out.
    pub fn seen(&self, now: Time) -> impl Iterator<Item = (&K, &T, f32, bool)> {
        self.all.iter().map(move |(key, thing, motion)| (key, thing, share(motion, now), motion.target() == 1.))
    }

    /// How well anything is seen.
    pub fn most(&self, now: Time) -> f32 {
        self.seen(now).map(|(.., share, _)| share).fold(0., f32::max)
    }

    pub fn is_moving(&self, now: Time) -> bool {
        self.all.iter().any(|(.., motion)| !motion.is_settled(now))
    }
}

/// The first picture after a boot, which comes out of black.
#[derive(Debug)]
pub struct Beginning {
    all: [Motion; 2],
    /// A display takes a while to be lit, and only then there is a second picture.
    waits: bool,
    is_woken: bool,
}

impl Beginning {
    pub fn new(is_boot: bool) -> Self {
        Self { all: [Motion::at(if is_boot { 0. } else { 1. }); 2], waits: is_boot, is_woken: false }
    }

    /// For each picture. Somebody who is there already does not wait for it.
    pub fn go(&mut self, is_woken: bool, now: Time) {
        if is_woken || self.is_woken {
            if !std::mem::replace(&mut self.is_woken, true) {
                for motion in &mut self.all {
                    // It goes there already, and keeps its way unless it begins anew.
                    *motion = Motion::at(motion.sample(now).value);
                    motion.pull(now, 1., Spring::QUICK);
                }
            }
        } else if !std::mem::take(&mut self.waits) {
            for (motion, style) in self.all.iter_mut().zip(BEGINS) {
                motion.to(now, 1., style);
            }
        }
    }

    /// How well the wallpaper is seen, and the time.
    pub fn seen(&self, now: Time) -> [f32; 2] {
        [share(&self.all[0], now), share(&self.all[1], now)]
    }

    pub fn is_moving(&self, now: Time) -> bool {
        self.all.iter().any(|motion| motion.target() != 1. || !motion.is_settled(now))
    }
}

/// How large something is that opens and is seen this well.
pub fn size(share: f32, is_still: bool) -> f32 {
    if is_still { 1. } else { SMALL as f32 + (1. - SMALL as f32) * share }
}

/// What is in the middle of the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hint,
    People,
    Form,
    Failed,
    Page,
    Question,
}

impl Kind {
    /// Whether it is a card in place of the prompt.
    fn is_card(self) -> bool {
        matches!(self, Self::Page | Self::Question)
    }
}

/// What is to be there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Change {
    pub to: Option<Kind>,
    /// Somebody is let in, and everything goes at once.
    pub is_over: bool,
    /// Something is written already, which has to be seen.
    pub is_written: bool,
    pub is_still: bool,
}

/// How something in the middle is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub share: f32,
    pub below: Pixels,
    pub scale: f32,
}

#[derive(Debug)]
struct Track {
    kind: Kind,
    share: Motion,
    below: Motion,
    scale: Motion,
}

impl Track {
    fn new(kind: Kind) -> Self {
        Self { kind, share: Motion::at(0.), below: Motion::at(0.), scale: Motion::at(1.) }
    }

    fn comes(&mut self, after: Option<Kind>, change: Change, now: Time) {
        let is_new = self.share.is_settled(now) && self.share.sample(now).value == 0.;
        let (rise, lasts, waits) = match (self.kind, after) {
            (Kind::Hint, _) => (0., 150, 0),
            (Kind::Form, Some(Kind::People)) => (RISE_BESIDE, 145, 45),
            (_, Some(after)) if after.is_card() => (0., 140, 0),
            (Kind::People, Some(_)) => (0., 145, 0),
            (Kind::Failed, _) => (RISE_BESIDE, 150, 0),
            (Kind::Form, Some(Kind::Failed)) => (0., 140, 0),
            _ => (RISE, 140, 0),
        };
        if change.is_still {
            (self.below, self.scale) = (Motion::at(0.), Motion::at(1.));
            return STILL.go(&mut self.share, now, 1.);
        }
        if self.kind.is_card() {
            if is_new {
                self.scale = Motion::at(SMALL);
            }
            OPENS[0].go(&mut self.scale, now, 1.);
            return OPENS[0].go(&mut self.share, now, 1.);
        }
        if is_new {
            self.below = Motion::at(rise);
        }
        let from = if is_new && !change.is_written { now + Duration::from_millis(waits) } else { now };
        self.share.to(from, 1., quad(lasts));
        self.below.pull(from, 0., Spring::OPEN);
    }

    fn goes(&mut self, change: Change, now: Time) {
        if change.is_still || change.is_over {
            let style = if change.is_over { GOES[1] } else { STILL };
            return style.go(&mut self.share, now, 0.);
        }
        if self.kind.is_card() {
            OPENS[1].go(&mut self.scale, now, SMALL);
            return OPENS[1].go(&mut self.share, now, 0.);
        }
        let lasts = match (self.kind, change.to) {
            (Kind::Hint, _) => 90,
            (Kind::Failed, Some(Kind::Form)) => 100,
            (_, Some(Kind::People | Kind::Form)) => 105,
            _ => 110,
        };
        self.share.to(now, 0., quad(lasts));
        if change.to.is_none_or(|to| to == Kind::Hint) && self.kind != Kind::Hint {
            self.below.pull(now, RISE_BESIDE, Spring::CLOSE);
        }
    }

    fn is_settled(&self, now: Time) -> bool {
        [&self.share, &self.below, &self.scale].iter().all(|motion| motion.is_settled(now))
    }
}

/// What is in the middle, and what still goes from there.
#[derive(Debug, Default)]
pub struct Middle {
    /// The one that is there is last.
    tracks: Vec<Track>,
    there: Option<Kind>,
}

impl Middle {
    /// What is there.
    pub fn there(&self) -> Option<Kind> {
        self.there
    }

    /// Whether anything of this is seen.
    pub fn has(&self, kind: Kind) -> bool {
        self.tracks.iter().any(|track| track.kind == kind)
    }

    /// This is there now.
    pub fn go(&mut self, change: Change, now: Time) {
        if let Some(track) = self.tracks.last_mut()
            && change.is_written
            && self.there == Some(track.kind)
            && track.share.sample(now).value == 0.
        {
            // What is written does not wait for the list to go.
            track.share = Motion::at(0.);
            track.comes(self.there, Change { to: self.there, ..change }, now);
        }
        self.tracks.retain(|track| Some(track.kind) == self.there || !track.share.is_settled(now));
        if change.to == self.there {
            return;
        }
        let before = std::mem::replace(&mut self.there, change.to);
        let at = self.tracks.iter().position(|track| Some(track.kind) == change.to);
        let comes = at.map(|at| self.tracks.remove(at)).or(change.to.map(Track::new));
        for track in &mut self.tracks {
            track.goes(change, now);
        }
        if let Some(mut track) = comes {
            track.comes(before, change, now);
            self.tracks.push(track);
        }
    }

    /// All that is seen, and whether it is there and not on its way out.
    pub fn seen(&self, now: Time) -> Vec<(Kind, Seen, bool)> {
        let seen = |track: &Track| Seen {
            share: share(&track.share, now),
            below: px(track.below.sample(now).value as f32),
            scale: track.scale.sample(now).value as f32,
        };
        self.tracks.iter().map(|track| (track.kind, seen(track), Some(track.kind) == self.there)).collect()
    }

    pub fn is_moving(&self, now: Time) -> bool {
        self.tracks.iter().any(|track| !track.is_settled(now))
    }
}

/// A round picture: where its middle is, and how large it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: Pixels,
    pub y: Pixels,
    pub across: Pixels,
}

/// The picture of somebody between their row and the form.
#[derive(Debug)]
pub struct Flight {
    /// Whose it is, by their number.
    pub of: u32,
    /// Where it lands.
    pub to: Kind,
    place: [Motion; 3],
}

impl Flight {
    pub fn new(of: u32, from: Circle, to: Kind) -> Self {
        Self { of, to, place: Self::places(from).map(Motion::at) }
    }

    fn places(circle: Circle) -> [f64; 3] {
        [circle.x, circle.y, circle.across].map(f64::from)
    }

    /// Goes there from where it is.
    pub fn go(&mut self, to: Circle, now: Time) {
        for (motion, to) in self.place.iter_mut().zip(Self::places(to)) {
            motion.pull(now, to, Spring::MOVE);
        }
    }

    pub fn at(&self, now: Time) -> Circle {
        let [x, y, across] = self.place.map(|motion| px(motion.sample(now).value as f32));
        Circle { x, y, across }
    }

    pub fn has_landed(&self, now: Time) -> bool {
        self.place.iter().all(|motion| motion.is_settled(now))
    }
}

/// How long after a touchpad's last step its fingers are taken to be gone.
const HELD: Duration = Duration::from_millis(150);

/// Where the rows of the list are, in rows.
#[derive(Debug)]
pub struct Rows {
    first: Motion,
    /// The fill behind the one in use, which stays with the rows when they scroll.
    fill: Motion,
    /// The row it has left without going there, and how much of it is where it is now.
    jumps: Option<(f64, Motion)>,
    held: Option<Time>,
}

impl Rows {
    pub fn new(first: usize, at: usize) -> Self {
        Self { first: Motion::at(first as f64), fill: Motion::at(at as f64), jumps: None, held: None }
    }

    /// `first` is the first row that is shown now, and `at` the one in use.
    pub fn go(&mut self, first: usize, at: usize, is_still: bool, now: Time) {
        let (first, at) = (first as f64, at as f64);
        self.held = self.held.filter(|last| now < *last + HELD);
        if is_still {
            self.fill.jump(at);
        } else if (at - self.fill.target()).abs() <= 1. {
            self.fill.pull(now, at, Spring::MOVE);
        } else {
            let mut share = Motion::at(0.);
            share.to(now, 1., JUMP);
            self.jumps = Some((self.fill(now), share));
            self.fill.jump(at);
        }
        self.jumps = self.jumps.take().filter(|(_, share)| !is_still && !share.is_settled(now));
        if self.held.is_none() {
            if is_still { self.first.jump(first) } else { self.first.pull(now, first, Spring::SETTLE) }
        }
    }

    /// Fingers move the rows by so much, of which `most` can be out of sight. Says which whole row is first then.
    pub fn drag(&mut self, by: f64, most: usize, now: Time) -> usize {
        let to = (self.first(now) + by).clamp(0., most as f64);
        self.first.jump(to);
        self.held = Some(now);
        to.round() as usize
    }

    pub fn let_go(&mut self) {
        self.held = None;
    }

    pub fn first(&self, now: Time) -> f64 {
        self.first.sample(now).value
    }

    pub fn fill(&self, now: Time) -> f64 {
        self.fill.sample(now).value
    }

    /// All the fills that are seen, and how well.
    pub fn fills(&self, now: Time) -> [(f64, f32); 2] {
        let (before, new) = self.jumps.as_ref().map_or((0., 1.), |(before, motion)| (*before, share(motion, now)));
        [(self.fill(now), new), (before, 1. - new)]
    }

    pub fn is_moving(&self, now: Time) -> bool {
        self.held.is_some()
            || self.jumps.as_ref().is_some_and(|(_, share)| !share.is_settled(now))
            || !self.first.is_settled(now)
            || !self.fill.is_settled(now)
    }
}

/// An element that is only looked at: no pointer finds anything in it.
pub fn picture(id: impl Into<ElementId>, element: impl IntoElement) -> Only {
    Only { id: id.into(), inner: element.into_any_element() }
}

/// See [`picture`].
pub struct Only {
    /// So that what is in it is not taken for the same thing that is there as well.
    id: ElementId,
    inner: AnyElement,
}

impl IntoElement for Only {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Only {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.inner.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Where a pointer finds something is what is clipped here, and what is painted is not.
        window.with_content_mask(Some(ContentMask::default()), |window| self.inner.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Time {
        Time::from_start(Duration::from_millis(ms))
    }

    fn to(kind: Kind) -> Change {
        Change { to: Some(kind), ..Change::default() }
    }

    fn of(middle: &Middle, kind: Kind, ms: u64) -> Option<Seen> {
        middle.seen(at(ms)).into_iter().find(|(other, ..)| *other == kind).map(|(_, seen, _)| seen)
    }

    /// Each way there and back, turned round at a quarter, half and three quarters of it.
    #[test]
    fn what_turns_round_goes_on_from_where_it_is() {
        let ways = [
            (Some(Kind::Hint), Kind::Form),
            (Some(Kind::Hint), Kind::People),
            (Some(Kind::People), Kind::Form),
            (Some(Kind::Form), Kind::People),
            (Some(Kind::Form), Kind::Page),
            (Some(Kind::Form), Kind::Question),
            (Some(Kind::Failed), Kind::Form),
        ];
        for (from, kind) in ways {
            for turn in [40, 75, 110] {
                let mut middle = Middle::default();
                middle.go(Change { to: from, ..Change::default() }, at(0));
                middle.go(to(kind), at(2000));
                let before = of(&middle, kind, 2000 + turn).unwrap();
                middle.go(Change { to: from, ..Change::default() }, at(2000 + turn));
                let after = of(&middle, kind, 2000 + turn).unwrap();
                assert_eq!(before, after, "{from:?} to {kind:?} at {turn}");
                let next = of(&middle, kind, 2001 + turn).unwrap();
                assert!((next.share - after.share).abs() < 0.05, "{from:?} to {kind:?} at {turn}: {next:?}");
                assert_eq!(middle.seen(at(2000 + turn)).last().map(|(kind, ..)| *kind), from);
                middle.go(Change { to: from, ..Change::default() }, at(4000));
                assert!(of(&middle, kind, 4000).is_none(), "nothing is left of it");
                assert_eq!(of(&middle, from.unwrap(), 4000), Some(Seen { share: 1., below: px(0.), scale: 1. }));
                assert!(!middle.is_moving(at(4000)));
            }
        }
    }

    #[test]
    fn the_form_comes_a_moment_after_the_list_goes_unless_something_is_written() {
        let mut middle = Middle::default();
        middle.go(to(Kind::People), at(0));
        middle.go(to(Kind::Form), at(1000));
        assert_eq!(of(&middle, Kind::Form, 1040).unwrap().share, 0.);
        let written = Change { is_written: true, ..to(Kind::Form) };
        middle.go(written, at(1010));
        let first = of(&middle, Kind::Form, 1030).unwrap().share;
        assert!(first > 0.1, "{first}");
        middle.go(written, at(1030));
        assert_eq!(of(&middle, Kind::Form, 1030).unwrap().share, first, "it does not begin again");
    }

    #[test]
    fn nothing_is_left_of_the_prompt_when_somebody_is_let_in() {
        // Also of one that is still on its way.
        for (kind, begin) in [Kind::Form, Kind::Page, Kind::Failed, Kind::People].into_iter().zip([1, 40, 90, 4000]) {
            for is_still in [false, true] {
                let mut middle = Middle::default();
                middle.go(to(Kind::Hint), at(0));
                middle.go(to(kind), at(1000));
                middle.go(Change { to: None, is_over: true, is_still, ..Change::default() }, at(1000 + begin));
                let end = at(1000 + begin) + LET_IN.duration;
                assert!(middle.seen(end).iter().all(|(_, seen, _)| seen.share == 0.), "{kind:?} at {begin}");
            }
        }
    }

    #[test]
    fn without_motion_nothing_travels() {
        let mut middle = Middle::default();
        for (n, kind) in [Kind::People, Kind::Form, Kind::Page, Kind::Form, Kind::Hint].into_iter().enumerate() {
            let begin = 1000 * n as u64;
            middle.go(Change { is_still: true, ..to(kind) }, at(begin));
            for ms in [0, 30, 60, 99] {
                let seen = middle.seen(at(begin + ms));
                assert!(seen.iter().all(|(_, seen, _)| seen.below == px(0.) && seen.scale == 1.), "{seen:?}");
            }
            assert!(!middle.is_moving(at(begin + 100)));
        }
    }

    #[test]
    fn one_thing_goes_while_the_next_comes_and_the_same_one_turns_round() {
        let mut fade = Fade::default();
        let seen =
            |fade: &Fade<_, ()>, ms| fade.seen(at(ms)).map(|(key, (), share, _)| (*key, share)).collect::<Vec<_>>();
        fade.go(Some(("a", ())), OPENS, false, at(0));
        fade.go(Some(("b", ())), OPENS, false, at(1000));
        let both = seen(&fade, 1030);
        assert!(both.len() == 2 && both.iter().all(|(_, share)| *share > 0. && *share < 1.), "{both:?}");
        fade.go(Some(("a", ())), OPENS, false, at(1030));
        let turned = seen(&fade, 1030);
        assert!(turned.iter().all(|one| both.contains(one)), "{both:?} and then {turned:?}");
        fade.go(None, OPENS, false, at(3000));
        fade.go(None, OPENS, false, at(5000));
        assert!(seen(&fade, 5000).is_empty() && fade.most(at(5000)) == 0.);
    }

    #[test]
    fn a_picture_that_turns_round_in_the_air_keeps_its_place_and_speed() {
        let circle = |x, y, across| Circle { x: px(x), y: px(y), across: px(across) };
        let (row, form) = (circle(700., 500., 48.), circle(960., 380., 96.));
        let mut flight = Flight::new(1000, row, Kind::Form);
        flight.go(form, at(0));
        let speed = |flight: &Flight, ms| flight.at(at(ms)).x - flight.at(at(ms - 1)).x;
        let (before, fast) = (flight.at(at(60)), speed(&flight, 60));
        flight.go(row, at(60));
        assert_eq!(flight.at(at(60)), before);
        let next = flight.at(at(61)).x - before.x;
        assert!(next > px(0.) && next < fast * 1.05, "{fast:?} and then {next:?}");
        assert!(flight.has_landed(at(1000)) && flight.at(at(1000)) == row);
    }

    #[test]
    fn a_boot_comes_out_of_black_once_its_display_is_lit() {
        let mut begins = Beginning::new(true);
        begins.go(false, at(0));
        assert!(begins.seen(at(900)) == [0.; 2] && begins.is_moving(at(900)));
        begins.go(false, at(1000));
        begins.go(false, at(1100));
        let [paper, time] = begins.seen(at(1100));
        assert!(0. < paper && paper < time && time < 1., "{paper} {time}");
        begins.go(true, at(1100));
        assert!(begins.seen(at(1250)).iter().all(|share| *share > 0.99));
        assert!(!Beginning::new(false).is_moving(at(0)) && Beginning::new(false).seen(at(0)) == [1.; 2]);
    }

    #[test]
    fn rows_follow_fingers_exactly_and_come_to_rest_at_a_whole_one() {
        let mut rows = Rows::new(0, 0);
        assert_eq!(rows.drag(0.4, 6, at(0)), 0);
        assert_eq!(rows.drag(0.3, 6, at(10)), 1);
        rows.go(1, 0, false, at(20));
        assert!((rows.first(at(20)) - 0.7).abs() < 1e-9 && rows.is_moving(at(20)));
        rows.go(1, 0, false, at(170));
        assert!((rows.first(at(170)) - 0.7).abs() < 1e-9);
        assert!(rows.first(at(230)) > 0.8 && rows.first(at(1000)) == 1. && !rows.is_moving(at(1000)));
        assert_eq!(rows.drag(100., 6, at(1000)), 6, "not past the last");
    }

    #[test]
    fn the_fill_goes_to_the_next_row_and_jumps_to_one_further_away() {
        let mut rows = Rows::new(0, 0);
        rows.go(0, 1, false, at(0));
        assert!((0.01..0.99).contains(&rows.fill(at(60))));
        rows.go(0, 5, false, at(60));
        assert_eq!(rows.fill(at(60)), 5.);
        let [(to, new), (from, old)] = rows.fills(at(90));
        assert!(to == 5. && from < 1. && (0.01..0.99).contains(&new) && new + old == 1., "{from} {new} {old}");
        assert_eq!(rows.fills(at(200))[0], (5., 1.));
        rows.go(0, 4, true, at(60));
        assert_eq!(rows.fill(at(60)), 4.);
    }
}

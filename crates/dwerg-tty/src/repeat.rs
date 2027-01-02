//! Repeats: a display with a variable rate shows its picture again while a game draws slower than its lowest rate.
//!
//! Left alone, the display or its driver begins such a refresh itself once the longest frame time has passed. A frame that
//! comes during it waits for its end, so the same game is now on time and now a refresh late. With the repeats at even parts
//! of the game's own frame time none runs when the next frame is due.

use std::{collections::VecDeque, io, time::Duration};

use dwerg_render::Time;
use rustix::io::Errno;
use smithay::{
    backend::{
        drm::DrmDeviceFd,
        renderer::{element::Id, utils::CommitCounter},
    },
    reexports::drm::control::{AtomicCommitFlags, Device as _, atomic::AtomicModeReq, plane, property},
};

/// The frame times the next one is guessed from, which all have to leave room for the repeats.
const RECENT: usize = 16;
/// A picture that stays for longer stands still.
const GAP: Duration = Duration::from_millis(100);

/// The repeats of one display.
#[derive(Debug, Default)]
pub struct Repeat {
    /// The longest time from one refresh to the next. None where nothing is repeated.
    longest: Option<Duration>,
    shortest: Duration,
    /// The picture that is on the display, and when it was seen first.
    picture: Option<(Id, CommitCounter)>,
    came: Time,
    /// When it was handed over. No refresh of the display changes that, so it has the game's own pace.
    made: Time,
    /// The last refresh that is known of, with a new picture or without.
    last: Time,
    /// The game's last frame times, the newest first.
    gaps: VecDeque<Duration>,
    /// From one refresh to the next, and how many of these are in a frame time of the game.
    parts: Option<(Duration, u32)>,
    /// When the kernel got the one that it still has. It takes no frame before that is seen.
    on_way: Option<Time>,
    /// How long one took at most from there until it was seen. Less with each frame, so that one slow repeat is forgotten.
    slow: Duration,
    /// `FB_ID` of the plane.
    property: Option<property::Handle>,
}

impl Repeat {
    /// Of a display with this `range`, in Hz, in a mode with this `rate`, in millionths of a hertz.
    pub fn new(driver: &str, builtin: bool, range: Option<(u32, u32)>, rate: u64) -> Self {
        let is_repeated = |range| match driver {
            "apple" => builtin,
            "amdgpu" => amdgpu_repeats(range, rate),
            _ => false,
        };
        let range = range.filter(|range| range.0 > 0 && !is_repeated(*range));
        Self { longest: range.map(|(slowest, _)| Duration::from_secs(1) / slowest), ..Self::default() }
    }

    /// Notes that a frame was seen with this picture of a window that is scanned out, or with something else, and when it was
    /// handed over. Says whether a new picture had to wait for the end of a refresh without one.
    pub fn seen(&mut self, made: Time, at: Time, picture: Option<&(Id, CommitCounter)>, shortest: Duration) -> bool {
        let Some(picture) = picture else {
            self.rests();
            return false;
        };
        let last = std::mem::replace(&mut self.last, at);
        self.shortest = shortest;
        if self.picture.as_ref() == Some(picture) {
            return false;
        }
        let waited = self.parts.is_some() && last > self.came && at - last <= shortest * 17 / 16 + self.slow;
        let before = self.picture.replace(picture.clone());
        self.came = at;
        let gap = made - std::mem::replace(&mut self.made, made);
        if before.is_some_and(|(window, _)| window == picture.0) && gap <= GAP {
            self.gaps.truncate(RECENT - 1);
            self.gaps.push_front(gap);
        } else {
            self.gaps.clear();
        }
        self.slow -= self.slow / 64;
        self.parts = self.split();
        waited
    }

    /// Nothing is known of the next frame.
    pub fn rests(&mut self) {
        (self.picture, self.parts) = (None, None);
        self.gaps.clear();
    }

    /// Nobody will hear of one that was on its way.
    pub fn lost(&mut self) {
        self.on_way = None;
        self.rests();
    }

    /// For how long a repeat keeps the display from a new picture.
    fn taken(&self) -> Duration {
        self.shortest + self.slow
    }

    fn split(&self) -> Option<(Duration, u32)> {
        let (longest, shortest) = (self.longest?, self.shortest);
        let mut gaps: Vec<_> = self.gaps.iter().copied().collect();
        gaps.sort_unstable();
        let gap = *gaps.get((RECENT - 1) / 2)?;
        let (least, most) = (*gaps.first()?, *gaps.get(RECENT - 1)?);
        if gap <= longest {
            return None;
        }
        // None of these frames may come before the last repeat is over, or after the display has begun a refresh itself.
        let is_safe = |last: Duration| last + self.taken() + shortest / 5 <= least && most <= last + longest;
        // In the middle of the range there is as much room for a frame that is early as for one that is late.
        let (middle, room) = ((shortest + longest) / 2, shortest * 5 / 4..=longest * 15 / 16);
        let parts = (2..=(gap.as_nanos() / shortest.as_nanos().max(1)) as u32).map(|parts| (gap / parts, parts));
        let fits = parts.filter(|(part, parts)| room.contains(part) && is_safe(*part * (parts - 1)));
        fits.min_by_key(|(part, _)| part.abs_diff(middle))
    }

    /// When the picture is to be shown again, if it is.
    pub fn due(&self) -> Option<Time> {
        let (part, parts) = self.parts?;
        (1..parts).map(|n| self.made + part * n).find(|due| *due >= self.last + self.shortest)
    }

    /// Until when a change of the pointer alone waits for the next refresh, or `otherwise` without repeats.
    pub fn holds(&self, otherwise: Time) -> Time {
        let (Some((part, parts)), Some(longest)) = (self.parts, self.longest) else { return otherwise };
        self.due().unwrap_or(self.made + part * (parts - 1) + longest)
    }

    /// Whether the repeat that was due then can still go, and is over before the next picture. A frame that is still to be drawn
    /// goes first, and so does the pointer where it was `held` until then.
    pub fn goes(&self, due: Time, now: Time, is_frame_coming: bool, held: Option<Time>) -> bool {
        let next = self.parts.map(|(part, parts)| self.made + part * parts);
        let is_free = self.on_way.is_none() && !is_frame_coming && held != Some(due);
        is_free && self.due() == Some(due) && next.is_some_and(|next| now + self.taken() <= next)
    }

    /// The repeat that had given way to a frame which showed nothing new, while there is still time for it.
    pub fn left_over(&self, now: Time) -> Option<Time> {
        self.due().filter(|due| *due <= now && self.goes(*due, now, false, None))
    }

    /// Hands one over now. A driver that refuses it is not asked again.
    pub fn send(&mut self, name: &str, now: Time, commit: impl FnOnce(&mut Self) -> io::Result<()>) {
        match commit(self) {
            Ok(()) => self.on_way = Some(now),
            // Something else is on its way there, which refreshes the display as well, or another session has the display.
            Err(error) if matches!(Errno::from_io_error(&error), Some(Errno::BUSY | Errno::ACCESS)) => {}
            Err(error) => {
                tracing::warn!(%error, name, "the driver shows no picture again, so a slow game is less even");
                self.longest = None;
                self.rests();
            }
        }
    }

    /// Commits the picture that is on a plane once more.
    pub fn commit(&mut self, card: &DrmDeviceFd, plane: plane::Handle) -> io::Result<()> {
        let missing = |what| io::Error::new(io::ErrorKind::NotFound, what);
        let picture = card.get_plane(plane)?.framebuffer().ok_or_else(|| missing("the plane has no picture"))?;
        let property = match self.property {
            Some(property) => property,
            None => {
                let all = card.get_properties(plane)?;
                let is_it = |id: &property::Handle| card.get_property(*id).is_ok_and(|it| it.name() == c"FB_ID");
                let found = all.iter().map(|(id, _)| *id).find(is_it);
                *self.property.insert(found.ok_or_else(|| missing("the plane has no FB_ID"))?)
            }
        };
        let mut request = AtomicModeReq::new();
        request.add_property(plane, property, property::Value::Framebuffer(Some(picture)));
        card.atomic_commit(AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT, request)
    }

    pub fn is_on_way(&self) -> bool {
        self.on_way.is_some()
    }

    /// The pipe has shown its next picture. Says whether that was a repeat.
    pub fn landed(&mut self, at: Time) -> bool {
        let Some(sent) = self.on_way.take() else { return false };
        self.last = at;
        self.slow = self.slow.max(at - sent);
        true
    }

    /// When the display was last refreshed, as far as is known.
    pub fn last(&self) -> Time {
        self.last
    }
}

/// Whether amdgpu repeats the frames of a slow game itself on a display with this range, in Hz, in a mode with this rate, in
/// millionths of a hertz. By `mod_freesync_build_vrr_params` of its `freesync.c` (MIT) it does where the highest rate, which the
/// mode limits, is at least twice the lowest. Where the display says exactly twice and the mode is the highest rate to a tenth of
/// a hertz, half the mode's rate is the lowest.
fn amdgpu_repeats((slowest, fastest): (u32, u32), rate: u64) -> bool {
    let [slowest, fastest] = [slowest, fastest].map(|hertz| u64::from(hertz) * 1_000_000);
    let is_double = fastest == slowest * 2 && fastest == (rate + 50_000) / 100_000 * 100_000;
    is_double || fastest.min(rate) >= slowest * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same numbers from 0 to 1 in each run.
    struct Random(u64);

    impl Random {
        fn number(&mut self) -> f64 {
            self.0 = self.0 * 16_807 % 2_147_483_647;
            self.0 as f64 / 2_147_483_647.
        }
    }

    /// How long a display takes at most to show what it was given, and whether that differs from one time to the next.
    #[derive(Clone, Copy, Default)]
    struct Late {
        most: Duration,
        is_random: bool,
    }

    impl Late {
        fn by(self, random: &mut Random) -> Duration {
            if self.is_random { self.most.mul_f64(random.number()) } else { self.most }
        }
    }

    /// A display that begins a refresh itself when none came for its longest frame time.
    struct Panel {
        repeat: Repeat,
        picture: (Id, CommitCounter),
        shortest: Duration,
        longest: Duration,
        refuses: bool,
        late: Late,
        /// For the frames and for the repeats, so that a frame is as late with repeats as without.
        random: [Random; 2],
        last: Time,
        /// The last refresh that Dwerg hears of: one with a new picture or one that it asked for.
        known: Time,
        /// When the game was done with each picture, when it was seen first, and how many of them had to wait.
        ready: Vec<Time>,
        seen: Vec<Time>,
        waited: usize,
        /// The repeats that were asked for, and the refreshes that nobody asked for.
        asked: Vec<Time>,
        own: usize,
    }

    impl Panel {
        fn new(slowest: u32, fastest: u32) -> Self {
            Self::of("i915", slowest, fastest)
        }

        fn of(driver: &str, slowest: u32, fastest: u32) -> Self {
            Self {
                repeat: Repeat::new(driver, false, Some((slowest, fastest)), u64::from(fastest) * 1_000_000),
                picture: (Id::new(), CommitCounter::default()),
                shortest: Duration::from_secs(1) / fastest,
                longest: Duration::from_secs(1) / slowest,
                refuses: false,
                late: Late::default(),
                random: [Random(5), Random(77)],
                last: Time::ZERO,
                known: Time::ZERO,
                ready: Vec::new(),
                seen: Vec::new(),
                waited: 0,
                asked: Vec::new(),
                own: 0,
            }
        }

        fn pass(&mut self, until: Time) {
            loop {
                let own = self.last + self.longest;
                match self.repeat.due() {
                    Some(due) if due < until && due < own && self.repeat.goes(due, due, false, None) => {
                        self.asked.push(due);
                        let refuses = self.refuses;
                        self.repeat.send("DP-1", due, |_| if refuses { Err(Errno::INVAL.into()) } else { Ok(()) });
                        if self.repeat.is_on_way() {
                            assert!(due >= self.known + self.shortest, "faster than the display can");
                            let at = (due + self.late.by(&mut self.random[1])).max(self.last + self.shortest);
                            assert!(self.repeat.landed(at));
                            (self.last, self.known) = (at, at);
                        }
                    }
                    _ if own < until => (self.last, self.own) = (own, self.own + 1),
                    _ => break,
                }
            }
        }

        /// The game is done with a picture so long after it was with the last one.
        fn draw(&mut self, gaps: impl IntoIterator<Item = f64>) {
            let mut at = self.last;
            for gap in gaps {
                at = at + Duration::from_secs_f64(gap / 1000.);
                self.pass(at);
                let made = at.max(self.known + self.shortest);
                let seen = (made + self.late.by(&mut self.random[0])).max(self.last + self.shortest);
                self.waited += usize::from(seen > at);
                (self.last, self.known) = (seen, seen);
                self.ready.push(at);
                self.seen.push(seen);
                self.picture.1.increment();
                self.repeat.seen(made, seen, Some(&self.picture), self.shortest);
            }
        }

        fn begins_anew(&mut self) {
            (self.own, self.waited) = (0, 0);
            self.asked.clear();
            self.ready.clear();
            self.seen.clear();
        }

        /// For how long all frames waited after the first ones.
        fn waiting(&self, first: usize) -> f64 {
            self.seen.iter().zip(&self.ready).skip(first).map(|(seen, ready)| ms(*seen - *ready)).sum()
        }
    }

    fn ms(time: Duration) -> f64 {
        time.as_secs_f64() * 1000.
    }

    /// What the repeats did to a game with these frame times on a display of 48 to 144 Hz.
    struct Effect {
        repeats: usize,
        /// The frames that came later than without repeats, and by how much at most.
        later: usize,
        most: f64,
        /// For how long all frames waited, without repeats and with them.
        waiting: [f64; 2],
        /// The part of it that is left once enough frame times are known.
        settled: f64,
    }

    impl Effect {
        fn on(gaps: &[f64], late: Late, refuses: bool) -> Self {
            let mut without = Panel { repeat: Repeat::default(), late, ..Panel::new(48, 144) };
            let mut with = Panel { late, refuses, ..Panel::new(48, 144) };
            without.draw(gaps.iter().copied());
            with.draw(gaps.iter().copied());
            assert!(without.asked.is_empty());
            let later = with.seen.iter().zip(&without.seen).map(|(with, without)| ms(*with - *without));
            let later: Vec<_> = later.filter(|later| *later > 0.05).collect();
            Self {
                repeats: with.asked.len(),
                later: later.len(),
                most: later.iter().copied().fold(0., f64::max),
                waiting: [without.waiting(0), with.waiting(0)],
                settled: with.waiting(RECENT + 1),
            }
        }
    }

    /// Frame times that are off by up to this part, the same ones in each run.
    fn uneven(rate: f64, part: f64) -> Vec<f64> {
        let mut random = Random(1);
        (0..1000).map(|_| 1000. / rate * (1. + part * (random.number() * 2. - 1.))).collect()
    }

    #[test]
    fn a_game_at_25_is_shown_evenly_from_48_to_144() {
        for rate in [22., 23., 24., 25., 26., 30., 40., 47.] {
            let mut panel = Panel::new(48, 144);
            panel.draw([1000. / rate; 20]);
            panel.begins_anew();
            panel.draw([1000. / rate; 100]);
            assert_eq!((panel.own, panel.waited), (0, 0), "at {rate} no refresh runs that Dwerg did not ask for");
            let gaps = panel.seen.windows(2).map(|two| (two[1] - two[0]).as_secs_f64() * 1000.);
            gaps.for_each(|gap| assert!((gap - 1000. / rate).abs() < 0.01, "{gap} at {rate}"));
        }
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        panel.begins_anew();
        panel.draw([40.; 10]);
        assert_eq!(panel.asked.len(), 20, "75 refreshes a second, which is near the middle");
    }

    #[test]
    fn a_game_just_below_the_lowest_rate_is_even_wherever_it_begins() {
        for rate in [46.5, 47., 47.5, 47.9] {
            for begins in 20..40 {
                let mut panel = Panel::new(48, 144);
                panel.draw(vec![1000. / rate; begins]);
                panel.begins_anew();
                panel.draw([1000. / rate; 100]);
                assert_eq!((panel.asked.len(), panel.own, panel.waited), (100, 0, 0), "{rate} after {begins}");
            }
        }
    }

    #[test]
    fn a_game_that_is_a_little_uneven_meets_no_repeat() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        panel.begins_anew();
        panel.draw([40., 43., 38., 41., 36., 44., 39.].into_iter().cycle().take(70));
        assert_eq!((panel.own, panel.waited), (0, 0));
    }

    #[test]
    fn nothing_is_repeated_above_the_lowest_rate() {
        for rate in [48.5, 60., 100., 144.] {
            let mut panel = Panel::new(48, 144);
            panel.draw([1000. / rate; 50]);
            assert!(panel.asked.is_empty(), "{rate}");
        }
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        panel.begins_anew();
        panel.draw([1000. / 60.; 50]);
        assert!(panel.asked.len() <= 4, "it ends with the first frames that are faster");
    }

    #[test]
    fn a_game_that_gets_just_above_the_lowest_rate_is_soon_not_repeated() {
        for rate in [48.5, 50., 51.] {
            let mut panel = Panel::new(48, 144);
            panel.draw([1000. / 47.; 20]);
            panel.begins_anew();
            panel.draw([1000. / rate; 12]);
            assert!(!panel.asked.is_empty(), "the next frame was taken for a slow one");
            panel.begins_anew();
            panel.draw([1000. / rate; 200]);
            assert!(panel.asked.is_empty(), "{rate}");
        }
    }

    #[test]
    fn a_rate_that_wavers_around_the_lowest_one_meets_no_repeat() {
        let wavers = [20., 21.6, 20.2, 21.4, 21.2, 20.1, 20.4, 21.5];
        let gaps: Vec<_> = wavers.into_iter().cycle().take(400).collect();
        let Effect { later, waiting: [without, with], .. } = Effect::on(&gaps, Late::default(), false);
        assert!(later == 0 && with <= without, "{later} came later, {without} ms of waiting became {with}");
    }

    #[test]
    fn a_game_that_stops_is_not_repeated_on_and_on() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        panel.begins_anew();
        panel.pass(panel.last + Duration::from_secs(10));
        assert_eq!((panel.asked.len(), panel.repeat.due()), (2, None));
        // The pointer may move as it likes then.
        let now = panel.last;
        assert!(panel.repeat.holds(Time::ZERO) < now);
        panel.begins_anew();
        panel.draw([40.]);
        assert_eq!(panel.repeat.due(), None, "a picture after a rest says nothing of the next");
        panel.repeat.rests();
        assert_eq!(panel.repeat.due(), None);
    }

    #[test]
    fn a_range_that_is_too_narrow_is_left_alone() {
        for rate in [24., 25., 30., 40., 47.] {
            let mut panel = Panel::new(48, 60);
            panel.draw([1000. / rate; 20]);
            assert!(panel.asked.is_empty(), "{rate}");
        }
    }

    #[test]
    fn a_driver_that_refuses_is_asked_once() {
        let mut panel = Panel { refuses: true, ..Panel::new(48, 144) };
        panel.draw([40.; 50]);
        assert_eq!(panel.asked.len(), 1);
        let mut repeat = Panel::new(48, 144).repeat;
        for passes in [Errno::BUSY, Errno::ACCESS] {
            repeat.send("DP-1", Time::ZERO, |_| Err(passes.into()));
            assert!(repeat.longest.is_some() && !repeat.is_on_way(), "{passes} says nothing of the next one");
        }
    }

    #[test]
    fn what_repeats_by_itself_is_left_alone() {
        let mut panel = Panel::of("amdgpu", 48, 144);
        panel.draw([40.; 20]);
        assert!(panel.asked.is_empty());
        let has = |driver, builtin, range| Repeat::new(driver, builtin, range, 120_000_000).longest.is_some();
        assert!(has("apple", false, Some((48, 120))) && has("i915", true, Some((48, 120))));
        assert!(!has("apple", true, Some((24, 120))));
        assert!(!has("i915", false, None) && !has("i915", false, Some((0, 120))));
    }

    #[test]
    fn amdgpu_gets_repeats_where_it_makes_none() {
        let mut panel = Panel::of("amdgpu", 48, 90);
        panel.draw([1000. / 26.; 20]);
        panel.begins_anew();
        panel.draw([1000. / 26.; 50]);
        assert_eq!((panel.asked.len(), panel.own, panel.waited), (50, 0, 0), "52 refreshes a second");
        // The lowest and the highest rate of the display, and the mode's.
        for (slowest, fastest, mode, is_repeated) in [
            (48, 144, 143_973_000, true),
            (48, 144, 90_000_000, false),
            (60, 119, 119_000_000, false),
            (60, 120, 120_000_000, true),
            (60, 120, 119_982_000, true),
            (60, 120, 119_880_000, false),
            (72, 144, 143_973_000, true),
            (72, 145, 143_973_000, false),
        ] {
            let repeat = Repeat::new("amdgpu", false, Some((slowest, fastest)), mode);
            assert_eq!(repeat.longest.is_none(), is_repeated, "{slowest} to {fastest} Hz at {mode}");
        }
    }

    #[test]
    fn a_stutter_or_two_start_no_repeats_above_the_lowest_rate() {
        for rate in [50., 60., 90.] {
            for first in 0..20 {
                for apart in 0..8 {
                    let mut gaps = [1000. / rate; 40];
                    (gaps[first], gaps[first + apart]) = (40., 40.);
                    let effect = Effect::on(&gaps, Late::default(), false);
                    assert_eq!((effect.repeats, effect.later), (0, 0), "{rate}, at {first} and {apart} after it");
                }
            }
        }
    }

    /// Frame times by name, and whether repeats may be sent for them at all.
    fn series() -> Vec<(String, bool, Vec<f64>)> {
        let steady = |rate: f64, frames: usize| vec![1000. / rate; frames];
        let mut all = vec![("28 and 41.5 ms in turn".into(), true, [vec![10.], [28., 41.5].repeat(100)].concat())];
        for rate in (23..=60).map(f64::from).chain([47.9, 48.1]) {
            all.push((format!("steady {rate}"), rate < 48., steady(rate, 400)));
        }
        for percent in [10., 20.] {
            for rate in (23..=60).map(f64::from) {
                let is_ever_below = rate / (1. + percent / 100.) < 48.;
                all.push((format!("{rate}, uneven by {percent}%"), is_ever_below, uneven(rate, percent / 100.)));
            }
        }
        // The first frame is no part of the pattern, so the display's own refreshes fall elsewhere in it.
        for percent in [5., 10., 20., 35.] {
            let off = percent / 100.;
            for rate in (24..=60).map(f64::from) {
                for (name, beats) in [
                    ("two in turn", vec![1. - off, 1. + off]),
                    ("three in turn", vec![1. - off, 1., 1. + off]),
                    ("one long, two short", vec![1. + off, 1. - off / 2., 1. - off / 2.]),
                ] {
                    let beats: Vec<_> = beats.into_iter().map(|beat| 1000. / rate * beat).collect();
                    let is_ever_below = beats.iter().any(|beat| *beat > 1000. / 48.);
                    let gaps = [vec![10.], beats.repeat(300 / beats.len())].concat();
                    all.push((format!("{rate}, {name}, {percent}%"), is_ever_below, gaps));
                }
            }
        }
        for (rate, stutter) in [(25., 75.), (40., 60.), (50., 40.), (60., 40.)] {
            let one = [steady(rate, 19), vec![stutter]].concat();
            all.push((format!("{rate}, one of {stutter} ms in 20"), rate < 48., one.repeat(20)));
            for apart in 1..5 {
                let two = [one.clone(), steady(rate, apart - 1), vec![stutter]].concat();
                all.push((format!("{rate}, two of {stutter} ms, {apart} apart"), rate < 48., two.repeat(20)));
            }
        }
        for frames in [30_u32, 120] {
            let up: Vec<_> = (0..frames).map(|n| 1000. / (30. + 30. * f64::from(n) / f64::from(frames))).collect();
            let down = up.iter().rev().copied().collect();
            all.push((format!("30 up to 60 in {frames}"), true, [up, steady(60., 40)].concat().repeat(5)));
            all.push((format!("60 down to 30 in {frames}"), true, [steady(60., 40), down].concat().repeat(5)));
        }
        all.push(("25 and 60 in turn".into(), true, [steady(25., 30), steady(60., 30)].concat().repeat(8)));
        all.push(("25 with pauses of 3 s".into(), true, [steady(25., 30), vec![3000.]].concat().repeat(5)));
        all.push(("60 with pauses of 3 s".into(), false, [steady(60., 30), vec![3000.]].concat().repeat(5)));
        all
    }

    #[test]
    fn repeats_cost_no_series_of_frame_times_much() {
        let refresh = Duration::from_secs(1) / 144;
        let always = |most| Late { most, is_random: false };
        let flips = [
            ("on time", always(Duration::ZERO)),
            ("1.7 ms late", always(refresh / 4)),
            ("3.5 ms late", always(refresh / 2)),
            ("6.9 ms late", always(refresh)),
            ("late at random", Late { most: refresh, is_random: true }),
        ];
        println!("| Frames a second | Flips | Frames | Repeats | Later | By at most, ms | Waited without, ms | with |");
        println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
        for (name, may_repeat, gaps) in series() {
            let frames = gaps.len();
            for (flip, late) in flips {
                let Effect { repeats, later, most, waiting: [without, with], settled } = Effect::on(&gaps, late, false);
                println!("| {name} | {flip} | {frames} | {repeats} | {later} | {most:.1} | {without:.0} | {with:.0} |");
                let name = format!("{name}, flips {flip}");
                if !may_repeat {
                    assert_eq!((repeats, later), (0, 0), "{name}");
                }
                // A repeat that is late itself is in the way for as much longer, until that is known of it.
                let limit = ms(refresh + late.most) + 0.01;
                assert!(most < limit, "{name}: one came {most} ms later, which is more than a refresh");
                assert!(with <= without + 0.2 * frames as f64, "{name}: {without} ms of waiting became {with}");
                // Flips that are all late move the display's own refreshes, and with them which frames wait.
                if late.most.is_zero() || late.is_random {
                    assert!(later * 4 <= frames, "{name}: {later} of {frames} came later");
                }
                if name.starts_with("steady") && late.most.is_zero() {
                    assert!(later <= 1 && settled < 0.1, "{name}: {later} came later, and {settled} ms are left");
                }
            }
            let refused = Effect::on(&gaps, Late::default(), true);
            assert!(refused.repeats <= 1 && refused.later == 0, "{name}, with a driver that refuses");
            assert_eq!(refused.waiting[0], refused.waiting[1], "{name}, with a driver that refuses");
        }
    }

    #[test]
    fn a_rate_that_varies_no_more_ends_the_repeats_and_waits_for_the_last_one() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let due = panel.repeat.due().unwrap();
        panel.repeat.send("DP-1", due, |_| Ok(()));
        // What a frame without a variable rate says.
        panel.repeat.rests();
        assert!(panel.repeat.is_on_way(), "the kernel takes no frame yet");
        assert_eq!((panel.repeat.due(), panel.repeat.left_over(due)), (None, None));
        let landed = due + panel.shortest;
        assert!(panel.repeat.landed(landed) && !panel.repeat.landed(landed), "the next flip is a frame's");
        for n in 1..30 {
            let at = landed + panel.shortest * n * 6;
            assert!(!panel.repeat.seen(at, at, None, panel.shortest));
            assert_eq!(panel.repeat.due(), None);
        }
        (panel.last, panel.known) = (landed + panel.shortest * 180, landed + panel.shortest * 180);
        panel.begins_anew();
        panel.draw([40.; 12]);
        assert!(panel.asked.is_empty(), "nothing is known of the game when the rate varies again");
        panel.draw([40.; 10]);
        assert!(!panel.asked.is_empty());
    }

    #[test]
    fn a_flip_that_is_late_leaves_no_more_time_for_a_repeat() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let after = |ms: u64| panel.last + Duration::from_millis(40 + ms);
        let (made, seen, still, over) = (after(0), after(5), after(33), after(36));
        panel.picture.1.increment();
        panel.repeat.seen(made, seen, Some(&panel.picture), panel.shortest);
        let due = panel.repeat.due().unwrap();
        assert_eq!(panel.repeat.left_over(still), Some(due));
        assert!(!panel.repeat.goes(due, over, false, None), "the next frame comes at 40 ms and not at 45");
        assert_eq!(panel.repeat.left_over(over), None);
    }

    #[test]
    fn a_frame_that_is_still_to_be_drawn_goes_before_a_repeat() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let due = panel.repeat.due().unwrap();
        assert!(!panel.repeat.goes(due, due, true, None));
        assert!(panel.repeat.goes(due, due, false, None));
    }

    #[test]
    fn a_frame_without_a_difference_costs_no_repeat() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let (first, came) = (panel.repeat.due().unwrap(), panel.last);
        assert_eq!(panel.repeat.left_over(came + Duration::from_millis(5)), None, "it still has its timer");
        assert!(!panel.repeat.goes(first, first, false, Some(first)), "the pointer waits for the same moment");
        // It had not moved after all, or its frame would have been seen.
        let now = first + Duration::from_millis(1);
        assert_eq!(panel.repeat.left_over(now), Some(first));
        panel.repeat.send("DP-1", now, |_| Ok(()));
        assert!(panel.repeat.landed(now));
        let second = panel.repeat.due().unwrap();
        assert!(second > first && panel.repeat.goes(second, second, false, Some(first)));
    }

    #[test]
    fn a_repeat_that_was_missed_is_not_armed_again() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let (due, came) = (panel.repeat.due().unwrap(), panel.last);
        // The game pauses, and frames without a difference follow.
        for after in [34, 40, 100, 5000] {
            let now = came + Duration::from_millis(after);
            assert_eq!((panel.repeat.due(), panel.repeat.left_over(now)), (Some(due), None), "{after} ms after it");
        }
    }

    #[test]
    fn a_pointer_that_moves_goes_with_the_repeats() {
        let mut panel = Panel::new(48, 144);
        let otherwise = Time::from_start(Duration::from_secs(99));
        assert_eq!(panel.repeat.holds(otherwise), otherwise);
        panel.draw([42.; 20]);
        let (came, part) = (panel.last, Duration::from_secs_f64(0.014));
        let near = |at: Time, to: Time| (at - to).max(to - at) < Duration::from_micros(5);
        assert!(near(panel.repeat.holds(otherwise), came + part));
        // It is in a frame of its own, in the place of the first.
        panel.repeat.seen(came + part, came + part, Some(&panel.picture), panel.shortest);
        assert!(near(panel.repeat.holds(otherwise), came + part * 2));
        panel.repeat.seen(came + part * 2, came + part * 2, Some(&panel.picture), panel.shortest);
        assert_eq!(panel.repeat.due(), None);
        assert!(near(panel.repeat.holds(otherwise), came + part * 2 + panel.longest));
    }

    #[test]
    fn a_repeat_that_is_late_does_not_run_into_the_next_picture() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let (came, ms) = (panel.last, Duration::from_millis);
        let first = panel.repeat.due().unwrap();
        assert!(panel.repeat.goes(first, first + ms(2), false, None));
        assert!(!panel.repeat.goes(first, came + ms(34), false, None));
        assert!(!panel.repeat.goes(came + ms(1), came + ms(1), false, None), "it was for a picture before this one");
    }

    #[test]
    fn a_picture_that_had_to_wait_is_counted() {
        let mut panel = Panel::new(48, 144);
        panel.draw([40.; 20]);
        let came = panel.last;
        // When the repeat was handed over and seen, and when the next picture was.
        let times = [(26, 26, 33, true), (26, 26, 40, false), (24, 26, 35, true), (26, 26, 35, false)];
        for (sent, landed, next, waits) in times {
            let [sent, landed, next] = [sent, landed, next].map(|after| came + Duration::from_millis(after));
            panel.repeat.on_way = Some(sent);
            assert!(panel.repeat.landed(landed));
            panel.picture.1.increment();
            let waited = panel.repeat.seen(next, next, Some(&panel.picture), panel.shortest);
            assert_eq!(waited, waits, "{next:?}");
            panel = Panel::new(48, 144);
            panel.draw([40.; 20]);
            assert_eq!(panel.last, came);
        }
    }
}

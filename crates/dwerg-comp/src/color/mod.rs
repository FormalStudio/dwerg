//! The colour of the displays: warmer at night, the white the user wants, and what a display's profile says of it. Must
//! never know how a display is told; it gives a backend one [`Colour`] for each, and [`Colour::pipeline`] makes of it
//! what the hardware can do.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use chrono::{DateTime, FixedOffset, TimeDelta};
use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_protocol::server::dwerg_desktop_v1::{DwergDesktopV1, NightLight as Told};
use dwerg_settings::{Either, Night, NightLight, Times};
use smithay::reexports::wayland_server::Resource as _;

use crate::{State, TimerId};

pub mod icc;
pub mod light;
mod night;
mod sun;

use icc::{Matrix, Profile};
use light::{DAYLIGHT, Gains};
pub use sun::Place;

/// How long it takes to another colour that somebody asked for.
const FADE: Duration = Duration::from_secs(1);

/// How often it changes on its way.
const STEP: Duration = Duration::from_millis(40);

/// A step of this many mireds is not seen, and needs no way to it.
const UNSEEN: f64 = 3.;

/// How warm and how cold the white of a display gets for the light in the room. A candle would make it orange.
const ROOMS: (f64, f64) = (3500., 7500.);

/// How much of the way to the light in the room it goes. All of it looks like a mistake beside what is lit.
const FOLLOWS: f64 = 0.5;

/// What is done to the picture of a display.
#[derive(Clone, Debug, PartialEq)]
pub struct Colour {
    /// How much is left of each channel.
    pub gains: Gains,
    /// What the display is like, where that is known.
    pub profile: Option<Arc<Profile>>,
}

impl Default for Colour {
    fn default() -> Self {
        Self { gains: [1.; 3], profile: None }
    }
}

/// What a display's hardware has for it: a table, then a matrix, then a table. Zero is no table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Able {
    /// The entries of the first table.
    pub degamma: usize,
    /// Whether it has the matrix.
    pub matrix: bool,
    /// The entries of the last table.
    pub gamma: usize,
}

/// A table with red, green and blue for each entry.
pub type Table = Vec<[u16; 3]>;

/// What the hardware is to do. None for a part that is to let everything through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pipeline {
    /// From the values of the picture.
    pub degamma: Option<Table>,
    /// Rows for red, green and blue.
    pub matrix: Option<Matrix>,
    /// To the values of the display.
    pub gamma: Option<Table>,
}

fn table(entries: usize, value: impl Fn(usize, f64) -> f64) -> Table {
    let last = entries.saturating_sub(1).max(1) as f64;
    let entry = |at: usize| {
        std::array::from_fn(|channel| (value(channel, at as f64 / last).clamp(0., 1.) * 65_535.).round() as u16)
    };
    (0..entries).map(entry).collect()
}

fn diagonal(gains: Gains) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| if row == column { gains[row] } else { 0. }))
}

impl Colour {
    /// Whether the picture stays as it is.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// The most of it that this hardware can do. Without tables a profile has no effect, as its curves are what most of it
    /// is about, and with one table only its curves have.
    pub fn pipeline(&self, able: Able) -> Pipeline {
        let gains = (self.gains != [1.; 3]).then_some(self.gains);
        let Some(profile) = self.profile.as_deref().filter(|_| able.gamma > 0) else {
            return match gains {
                Some(gains) if able.matrix => Pipeline { matrix: Some(diagonal(gains)), ..Pipeline::default() },
                Some(gains) if able.gamma > 0 => {
                    Pipeline { gamma: Some(table(able.gamma, |channel, x| x * gains[channel])), ..Pipeline::default() }
                }
                _ => Pipeline::default(),
            };
        };
        // Light has most of its steps where eyes see none, so that a short table after the matrix shows bands.
        if able.matrix && able.degamma >= 256 && able.gamma >= 1024 {
            return Pipeline {
                degamma: Some(table(able.degamma, |_, x| icc::light(x))),
                matrix: Some(icc::times(diagonal(light::linear(self.gains)), profile.matrix())),
                gamma: Some(table(able.gamma, |channel, x| profile.value(channel, x))),
            };
        }
        let rest = if able.matrix { [1.; 3] } else { self.gains };
        Pipeline {
            degamma: None,
            matrix: gains.filter(|_| able.matrix).map(diagonal),
            gamma: Some(table(able.gamma, |channel, x| profile.value(channel, icc::light(x * rest[channel])))),
        }
    }
}

/// What is said of a display.
#[derive(Clone, Debug, PartialEq)]
struct Said {
    id: OutputId,
    is_builtin: bool,
    /// In kelvin. Without it the laptop's own follows the light in the room.
    white: Option<u32>,
    profile: Option<PathBuf>,
}

struct Screen {
    /// The temperature it has, and the one it goes to since then.
    from: f64,
    to: f64,
    since: Option<Time>,
    colour: Option<Arc<Colour>>,
}

impl Screen {
    fn new(kelvin: f64) -> Self {
        Self { from: kelvin, to: kelvin, since: None, colour: None }
    }

    fn at(&self, now: Time) -> f64 {
        let Some(since) = self.since else { return self.to };
        let t = ((now - since).as_secs_f64() / FADE.as_secs_f64()).min(1.);
        light::between(self.from, self.to, t * t * (3. - 2. * t))
    }

    /// The temperature now, on the way to this one. Says whether it is there.
    fn go(&mut self, to: f64, now: Time, at_once: bool) -> (f64, bool) {
        let is_seen = light::apart(self.to, to) > UNSEEN;
        if is_seen && !at_once {
            (self.from, self.since) = (self.at(now), Some(now));
        }
        self.to = to;
        if at_once || self.since.is_some_and(|since| now - since >= FADE) {
            self.since = None;
        }
        (self.at(now), self.since.is_none())
    }
}

/// A profile that was asked for.
enum Read {
    /// It is on its way.
    Soon,
    There(Arc<Profile>),
    /// It cannot be used.
    Not,
}

/// What a look at the colours comes to.
struct Look {
    /// Those that are different now.
    changed: Vec<(OutputId, Arc<Colour>)>,
    /// How long it is right. None for as long as nothing else is said.
    again: Option<Duration>,
    /// The profiles that have to be read.
    read: Vec<PathBuf>,
}

/// The colours of all displays.
#[derive(Default)]
pub(crate) struct Colours {
    place: Option<Place>,
    /// The temperature of the light in the room.
    room: Option<f64>,
    off_until: Option<DateTime<FixedOffset>>,
    /// What `off_until` was said of.
    when: Option<Either<Night, Times>>,
    /// The profiles that the machine has for its displays.
    offered: BTreeMap<OutputId, PathBuf>,
    profiles: BTreeMap<PathBuf, Read>,
    screens: BTreeMap<OutputId, Screen>,
    timer: Option<TimerId>,
    told: Option<Told>,
}

impl Colours {
    fn white(&self, said: &Said) -> f64 {
        match (said.white, self.room) {
            (Some(white), _) => white.into(),
            (None, Some(room)) if said.is_builtin => light::between(DAYLIGHT, room.clamp(ROOMS.0, ROOMS.1), FOLLOWS),
            (None, _) => DAYLIGHT,
        }
    }

    fn look(
        &mut self,
        now: Time,
        wall: DateTime<FixedOffset>,
        night: &NightLight,
        displays: &[Said],
        at_once: bool,
    ) -> Look {
        if self.when.replace(night.when).is_some_and(|before| before != night.when) {
            self.off_until = None;
        }
        self.off_until = self.off_until.filter(|until| *until > wall);
        let tonight = night::at(night, self.place, self.off_until, wall);
        let is_off = night.when == Either::This(Night::Off);
        self.told = Some(match () {
            () if is_off => Told::Off,
            () if self.off_until.is_some() => Told::Skipped,
            () if night.when == Either::This(Night::Sun) && self.place.is_none() => Told::Nowhere,
            () if tonight.share > 0. => Told::Night,
            () => Told::Day,
        });

        self.screens.retain(|id, _| displays.iter().any(|said| said.id == *id));
        self.profiles.retain(|path, _| displays.iter().any(|said| said.profile.as_ref() == Some(path)));
        let mut look = Look { changed: Vec::new(), again: (!is_off).then(|| wait(tonight.again)), read: Vec::new() };
        for said in displays {
            let white = self.white(said);
            let warm = f64::from(night.temperature).min(white);
            let to = light::between(white, warm, tonight.share);
            let screen = self.screens.entry(said.id).or_insert_with(|| Screen::new(to));
            let (kelvin, is_there) = screen.go(to, now, at_once);
            if !is_there {
                look.again = Some(STEP);
            }
            let profile = said.profile.as_ref().and_then(|path| match self.profiles.get(path) {
                Some(Read::There(profile)) => Some(profile.clone()),
                Some(_) => None,
                None => {
                    self.profiles.insert(path.clone(), Read::Soon);
                    look.read.push(path.clone());
                    None
                }
            });
            let gains = if kelvin == DAYLIGHT { [1.; 3] } else { light::gains(kelvin) };
            let colour = Colour { gains, profile };
            if screen.colour.as_deref() != Some(&colour) {
                let colour = Arc::new(colour);
                screen.colour = Some(colour.clone());
                look.changed.push((said.id, colour));
            }
        }
        look
    }
}

fn wait(again: TimeDelta) -> Duration {
    again.to_std().unwrap_or_default().max(STEP)
}

impl State {
    /// The displays, the settings, the time or what the shell knows is different.
    pub(crate) fn look_at_colours(&mut self) {
        let said_of = self.said_of_displays();
        let said = |id: OutputId| said_of.iter().find(|(of, _)| *of == id).map(|(_, said)| *said);
        let offered = |id: OutputId| self.colours.offered.get(&id).map(PathBuf::as_path);
        let displays = self.outputs.ids().into_iter().map(|id| Said {
            id,
            is_builtin: self.outputs.info(id).is_some_and(|info| info.builtin),
            white: said(id).and_then(|said| said.white_point),
            profile: profile_of(said(id).and_then(|said| said.profile.as_deref()), offered(id)),
        });
        let displays = displays.collect::<Vec<_>>();
        let (now, wall, settings, before) = (self.now(), self.wall(), self.settings.clone(), self.colours.told);
        let look = self.colours.look(now, wall, &settings.night_light, &displays, settings.motion.reduced);
        for (id, colour) in look.changed {
            self.backend.set_colour(id, &colour);
        }
        for path in look.read {
            let file = path.clone();
            self.work(move || Profile::read(&file), move |state, read| state.profile_read(&path, read));
        }
        if let Some(timer) = self.colours.timer.take() {
            self.cancel(timer);
        }
        self.colours.timer = look.again.map(|wait| {
            self.after(wait, |state| {
                state.colours.timer = None;
                state.look_at_colours();
            })
        });
        if self.colours.told != before {
            self.shell_desktops().for_each(|to| self.send_night_light(to));
        }
    }

    fn profile_read(&mut self, path: &Path, read: Result<Profile, icc::NoProfile>) {
        let Some(kept) = self.colours.profiles.get_mut(path) else { return };
        *kept = match read {
            Ok(profile) => Read::There(Arc::new(profile)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "a colour profile cannot be used");
                Read::Not
            }
        };
        self.look_at_colours();
    }

    /// Whether the light is warm, for a shell that has just come or because it is different.
    pub(crate) fn send_night_light(&self, to: &DwergDesktopV1) {
        if to.version() >= 11
            && let Some(told) = self.colours.told
        {
            to.night_light(told);
        }
    }

    /// The machine is there.
    pub(crate) fn set_place(&mut self, latitude: f64, longitude: f64) {
        self.colours.place = Place::new(latitude, longitude);
        self.look_at_colours();
    }

    /// Leaves out the night that is on or the next one, or takes that back.
    pub(crate) fn skip_night(&mut self, skip: bool) {
        let wall = self.wall();
        let end = || night::tomorrow(&self.settings.night_light, self.colours.place, wall);
        self.colours.off_until = if skip { end() } else { None };
        self.look_at_colours();
    }

    /// The light in the room has this temperature, or nobody knows it.
    pub(crate) fn set_room_light(&mut self, kelvin: Option<u32>) {
        self.colours.room = kelvin.map(f64::from);
        self.look_at_colours();
    }

    /// The machine has this profile for a display, for as long as the user has said no other.
    pub(crate) fn offer_profile(&mut self, output: OutputId, path: Option<PathBuf>) {
        match path {
            Some(path) => drop(self.colours.offered.insert(output, path)),
            None => drop(self.colours.offered.remove(&output)),
        }
        self.look_at_colours();
    }
}

/// The user's own, where an empty one is none at all, or what the machine has.
fn profile_of(said: Option<&Path>, offered: Option<&Path>) -> Option<PathBuf> {
    said.or(offered).filter(|path| path.is_absolute()).map(Path::to_owned)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_anim::{Clock as _, VirtualClock};

    use super::*;

    const ALL: Able = Able { degamma: 4096, matrix: true, gamma: 4096 };
    const MATRIX: Able = Able { degamma: 0, matrix: true, gamma: 0 };
    const LEGACY: Able = Able { degamma: 0, matrix: false, gamma: 256 };

    fn display(id: u32) -> Said {
        Said { id: OutputId::new(id).unwrap(), is_builtin: id == 1, white: None, profile: None }
    }

    fn night(when: &str) -> NightLight {
        NightLight { when: Either::That(Times::try_from(when.to_owned()).unwrap()), temperature: 2700 }
    }

    /// The colours of a desk whose clock is moved by hand.
    struct Desk {
        clock: VirtualClock,
        start: DateTime<FixedOffset>,
        colours: Colours,
        shown: BTreeMap<OutputId, Arc<Colour>>,
    }

    impl Desk {
        fn at(start: &str) -> Self {
            let start = DateTime::parse_from_rfc3339(start).unwrap();
            Self { clock: VirtualClock::default(), start, colours: Colours::default(), shown: BTreeMap::new() }
        }

        fn wall(&self) -> DateTime<FixedOffset> {
            self.start + TimeDelta::from_std(self.clock.now().since_start()).unwrap()
        }

        fn look(&mut self, night: &NightLight, displays: &[Said]) -> Option<Duration> {
            let look = self.colours.look(self.clock.now(), self.wall(), night, displays, false);
            self.shown.extend(look.changed);
            look.again
        }

        /// Looks whenever it was told to for this long. Says how often.
        fn run(&mut self, night: &NightLight, displays: &[Said], long: Duration) -> usize {
            let end = self.clock.now() + long;
            for looks in 1.. {
                let Some(again) = self.look(night, displays) else { return looks };
                if self.clock.now() + again > end {
                    self.clock.advance_to(end);
                    return looks;
                }
                self.clock.advance_to(self.clock.now() + again);
            }
            unreachable!()
        }

        fn blue(&self, id: u32) -> f64 {
            self.shown.get(&OutputId::new(id).unwrap()).map_or(1., |colour| colour.gains[2])
        }
    }

    #[test]
    fn a_night_goes_over_the_displays_and_leaves_them_as_they_were() {
        let (mut desk, displays) = (Desk::at("2026-12-29T19:00:00+00:00"), [display(1), display(2)]);
        let night = night("20:00-06:00");
        desk.run(&night, &displays, Duration::from_secs(3600));
        assert_eq!([desk.blue(1), desk.blue(2)], [1.; 2]);
        assert_eq!(desk.colours.told, Some(Told::Day));
        desk.run(&night, &displays, Duration::from_secs(900));
        assert!(desk.blue(1) < 0.75 && desk.blue(1) > 0.5, "{}", desk.blue(1));
        desk.run(&night, &displays, Duration::from_secs(3600));
        assert_eq!([desk.blue(1), desk.blue(2)], [light::gains(2700.)[2]; 2]);
        assert_eq!(desk.colours.told, Some(Told::Night));
        let looks = desk.run(&night, &displays, Duration::from_secs(9 * 3600));
        assert!(looks < 200, "{looks}");
        assert_eq!(desk.shown[&displays[0].id].gains, [1.; 3]);
    }

    #[test]
    fn what_is_switched_on_at_night_comes_smoothly_and_can_be_put_off_until_tomorrow() {
        let (mut desk, displays) = (Desk::at("2026-12-29T23:00:00+00:00"), [display(1)]);
        let (off, night) = (NightLight::default(), night("20:00-06:00"));
        assert_eq!(desk.look(&off, &displays), None, "no timer runs without it");
        let mut last = desk.blue(1);
        for _ in 0..25 {
            assert_eq!(desk.look(&night, &displays), Some(STEP));
            assert!(desk.blue(1) <= last && last - desk.blue(1) < 0.07, "from {last} to {}", desk.blue(1));
            last = desk.blue(1);
            desk.clock.advance_to(desk.clock.now() + STEP);
        }
        assert!(desk.look(&night, &displays).unwrap() > STEP);
        assert_eq!(desk.blue(1), light::gains(2700.)[2]);

        desk.colours.off_until = night::tomorrow(&night, None, desk.wall());
        desk.run(&night, &displays, Duration::from_secs(2));
        assert_eq!((desk.blue(1), desk.colours.told), (1., Some(Told::Skipped)));
        desk.run(&night, &displays, Duration::from_secs(8 * 3600));
        assert_eq!((desk.blue(1), desk.colours.told), (1., Some(Told::Day)));
        desk.run(&night, &displays, Duration::from_secs(16 * 3600));
        assert_eq!(desk.colours.told, Some(Told::Night), "the next one is not left out");

        desk.colours.off_until = night::tomorrow(&night, None, desk.wall());
        desk.look(&NightLight { when: Either::This(Night::Sun), ..night }, &displays);
        assert_eq!(desk.colours.told, Some(Told::Nowhere), "another choice is not put off");
    }

    #[test]
    fn a_change_on_its_way_turns_round_where_it_is() {
        let (now, half) = (Time::default(), Duration::from_millis(500));
        let mut screen = Screen::new(6500.);
        screen.go(2700., now, false);
        let (middle, _) = screen.go(2700., now + half, false);
        let (back, _) = screen.go(6500., now + half, false);
        assert_eq!(middle, back);
        assert_eq!(screen.go(6500., now + half + FADE, false), (6500., true));
        assert_eq!(screen.go(2700., now + half + FADE, true), (2700., true), "or at once without motion");
    }

    #[test]
    fn white_is_the_users_or_follows_the_room_and_night_is_warmer_than_both() {
        let mut desk = Desk::at("2026-12-29T12:00:00+00:00");
        let displays = [display(1), display(2), Said { white: Some(5000), ..display(3) }];
        desk.colours.room = Some(3500.);
        desk.look(&NightLight::default(), &displays);
        assert_eq!(desk.blue(1), light::gains(light::between(6500., 3500., 0.5))[2]);
        assert_eq!(desk.blue(2), 1., "only the laptop's own is where the sensor is");
        assert_eq!(desk.blue(3), light::gains(5000.)[2]);
        desk.run(&night("08:00-20:00"), &displays, Duration::from_secs(5));
        assert_eq!([1, 2, 3].map(|id| desk.blue(id)), [light::gains(2700.)[2]; 3]);
        let cold = NightLight { temperature: 4700, ..night("08:00-20:00") };
        let warm = [Said { white: Some(3200), ..display(1) }];
        desk.run(&cold, &warm, Duration::from_secs(5));
        assert_eq!(desk.blue(1), light::gains(3200.)[2], "a night never makes it colder");
    }

    #[test]
    fn a_profile_is_read_once_and_used_until_nobody_wants_it() {
        let mut desk = Desk::at("2026-12-29T12:00:00+00:00");
        let path = PathBuf::from("/profiles/a.icc");
        let displays = [1, 2].map(|id| Said { profile: Some(path.clone()), ..display(id) });
        let off = NightLight::default();
        let look = |desk: &mut Desk, displays: &[Said]| {
            desk.colours.look(desk.clock.now(), desk.wall(), &off, displays, false)
        };
        assert_eq!(look(&mut desk, &displays).read, std::slice::from_ref(&path));
        assert!(look(&mut desk, &displays).read.is_empty());
        let profile = Arc::new(Profile::parse(&icc::tests::of_display([1.8; 3])).unwrap());
        desk.colours.profiles.insert(path.clone(), Read::There(profile.clone()));
        let changed = look(&mut desk, &displays).changed;
        assert!(changed.len() == 2 && changed.iter().all(|(_, colour)| colour.profile == Some(profile.clone())));
        let changed = look(&mut desk, &[display(1), display(2)]).changed;
        assert!(changed.len() == 2 && changed.iter().all(|(_, colour)| colour.is_plain()));
        assert_eq!(look(&mut desk, &displays).read, [path], "a file that was chosen again may be another one");
    }

    #[test]
    fn the_users_own_profile_is_before_the_machines_and_an_empty_one_is_none() {
        let (own, machines) = (Path::new("/own.icc"), Path::new("/machine.icc"));
        assert_eq!(profile_of(Some(own), Some(machines)).as_deref(), Some(own));
        assert_eq!(profile_of(None, Some(machines)).as_deref(), Some(machines));
        assert_eq!(profile_of(Some(Path::new("")), Some(machines)), None);
        assert_eq!(profile_of(None, None), None);
    }

    #[test]
    fn warm_light_is_a_matrix_or_a_table_with_the_same_values() {
        for kelvin in [2700., 4000., 5000.] {
            let colour = Colour { gains: light::gains(kelvin), profile: None };
            for able in [ALL, MATRIX] {
                let pipeline = colour.pipeline(able);
                assert_eq!((&pipeline.degamma, &pipeline.gamma), (&None, &None));
                assert_eq!(pipeline.matrix, Some(diagonal(light::gains(kelvin))));
            }
            let table = colour.pipeline(LEGACY).gamma.unwrap();
            assert_eq!(table.len(), 256);
            assert_eq!(table[255], colour.gains.map(|gain| (gain * 65_535.).round() as u16));
            assert_eq!(table[0], [0; 3]);
        }
        assert_eq!(Colour::default().pipeline(ALL), Pipeline::default());
        let warm = Colour { gains: light::gains(2700.), profile: None };
        assert_eq!(warm.pipeline(Able::default()), Pipeline::default(), "some hardware can do nothing");
    }

    #[test]
    fn a_profile_makes_the_colours_of_the_picture_on_the_display_it_is_of() {
        let gammas = [1.8, 2.2, 2.4];
        let profile = Arc::new(Profile::parse(&icc::tests::of_display(gammas)).unwrap());
        let colour = Colour { gains: [1.; 3], profile: Some(profile.clone()) };
        let shown = |pipeline: &Pipeline, value: [f64; 3]| -> [f64; 3] {
            let through = |table: &Option<Table>, value: [f64; 3]| match table {
                Some(table) => std::array::from_fn(|channel| {
                    f64::from(
                        table[(value[channel].clamp(0., 1.) * (table.len() - 1) as f64).round() as usize][channel],
                    ) / 65_535.
                }),
                None => value,
            };
            let value = through(&pipeline.degamma, value);
            let value =
                pipeline.matrix.map_or(value, |rows| rows.map(|row| (0..3).map(|at| row[at] * value[at]).sum()));
            through(&pipeline.gamma, value)
        };
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);

        let whole = colour.pipeline(ALL);
        assert!(near(shown(&whole, [1.; 3]), [1.; 3]));
        // The red of sRGB in the light of Display P3, and then what this display wants for that.
        let red = [0.8225_f64, 0.0332, 0.0171];
        let red = std::array::from_fn(|channel| red[channel].powf(1. / f64::from(gammas[channel])));
        assert!(near(shown(&whole, [1., 0., 0.]), red), "{:?}", shown(&whole, [1., 0., 0.]));
        let grey = |value: f64| gammas.map(|gamma| icc::light(value).powf(1. / f64::from(gamma)));
        for able in [ALL, LEGACY] {
            let got = shown(&colour.pipeline(able), [0.5; 3]);
            assert!(near(got, grey(0.5)), "{able:?}: {got:?} and not {:?}", grey(0.5));
        }
        assert_eq!(colour.pipeline(MATRIX), Pipeline::default(), "its curves need a table");

        let warm = Colour { gains: light::gains(2700.), profile: Some(profile) };
        let white = [0, 1, 2].map(|at| icc::light(warm.gains[at]).powf(1. / f64::from(gammas[at])));
        let got = shown(&warm.pipeline(LEGACY), [1.; 3]);
        assert!(near(got, white), "{got:?} and not {white:?}");
        let white = [0, 1, 2].map(|at| light::linear(warm.gains)[at].powf(1. / f64::from(gammas[at])));
        let got = shown(&warm.pipeline(ALL), [1.; 3]);
        assert!(near(got, white), "{got:?} and not {white:?}");
    }
}

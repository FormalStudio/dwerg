//! How bright the built-in display and the keys are in the light of the room, which iio-sensor-proxy measures.

use std::time::Duration;

use futures_lite::{StreamExt, future};
use zbus::{
    Connection, Proxy,
    fdo::PropertiesProxy,
    proxy::CacheProperties,
    zvariant::{ObjectPath, OwnedValue},
};

use crate::bus;

/// The light in a room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// How much there is.
    pub lux: f64,
    /// Its colour in kelvin, where the sensor sees that.
    pub kelvin: Option<f64>,
}

/// How bright a display is for people at some points, as measured on GNOME. Between them it goes by the logarithm of the
/// light, as eyes do.
const CURVE: [(f64, f64); 5] = [(0., 0.27), (10., 0.41), (100., 0.65), (500., 0.84), (2000., 1.)];

/// The place of a brightness slider that suits this much light, from 0 to 1.
pub fn curve(lux: f64) -> f64 {
    let lux = lux.clamp(0., CURVE[CURVE.len() - 1].0);
    let scale = |lux: f64| lux.ln_1p();
    let step = CURVE.windows(2).find(|step| lux <= step[1].0).unwrap_or(&CURVE[CURVE.len() - 2..]);
    let (from, to) = (step[0], step[1]);
    from.1 + (to.1 - from.1) * (scale(lux) - scale(from.0)) / (scale(to.0) - scale(from.0))
}

/// A difference of this much is not worth a change.
const SAME: f64 = 0.04;

/// How long it has to be brighter before the display is, and how much longer it has to be darker: a hand goes over the sensor,
/// and nobody can read a display in the sun that is still dark.
const BRIGHTER: Duration = Duration::from_secs(1);
const DARKER: Duration = Duration::from_secs(4);

/// How long the display takes for it, and how often it changes in that time.
const FADE: Duration = Duration::from_millis(1500);
const STEP: Duration = Duration::from_millis(50);

/// No light makes the display darker than this by itself.
const LEAST: f64 = 0.02;

/// With less light than the first of these the keys are lit, and with more than the second they are not.
const DARK: (f64, f64) = (10., 30.);

/// What a look at the light comes to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// How bright the display is to be now, or nothing where it stays.
    pub display: Option<f64>,
    /// When to look again, if the light stays as it is.
    pub again: Option<Duration>,
}

/// Follows the light with a display that the user can set as well. It has no clock of its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ambient {
    lux: Option<f64>,
    /// What the display follows, on the curve.
    base: Option<f64>,
    /// How much brighter the user wants it than that.
    offset: f64,
    /// Since when it is brighter or darker than that.
    differs: Option<(bool, Duration)>,
    fade: Option<(f64, Duration)>,
    is_dark: Option<bool>,
}

impl Ambient {
    /// The sensor says so. Gives whether the keys are to be lit, when that is something else than before.
    pub fn hear(&mut self, lux: f64) -> Option<bool> {
        let lux = if lux.is_finite() { lux.max(0.) } else { return None };
        self.lux = Some(lux);
        let is_dark = match self.is_dark {
            Some(true) => lux <= DARK.1,
            _ => lux < DARK.0,
        };
        (self.is_dark.replace(is_dark) != Some(is_dark)).then_some(is_dark)
    }

    /// The user has made it this bright, which counts as the distance from what suits the light.
    pub fn set_by_user(&mut self, share: f64) {
        self.fade = None;
        if let Some(base) = self.base {
            self.offset = share - base;
        }
    }

    fn target(&self) -> Option<f64> {
        Some((self.base? + self.offset).clamp(LEAST, 1.))
    }

    /// What to do now, for a display that is this bright.
    pub fn look(&mut self, shows: f64, now: Duration) -> Look {
        let Some(suits) = self.lux.map(curve) else { return Look::default() };
        // The first light counts at once.
        let mut begins = self.base.is_none();
        let base = *self.base.get_or_insert(suits);
        let mut waits = None;
        if (suits - base).abs() < SAME {
            self.differs = None;
        } else {
            let is_brighter = suits > base;
            let since = match self.differs {
                Some((same, since)) if same == is_brighter => since,
                _ => now,
            };
            self.differs = Some((is_brighter, since));
            let over = since + if is_brighter { BRIGHTER } else { DARKER };
            if now >= over {
                (self.base, self.differs, begins) = (Some(suits), None, true);
            } else {
                waits = Some(over - now);
            }
        }
        if begins {
            self.fade = Some((shows, now));
        }
        let (Some((from, start)), Some(to)) = (self.fade, self.target()) else {
            return Look { display: None, again: waits };
        };
        let share = (now.saturating_sub(start).as_secs_f64() / FADE.as_secs_f64()).min(1.);
        if share == 1. {
            self.fade = None;
            return Look { display: Some(to), again: waits };
        }
        Look { display: Some(from + (to - from) * share), again: Some(waits.map_or(STEP, |wait| wait.min(STEP))) }
    }
}

const SENSOR: &str = "net.hadess.SensorProxy";
const PATH: &str = "/net/hadess/SensorProxy";

fn number(value: Option<&OwnedValue>) -> Option<f64> {
    f64::try_from(value?).ok()
}

/// Tells of the light in the room now and each time that it changes, or that nobody knows it, for as long as this is polled.
/// The sensor is off again after that.
pub async fn follow(bus: &Connection, mut hear: impl FnMut(Option<Room>)) -> zbus::Result<()> {
    bus::start(bus, SENSOR).await;
    let sensor = zbus::proxy::Builder::<Proxy<'static>>::new(bus).destination(SENSOR)?.path(PATH)?.interface(SENSOR)?;
    let sensor = sensor.cache_properties(CacheProperties::No).build().await?;
    let mut comes = sensor.receive_owner_changed().await?;
    let props = PropertiesProxy::builder(bus).destination(SENSOR)?.path(ObjectPath::try_from(PATH)?)?.build().await?;
    let mut changes = props.receive_properties_changed().await?;
    let claims = async || -> zbus::Result<Option<Claim>> {
        // Another unit than lux is in parts of what that sensor can see at most, which says nothing about the room.
        let is_there = sensor.get_property::<bool>("HasAmbientLight").await?
            && sensor.get_property::<String>("LightLevelUnit").await? == "lux";
        if !is_there {
            return Ok(None);
        }
        sensor.call::<_, _, ()>("ClaimLight", &()).await?;
        Ok(Some(Claim(Some(sensor.clone()))))
    };
    let look = async || {
        let all = props.get_all(SENSOR.try_into()?).await?;
        let lux = number(all.get("LightLevel"));
        // It is 0 for as long as nothing was measured.
        let kelvin = number(all.get("ColorTemperature")).filter(|kelvin| *kelvin > 0.);
        zbus::Result::Ok(lux.map(|lux| Room { lux, kelvin }))
    };
    let mut told = None;
    let mut claim = claims().await.unwrap_or_default();
    loop {
        let now = if claim.is_some() { look().await.unwrap_or_default() } else { None };
        if told != Some(now) {
            told = Some(now);
            hear(now);
        }
        let changed = async { changes.next().await.map(|_| false) };
        let came = async { comes.next().await.map(|owner| owner.is_some()) };
        let next = future::or(async { changed.await.map(|_| None) }, async { came.await.map(Some) }).await;
        match next {
            Some(None) => {}
            // The new one knows of no claim of the old one's.
            Some(Some(is_there)) => {
                if let Some(old) = &mut claim {
                    old.0 = None;
                }
                claim = if is_there { claims().await.unwrap_or_default() } else { None };
            }
            None => return Ok(()),
        }
    }
}

/// That we want to hear of the light, which the sensor uses power for. Without a sensor there is nobody to tell of the end.
struct Claim(Option<Proxy<'static>>);

impl Drop for Claim {
    fn drop(&mut self) {
        let Some(sensor) = self.0.take() else { return };
        blocking::unblock(move || drop(async_io::block_on(sensor.call::<_, _, ()>("ReleaseLight", &())))).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A display in a room whose clock is moved by hand.
    struct Desk {
        ambient: Ambient,
        now: Duration,
        shows: f64,
        looks: usize,
    }

    impl Desk {
        fn new(shows: f64) -> Self {
            Self { ambient: Ambient::default(), now: Duration::ZERO, shows, looks: 0 }
        }

        /// Looks whenever it was told to for this long.
        fn run(&mut self, long: Duration) {
            let end = self.now + long;
            loop {
                let look = self.ambient.look(self.shows, self.now);
                self.looks += 1;
                if let Some(display) = look.display {
                    assert!((display - self.shows).abs() < 0.05 || look.again.is_none(), "it jumps to {display}");
                    self.shows = display;
                }
                match look.again.filter(|again| self.now + *again <= end) {
                    Some(again) => self.now += again,
                    None => break,
                }
            }
            self.now = end;
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_curve_goes_through_what_was_measured_and_never_falls() {
        for (lux, share) in CURVE {
            assert!(near(curve(lux), share), "{lux}: {}", curve(lux));
        }
        assert!(near(curve(100_000.), 1.) && near(curve(-5.), 0.27));
        assert!((curve(31.) - 0.53).abs() < 0.01, "the middle of 10 and 100 by the eye: {}", curve(31.));
        let all: Vec<_> = (0..3000).map(|lux| curve(lux.into())).collect();
        assert!(all.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn a_display_follows_the_light_smoothly_and_not_every_shadow() {
        let mut desk = Desk::new(0.5);
        desk.run(Duration::from_secs(5));
        assert_eq!((desk.shows, desk.looks), (0.5, 1), "nothing was measured");
        desk.ambient.hear(100.);
        desk.run(Duration::from_secs(2));
        assert!(near(desk.shows, 0.65), "{}", desk.shows);
        desk.ambient.hear(5.);
        desk.run(Duration::from_secs(3));
        desk.ambient.hear(100.);
        desk.run(Duration::from_secs(10));
        assert!(near(desk.shows, 0.65), "that was a hand");
        desk.ambient.hear(10.);
        desk.run(Duration::from_secs(10));
        assert!(near(desk.shows, 0.41), "{}", desk.shows);
        desk.ambient.hear(2000.);
        desk.run(BRIGHTER + FADE);
        assert!(near(desk.shows, 1.), "and brighter it is soon");
        let looks = desk.looks;
        desk.ambient.hear(1900.);
        desk.run(Duration::from_secs(3600));
        assert_eq!(desk.looks, looks + 1, "nothing wakes up while the light stays");
    }

    #[test]
    fn what_the_user_sets_is_kept_as_a_distance() {
        let mut desk = Desk::new(0.65);
        desk.ambient.hear(100.);
        desk.run(Duration::from_secs(2));
        desk.ambient.set_by_user(0.75);
        desk.shows = 0.75;
        desk.run(Duration::from_secs(60));
        assert_eq!(desk.shows, 0.75, "it is not taken back");
        desk.ambient.hear(10.);
        desk.run(Duration::from_secs(10));
        assert!(near(desk.shows, 0.51), "{}", desk.shows);
        desk.ambient.set_by_user(0.);
        desk.shows = 0.;
        desk.ambient.hear(0.);
        desk.run(Duration::from_secs(10));
        assert!(near(desk.shows, LEAST), "never dark by itself: {}", desk.shows);
    }

    #[test]
    fn a_hand_on_the_slider_ends_what_was_on_its_way() {
        let mut desk = Desk::new(0.3);
        desk.ambient.hear(2000.);
        desk.run(Duration::from_millis(500));
        assert!(desk.shows > 0.3 && desk.shows < 1.);
        desk.ambient.set_by_user(0.4);
        desk.shows = 0.4;
        desk.run(Duration::from_secs(10));
        assert_eq!(desk.shows, 0.4);
    }

    #[test]
    fn the_keys_are_lit_in_the_dark_and_do_not_flicker_at_dusk() {
        let mut ambient = Ambient::default();
        let told: Vec<_> = [100., 20., 9., 12., 29., 8., 31., 12., f64::NAN, 3.].map(|lux| ambient.hear(lux)).into();
        let expected = [Some(false), None, Some(true), None, None, None, Some(false), None, None, Some(true)];
        assert_eq!(told, expected);
    }
}

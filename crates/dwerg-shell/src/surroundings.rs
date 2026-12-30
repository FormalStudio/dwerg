//! What the machine is in: its place, the light of the room and what its battery has left, with everything that follows
//! those by itself. The compositor has no bus, so it is told from here.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use dwerg_services::{
    brightness::ambient::{self, Ambient, Room},
    bus,
    colord::{self, Display},
    location::{self, Place},
    power::{self, Saver},
};
use dwerg_settings::{Either, Night, Settings};
use dwerg_ui::gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Task, WeakEntity};

use crate::{
    light::{ByHand, Light},
    machine::Machine,
    model::Desktop,
    panel::Shown,
};

/// How long after somebody was not there they are asked again.
const AGAIN: Duration = Duration::from_secs(300);

/// A sensor's colour goes up and down by less than this in the same light.
const SAME: u32 = 150;

/// What the settings and the displays ask for.
#[derive(Clone, Debug, Default, PartialEq)]
struct Wants {
    /// The night goes by the sun.
    sun: bool,
    /// The time zone goes by the place.
    zone: bool,
    /// There is a display with the machine, which is as bright as the user wants it, or the room.
    display: Option<bool>,
    keys: bool,
    displays: Vec<(u32, Display)>,
}

impl Wants {
    fn of(settings: &Settings, desktop: &Desktop) -> Self {
        Self {
            sun: settings.night_light.when == Either::This(Night::Sun),
            zone: settings.clock.automatic_zone,
            display: (desktop.outputs.values().any(|output| output.built_in))
                .then_some(settings.power.automatic_brightness),
            keys: settings.power.automatic_keyboard_light,
            displays: desktop.monitors.iter().map(|(output, display)| (*output, display.clone())).collect(),
        }
    }
}

/// Who follows it all.
pub struct Surroundings {
    settings: Settings,
    desktop: Entity<Desktop>,
    light: Entity<Light>,
    machine: Entity<Machine>,
    wants: Wants,
    ambient: Ambient,
    /// Whether the keys are to be lit, until there are any: who knows of them can come after the first light.
    lit: Option<bool>,
    began: Instant,
    /// The colour that the compositor was told of.
    kelvin: u32,
    saver: Saver,
    place: Option<Task<()>>,
    zone: Option<Task<()>>,
    room: Option<Task<()>>,
    /// The next step of the display's brightness.
    step: Option<Task<()>>,
    profiles: Option<Task<()>>,
    _saves: Task<()>,
}

struct There(Entity<Surroundings>);

impl Global for There {}

/// Follows it for as long as the shell runs.
pub fn start(settings: &Settings, shown: &Shown, cx: &mut App) {
    let (saver, allowed) = Saver::new();
    saver.allow(settings.power.saver_on_low_battery);
    let there = cx.new(|cx| Surroundings::new(settings.clone(), shown, saver, cx));
    there.update(cx, |this, cx| {
        this._saves = cx.background_spawn(async move {
            let ended = async { power::save_when_low(&bus::system().await?, allowed).await };
            if let Err(error) = ended.await {
                tracing::debug!("nothing saves power when the battery is low: {}", bus::name_of(&error));
            }
        });
    });
    cx.set_global(There(there));
}

/// The settings are these now.
pub(crate) fn set(settings: &Settings, cx: &mut App) {
    if let Some(There(there)) = cx.try_global::<There>() {
        let there = there.clone();
        there.update(cx, |this, cx| {
            if this.settings.power.saver_on_low_battery != settings.power.saver_on_low_battery {
                this.saver.allow(settings.power.saver_on_low_battery);
            }
            this.settings = settings.clone();
            this.settle(cx);
        });
    }
}

impl Surroundings {
    fn new(settings: Settings, shown: &Shown, saver: Saver, cx: &mut Context<Self>) -> Self {
        cx.observe(&shown.desktop, |this, _, cx| this.settle(cx)).detach();
        cx.observe(&shown.machine, |this, _, cx| this.light_keys(cx)).detach();
        cx.subscribe(&shown.light, |this, _, ByHand(share), cx| {
            this.ambient.set_by_user(*share);
            this.look(cx);
        })
        .detach();
        Self {
            settings,
            desktop: shown.desktop.clone(),
            light: shown.light.clone(),
            machine: shown.machine.clone(),
            wants: Wants::default(),
            ambient: Ambient::default(),
            lit: None,
            began: cx.background_executor().now(),
            kelvin: 0,
            saver,
            place: None,
            zone: None,
            room: None,
            step: None,
            profiles: None,
            _saves: Task::ready(()),
        }
    }

    /// Begins and ends what is different now. What is told to a compositor that is not there yet is lost.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.read(cx);
        if !desktop.is_followed() {
            return;
        }
        let wants = Wants::of(&self.settings, desktop);
        let before = std::mem::replace(&mut self.wants, wants);
        let wants = &self.wants;
        if (before.sun, before.zone) != (wants.sun, wants.zone) {
            let zone = wants.zone;
            self.place =
                (wants.sun || wants.zone).then(|| cx.spawn(async move |this, cx| follow_place(this, zone, cx).await));
            // A lookup that is still on its way would undo what the user chooses next.
            if !zone {
                self.zone = None;
            }
        }
        if (before.display, before.keys) != (wants.display, wants.keys) {
            let follows = wants.display.is_some() || wants.keys;
            (self.ambient, self.step, self.lit) = (Ambient::default(), None, None);
            self.room = follows.then(|| cx.spawn(async |this, cx| follow_room(this, cx).await));
        }
        if before.displays != self.wants.displays {
            let displays = self.wants.displays.clone();
            self.profiles = (!displays.is_empty())
                .then(|| cx.spawn(async move |this, cx| follow_profiles(this, displays, cx).await));
        }
    }

    fn is_at(&self, place: Place, cx: &App) {
        self.desktop.read(cx).set_place(place.latitude, place.longitude);
    }

    fn hear(&mut self, room: Option<Room>, cx: &mut Context<Self>) {
        let kelvin = room.and_then(|room| room.kelvin).map_or(0, |kelvin| (kelvin / 100.).round() as u32 * 100);
        if (kelvin == 0) != (self.kelvin == 0) || kelvin.abs_diff(self.kelvin) >= SAME {
            self.kelvin = kelvin;
            self.desktop.read(cx).set_room_light(kelvin);
        }
        let Some(room) = room else { return };
        let lit = self.ambient.hear(room.lux).filter(|_| self.wants.keys);
        if lit.is_some() {
            self.lit = lit;
            self.light_keys(cx);
        }
        self.look(cx);
    }

    fn light_keys(&mut self, cx: &mut Context<Self>) {
        let Some(keys) = self.machine.read(cx).known().keys else { return };
        if self.lit.take().is_some_and(|lit| (keys.now > 0) != lit) {
            self.machine.update(cx, |machine, cx| machine.step_keys(None, cx));
        }
    }

    /// Makes the display as bright as the room asks for now, and looks again when that can be something else.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.step = None;
        // In the sun it is as bright as it gets, until the user has it end.
        if self.wants.display != Some(true) || self.light.read(cx).extra() == Some(true) {
            return;
        }
        let shows = self.light.update(cx, |light, cx| {
            if light.level().is_none() {
                light.look(cx);
            }
            light.level()
        });
        let Some(shows) = shows else { return };
        let now = cx.background_executor().now().saturating_duration_since(self.began);
        let look = self.ambient.look(shows, now);
        if let Some(share) = look.display {
            self.light.update(cx, |light, cx| light.follow_room(share, cx));
        }
        self.step = look.again.map(|again| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(again).await;
                this.update(cx, |this, cx| this.look(cx)).ok();
            })
        });
    }
}

type This = WeakEntity<Surroundings>;

/// Only the list of all zones is read on the threads of the shell's own work: what runs there can go on for a moment after
/// it is dropped, and set a zone by then.
async fn know_zone(this: This, place: Place, cx: &mut AsyncApp) {
    let Some(name) = cx.background_spawn(async move { location::zone_at(place) }).await else { return };
    if !this.read_with(cx, |this, _| this.settings.clock.automatic_zone).unwrap_or_default() {
        return;
    }
    let set = async { location::set_zone(&bus::system().await?, &name).await };
    if let Err(error) = set.await {
        tracing::warn!("the time zone stays as it is: {}", bus::name_of(&error));
    }
}

async fn follow_place(this: This, zone: bool, cx: &mut AsyncApp) {
    // Until somebody knows better.
    let about =
        cx.background_spawn(async { location::place_of_zone(Path::new(location::ZONE), Path::new(location::ZONES)) });
    if let Some(place) = about.await {
        this.update(cx, |this, cx| this.is_at(place, cx)).ok();
    }
    loop {
        let hear = |place| {
            this.update(cx, |this, cx| {
                this.is_at(place, cx);
                this.zone = zone.then(|| cx.spawn(async move |this, cx| know_zone(this, place, cx).await));
            })
            .ok();
        };
        let ended = async { location::follow(&bus::system().await?, hear).await };
        if let Err(error) = ended.await {
            tracing::debug!("nobody says where the machine is: {}", bus::name_of(&error));
        }
        cx.background_executor().timer(AGAIN).await;
    }
}

async fn follow_room(this: This, cx: &mut AsyncApp) {
    let hear = |room| drop(this.update(cx, |this, cx| this.hear(room, cx)));
    let ended = async { ambient::follow(&bus::system().await?, hear).await };
    if let Err(error) = ended.await {
        tracing::debug!("nobody says how light the room is: {}", bus::name_of(&error));
    }
}

async fn follow_profiles(this: This, displays: Vec<(u32, Display)>, cx: &mut AsyncApp) {
    let (outputs, displays): (Vec<_>, Vec<_>) = displays.into_iter().unzip();
    let hear = |index: usize, profile: Option<PathBuf>| {
        this.update(cx, |this, cx| {
            this.desktop.read(cx).offer_colour_profile(outputs[index], profile.as_deref());
        })
        .ok();
    };
    let ended = async { colord::follow(&bus::system().await?, &displays, hear).await };
    if let Err(error) = ended.await {
        tracing::debug!("nobody has colour profiles: {}", bus::name_of(&error));
    }
}

//! What the shell has done for the machine while nobody looks: the battery stays as full as the settings say, and the user
//! hears of what is printed. Whoever keeps house hears which apps play.

use dwerg_services::{
    bus,
    power_care::{Keeper, PowerCare, Sleep, Wants},
    printers::{self, Cups},
    sounding::{self, Sounding},
};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, Entity, Global, Subscription, Task};

use crate::sound::Sound;

struct Upkeep {
    wants: Wants,
    keeper: Keeper,
    sleep: Sleep,
    _keeps: [Task<()>; 3],
    _hears: Subscription,
}

impl Global for Upkeep {}

/// Does it for as long as the shell runs.
pub fn start(settings: &Settings, sound: &Entity<Sound>, cx: &mut App) {
    let (keeper, hears) = Keeper::new();
    let wants = Wants::of(settings);
    keeper.set(wants);
    let power = cx.background_spawn(async move {
        match PowerCare::of_machine().await {
            Ok(care) => care.keep(hears).await,
            Err(error) => tracing::debug!("nobody cares for the battery: {}", bus::name_of(&error)),
        }
    });
    let prints = cx.background_spawn(async {
        if let Err(error) = printers::tell(&Cups::default()).await {
            tracing::debug!("nothing is told of what is printed: {error}");
        }
    });
    let (sounding, heard) = Sounding::new();
    let sounds = cx.background_spawn(sounding::tell(heard));
    let mut before = None;
    let hears = cx.observe(sound, move |sound, cx| {
        let from = Some(sound.read(cx).known().at_work());
        if from != before {
            from.iter().for_each(|from| sounding.set(from.clone()));
            before = from;
        }
    });
    cx.set_global(Upkeep {
        wants,
        keeper,
        sleep: Sleep::usual(settings),
        _keeps: [power, prints, sounds],
        _hears: hears,
    });
}

/// The settings are these now.
pub(crate) fn set(settings: &Settings, cx: &mut App) {
    if !cx.has_global::<Upkeep>() {
        return;
    }
    let upkeep = cx.global_mut::<Upkeep>();
    upkeep.sleep = Sleep::usual(settings);
    let wants = Wants::of(settings);
    if std::mem::replace(&mut upkeep.wants, wants) != wants {
        upkeep.keeper.set(wants);
    }
}

/// How the machine sleeps when the user says no more than that.
pub(crate) fn usual_sleep(cx: &App) -> Sleep {
    cx.try_global::<Upkeep>().map(|upkeep| upkeep.sleep).unwrap_or_default()
}

//! What the shell has done for the machine while nobody looks: the battery stays as full as the settings say, and the user
//! hears of what is printed.

use dwerg_services::{
    bus,
    power_care::{Keeper, PowerCare, Sleep, Wants},
    printers::{self, Cups},
};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, Global, Task};

struct Upkeep {
    wants: Wants,
    keeper: Keeper,
    sleep: Sleep,
    _keeps: [Task<()>; 2],
}

impl Global for Upkeep {}

/// Does it for as long as the shell runs.
pub fn start(settings: &Settings, cx: &mut App) {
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
    cx.set_global(Upkeep { wants, keeper, sleep: Sleep::usual(settings), _keeps: [power, prints] });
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

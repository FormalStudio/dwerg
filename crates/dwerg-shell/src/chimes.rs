//! The short sounds of the desktop itself: how loud it is now, and what a notification brings.

use dwerg_services::{
    audio::{Level, Way},
    chimes::{Chime, Player, VOLUME},
};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, Context, Task};

use crate::panel::Shown;

/// Plays them, one at a time.
#[derive(Default)]
pub struct Chimes {
    player: Option<Player>,
    theme: String,
    is_on: bool,
    plays: Option<Task<()>>,
}

impl Chimes {
    /// With this player, or silent.
    pub fn new(player: Option<Player>) -> Self {
        Self { player, ..Self::default() }
    }

    /// Has other settings.
    pub(crate) fn set(&mut self, settings: &Settings) {
        self.theme.clone_from(&settings.appearance.sounds);
        self.is_on = settings.appearance.event_sounds;
    }

    /// Plays one, unless there is one now.
    pub(crate) fn play(&mut self, chime: Chime, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone().filter(|_| self.is_on && self.plays.is_none()) else { return };
        let theme = self.theme.clone();
        self.plays = Some(cx.spawn(async move |this, cx| {
            // What it is comes from an app.
            if let Err(error) = player.play(chime, theme).await {
                tracing::warn!("a sound was not played: {error}");
            }
            this.update(cx, |this, _| this.plays = None).ok();
        }));
    }
}

/// How loud the speakers are.
pub(crate) fn loudness(shown: &Shown, cx: &App) -> Option<Level> {
    shown.sound.read(cx).device(Way::Out).map(|device| device.level)
}

/// Lets the user hear how loud it is, if that was something else before. Where an app is heard they know already.
pub(crate) fn hear_volume(before: Option<Level>, shown: &Shown, cx: &mut App) {
    let now = loudness(shown, cx).filter(|now| !now.muted && Some(*now) != before);
    if now.is_some() && !shown.sound.read(cx).known().is_heard() {
        shown.chimes.update(cx, |chimes, cx| chimes.play(Chime::Named(VOLUME.into()), cx));
    }
}

//! Who sees, hears or finds the user, for the bar to say so.

use std::path::PathBuf;

use dwerg_services::{audio::Origin, privacy};
use dwerg_ui::gpui::{App, AppContext, Context, Entity};

use crate::{model::Desktop, sound::Sound};

/// What apps use now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    /// An app has the picture of a camera.
    pub camera: bool,
    /// An app records from a microphone.
    pub microphone: bool,
    /// An app is told where the machine is.
    pub location: bool,
}

/// What the shell has to say of it.
pub struct Privacy {
    sound: Entity<Sound>,
    desktop: Entity<Desktop>,
    /// Where the kernel lists the displays.
    displays: PathBuf,
    has_location: bool,
    said: InUse,
}

impl Privacy {
    /// Follows this machine, for as long as the shell runs.
    pub fn start(sound: &Entity<Sound>, desktop: &Entity<Desktop>, cx: &mut App) -> Entity<Self> {
        let this = cx.new(|cx| Self::new(sound, desktop, privacy::DISPLAYS.into(), cx));
        this.update(cx, |this, cx| this.follow_location(cx));
        this
    }

    /// Without the location. `displays` is where the kernel lists them.
    pub fn new(sound: &Entity<Sound>, desktop: &Entity<Desktop>, displays: PathBuf, cx: &mut Context<Self>) -> Self {
        cx.observe(sound, |this, _, cx| this.look(cx)).detach();
        cx.observe(desktop, |this, _, cx| this.look(cx)).detach();
        let (sound, desktop) = (sound.clone(), desktop.clone());
        Self { sound, desktop, displays, has_location: false, said: InUse::default() }
    }

    /// Hears of the location as well.
    pub fn follow_location(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let hear = |used| {
                let hear = |this: &mut Self, cx: &mut Context<Self>| {
                    this.has_location = used;
                    this.look(cx);
                };
                this.update(cx, hear).ok();
            };
            if let Err(error) = privacy::follow_location(hear).await {
                tracing::warn!("nobody says whether the location is used: {error}");
            }
        })
        .detach();
    }

    /// What is to be said. Cameras and microphones of the machine are left out while the display is on that has a light for
    /// them.
    pub fn said(&self) -> InUse {
        self.said
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let sound = self.sound.read(cx).known();
        let used = [sound.cameras(), sound.microphones()];
        let has_light = used.contains(&Some(Origin::BuiltIn))
            && self.desktop.read(cx).outputs.values().any(|output| output.built_in)
            && privacy::has_own_light(&self.displays);
        let [camera, microphone] = used.map(|used| used.is_some_and(|used| used == Origin::Elsewhere || !has_light));
        let said = InUse { camera, microphone, location: self.has_location };
        if std::mem::replace(&mut self.said, said) != said {
            cx.notify();
        }
    }
}

//! How bright the built-in display is, for every part of the shell that shows or changes it.

mod watch;

pub use watch::watch_backlight;

use std::{path::PathBuf, pin::Pin, process::Child};

use dwerg_services::brightness::{Backlight, LIGHTS};
use dwerg_ui::gpui::{AppContext, Context, Entity, EventEmitter};

use crate::model::{Desktop, ExtraBrightness};

const PANEL: &str = "apple-panel-bl";

type Written = Pin<Box<dyn Future<Output = anyhow::Result<()>>>>;
type Write = Box<dyn Fn(Backlight, u32) -> Written>;

/// The light behind the built-in display.
pub struct Light {
    /// Where the kernel lists what there is.
    all: PathBuf,
    write: Write,
    light: Option<Backlight>,
    /// How bright it is, from 0 to 1.
    shows: Option<f64>,
    /// What it is to be, until that is written. The kernel says something older for as long.
    wanted: Option<u32>,
    writes: bool,
    desktop: Option<Entity<Desktop>>,
    extra: Extra,
    watch_crashes: bool,
    watcher: Option<Child>,
}

/// The user has made it this bright, from 0 to 1.
pub(crate) struct ByHand(pub f64);

impl EventEmitter<ByHand> for Light {}

/// The compositor owns gain. Only the shell knows which normal backlight level to return to.
#[derive(Default)]
struct Extra {
    /// None while this compositor has no compatible output.
    gain: Option<bool>,
    /// Independent of gain while a request to stop it is in flight.
    on: bool,
    /// Keep the exact device and step until the restore or a manual change succeeds.
    saved: Option<(Backlight, u32)>,
}

impl Extra {
    fn enable(&mut self, light: &Backlight, now: u32) -> Option<u32> {
        if self.gain != Some(true) || light.name() != PANEL {
            return None;
        }
        self.saved.get_or_insert_with(|| (light.clone(), now));
        self.on = true;
        Some(light.at(1.))
    }

    fn disable(&mut self) -> Option<(Backlight, u32)> {
        std::mem::take(&mut self.on).then(|| self.saved.clone()).flatten()
    }

    fn written(&mut self, light: &Backlight) {
        if !self.on && self.saved.as_ref().is_some_and(|(saved, _)| saved == light) {
            self.saved = None;
        }
    }
}

impl Default for Light {
    /// This machine's, which logind writes.
    fn default() -> Self {
        Self {
            watch_crashes: true,
            ..Self::new(LIGHTS.into(), |light, to| Box::pin(async move { Ok(light.set(to).await?) }))
        }
    }
}

impl Light {
    /// Tests supply an isolated DRM tree alongside the simulated backlight.
    pub(crate) fn simulated_root(&self) -> Option<PathBuf> {
        (self.all != std::path::Path::new(LIGHTS)).then(|| self.all.clone())
    }

    /// The best of the lights in a folder, with what sets it.
    pub fn new(all: PathBuf, write: impl Fn(Backlight, u32) -> Written + 'static) -> Self {
        Self {
            all,
            write: Box::new(write),
            light: None,
            shows: None,
            wanted: None,
            writes: false,
            desktop: None,
            extra: Extra::default(),
            watch_crashes: false,
            watcher: None,
        }
    }

    pub(crate) fn connect(&mut self, desktop: &Entity<Desktop>, cx: &mut Context<Self>) {
        self.desktop = Some(desktop.clone());
        cx.subscribe(desktop, |this, _, ExtraBrightness(state), cx| {
            let previous = std::mem::replace(&mut this.extra.gain, *state);
            if *state == Some(true) {
                // A failed return to normal can leave gain enabled. Never loop on that reply.
                if previous != Some(true)
                    && let Err(error) = this.boost(cx)
                {
                    tracing::warn!("could not enable Extra Brightness: {error:#}");
                    this.end_gain(cx);
                }
            } else if let Some((light, to)) = this.extra.disable() {
                this.go(light, to, cx);
            } else if this.extra.gain.is_some() {
                this.look(cx);
            }
            cx.notify();
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            if this.extra.gain == Some(true) {
                this.end_gain(cx);
            }
            this.wanted = None;
            let restore = this.extra.saved.take().map(|(light, to)| (this.write)(light, to));
            async move {
                if let Some(restore) = restore
                    && let Err(error) = restore.await
                {
                    tracing::warn!("could not restore the panel brightness on exit: {error:#}");
                }
            }
        })
        .detach();
    }

    fn boost(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let (now, light) = self.find().ok_or_else(|| anyhow::anyhow!("no panel backlight"))?;
        // A slider write can still be on its way to logind when the answer comes.
        let pending = self.wanted.filter(|_| self.light.as_ref() == Some(&light));
        let to = self.extra.enable(&light, pending.unwrap_or(now)).ok_or_else(|| anyhow::anyhow!("no Apple panel"))?;
        if self.watch_crashes
            && self.watcher.is_none()
            && let Some((_, saved)) = &self.extra.saved
            && *saved != to
        {
            match watch::start(*saved) {
                Ok(child) => self.watcher = Some(child),
                Err(error) => {
                    self.extra.on = false;
                    self.extra.saved = None;
                    return Err(error.into());
                }
            }
        }
        self.go(light, to, cx);
        Ok(())
    }

    fn end_gain(&self, cx: &Context<Self>) {
        if let Some(desktop) = &self.desktop {
            desktop.read(cx).set_extra_brightness(false);
        }
    }

    pub(crate) fn extra(&self) -> Option<bool> {
        self.extra.gain.filter(|_| self.light.as_ref().is_some_and(|light| light.name() == PANEL))
    }

    fn manual(&mut self, light: Backlight, to: u32, cx: &mut Context<Self>) -> f64 {
        // A deliberate dimming replaces the automatic restore. The compositor's reply must not undo it.
        if self.extra.on && to < light.at(1.) {
            self.extra.on = false;
            self.end_gain(cx);
        }
        cx.emit(ByHand(light.share(to)));
        self.go(light, to, cx)
    }

    /// Makes it as bright as the light of the room asks for, which is nobody's choice.
    pub(crate) fn follow_room(&mut self, share: f64, cx: &mut Context<Self>) {
        let Some(light) = self.light.clone() else { return };
        let to = light.at(share);
        if self.shows.is_none_or(|shows| light.at(shows) != to) {
            self.go(light, to, cx);
        }
    }

    /// Makes it a step brighter or darker, and says how bright it is then, from 0 to 1. Nothing without such a display.
    pub fn step(&mut self, up: bool, cx: &mut Context<Self>) -> Option<f64> {
        let kept = self.light.take().and_then(|light| Some((light.now().ok()?, light)));
        // A graphics card can come and go with its light.
        let (now, light) = kept.or_else(|| self.find())?;
        let to = light.step(self.wanted.unwrap_or(now), up);
        Some(self.manual(light, to, cx))
    }

    fn find(&self) -> Option<(u32, Backlight)> {
        let light = Backlight::find(&self.all)?;
        Some((light.now().ok()?, light))
    }

    /// Reads how bright it is, for something that shows it from now on. The kernel tells nobody when that changes.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        if self.writes {
            return;
        }
        let (now, light) = self.find().unzip();
        self.shows = light.as_ref().zip(now).map(|(light, now)| light.share(now));
        self.light = light;
        cx.notify();
    }

    /// How bright it is, from 0 to 1, as it was last read or is about to be. Nothing without such a display.
    pub fn level(&self) -> Option<f64> {
        self.shows
    }

    /// Makes it this bright, from 0 to 1.
    pub fn set(&mut self, share: f64, cx: &mut Context<Self>) {
        if let Some(light) = self.light.clone() {
            let to = light.at(share);
            self.manual(light, to, cx);
            // The light can have fewer steps than a slider.
            self.shows = Some(share);
        }
    }

    fn go(&mut self, light: Backlight, to: u32, cx: &mut Context<Self>) -> f64 {
        let share = light.share(to);
        self.light = Some(light);
        (self.wanted, self.shows) = (Some(to), Some(share));
        cx.notify();
        if !self.writes {
            self.writes = true;
            self.follow(cx);
        }
        share
    }

    /// Writes what is wanted, one after the other and only the newest, until nothing else is.
    fn follow(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (mut last, mut is_refused, mut retried) = (None, false, false);
            loop {
                let next = this.update(cx, |this, cx| {
                    let next = this.wanted.zip(this.light.clone()).filter(|wanted| Some(wanted) != last.as_ref());
                    if next.is_none() {
                        (this.wanted, this.writes) = (None, false);
                        if is_refused {
                            this.look(cx);
                        }
                    }
                    next.map(|(to, light)| ((to, light.clone()), (this.write)(light, to)))
                });
                let Ok(Some(((to, light), written))) = next else { return };
                let written = written.await;
                is_refused = written.is_err();
                if let Err(error) = written {
                    tracing::warn!("the display does not get brighter or darker: {error:#}");
                }
                last = Some((to, light.clone()));
                let _ = this.update(cx, |this, cx| {
                    if this.wanted != Some(to) || this.light.as_ref() != Some(&light) {
                        return;
                    }
                    if !is_refused {
                        this.extra.written(&light);
                        if this.extra.saved.is_none()
                            && let Some(child) = this.watcher.take()
                        {
                            cx.background_spawn(async move { watch::finish(child) }).detach();
                        }
                    } else if !retried && let Some((saved, restore)) = this.extra.saved.clone() {
                        // A failed manual dim or restore may still have left the panel at maximum.
                        if std::mem::take(&mut this.extra.on) {
                            this.end_gain(cx);
                        }
                        this.go(saved, restore, cx);
                        retried = true;
                        last = None;
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_supported_panel_is_boosted_and_the_first_step_survives_another_enable() -> anyhow::Result<()> {
        let all = tempfile::tempdir()?;
        let dir = all.path().join(PANEL);
        std::fs::create_dir(&dir)?;
        std::fs::write(dir.join("max_brightness"), "600")?;
        let panel = Backlight::find(all.path()).ok_or_else(|| anyhow::anyhow!("no panel"))?;
        let mut extra = Extra::default();
        assert_eq!(extra.enable(&panel, 123), None);
        extra.gain = Some(true);
        assert_eq!(extra.enable(&panel, 123), Some(600));
        extra.written(&panel);
        assert_eq!(extra.enable(&panel, 600), Some(600));
        assert_eq!(extra.disable(), Some((panel.clone(), 123)));
        // A new boost before the restore reaches logind must not save 600 as the normal level.
        assert_eq!(extra.enable(&panel, 600), Some(600));
        assert_eq!(extra.disable(), Some((panel.clone(), 123)));
        extra.written(&panel);
        assert!(extra.saved.is_none());
        assert_eq!(extra.disable(), None);
        std::fs::rename(dir, all.path().join("ddc"))?;
        let external = Backlight::find(all.path()).ok_or_else(|| anyhow::anyhow!("no external light"))?;
        assert_eq!(extra.enable(&external, 150), None);
        assert!(extra.saved.is_none());
        Ok(())
    }
}

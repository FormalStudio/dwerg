//! How bright the built-in display is, for every part of the shell that shows or changes it.

use std::{path::PathBuf, pin::Pin};

use dwerg_services::brightness::{Backlight, LIGHTS};
use dwerg_ui::gpui::Context;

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
}

impl Default for Light {
    /// This machine's, which logind writes.
    fn default() -> Self {
        Self::new(LIGHTS.into(), |light, to| Box::pin(async move { Ok(light.set(to).await?) }))
    }
}

impl Light {
    /// The best of the lights in a folder, with what sets it.
    pub fn new(all: PathBuf, write: impl Fn(Backlight, u32) -> Written + 'static) -> Self {
        Self { all, write: Box::new(write), light: None, shows: None, wanted: None, writes: false }
    }

    /// Makes it a step brighter or darker, and says how bright it is then, from 0 to 1. Nothing without such a display.
    pub fn step(&mut self, up: bool, cx: &mut Context<Self>) -> Option<f64> {
        let kept = self.light.take().and_then(|light| Some((light.now().ok()?, light)));
        // A graphics card can come and go with its light.
        let (now, light) = kept.or_else(|| self.find())?;
        let to = light.step(self.wanted.unwrap_or(now), up);
        Some(self.go(light, to, cx))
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
            self.go(light, to, cx);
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
            let (mut last, mut is_refused) = (None, false);
            loop {
                let next = this.update(cx, |this, cx| {
                    let next = this.wanted.filter(|wanted| Some(*wanted) != last).zip(this.light.clone());
                    if next.is_none() {
                        (this.wanted, this.writes) = (None, false);
                        if is_refused {
                            this.look(cx);
                        }
                    }
                    next.map(|(to, light)| (to, (this.write)(light, to)))
                });
                let Ok(Some((to, written))) = next else { return };
                let written = written.await;
                is_refused = written.is_err();
                if let Err(error) = written {
                    tracing::warn!("the display does not get brighter or darker: {error:#}");
                }
                last = Some(to);
            }
        })
        .detach();
    }
}

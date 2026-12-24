use std::collections::HashMap;

use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, DisplayId, Entity};

use crate::{
    look::Look,
    model::{Action, Desktop},
    panel::{self, Panel, Shown},
};

/// The shell with all of its surfaces.
pub struct Shell {
    settings: Settings,
    shown: Shown,
    bars: HashMap<DisplayId, Entity<Panel>>,
}

impl Shell {
    /// Opens the shell on the displays there are, and on those that come later.
    pub fn start(settings: Settings, shown: Shown, cx: &mut App) -> Entity<Self> {
        Look::set(&settings, cx);
        let desktop = shown.desktop.clone();
        let shell = cx.new(|_| Self { settings, shown, bars: HashMap::new() });
        shell.update(cx, |shell, cx| shell.cover(cx));
        let covered = shell.clone();
        cx.observe_displays(move |_, cx| covered.update(cx, |shell, cx| shell.cover(cx))).detach();
        let asked = shell.clone();
        cx.subscribe(&desktop, move |_, Action(name), cx| asked.update(cx, |shell, cx| shell.act(name, cx))).detach();
        shell
    }

    /// Does what a key that opens no surface is for.
    fn act(&self, action: &str, cx: &mut App) {
        if action == "focus-bar" {
            self.focus_bar(cx);
        }
    }

    /// Gives the keyboard to the bar of the primary display.
    pub fn focus_bar(&self, cx: &mut App) {
        let primary = cx.primary_display().and_then(|display| self.bars.get(&display.id()));
        if let Some(bar) = primary.or_else(|| self.bars.values().next()) {
            bar.update(cx, Panel::take_keyboard);
        }
    }

    /// Gives every display its bar.
    fn cover(&mut self, cx: &mut App) {
        let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
        self.bars.retain(|display, _| displays.contains(display));
        for display in displays {
            if self.bars.contains_key(&display) {
                continue;
            }
            match self.open_bar(display, cx) {
                Ok(bar) => drop(self.bars.insert(display, bar)),
                Err(error) => {
                    tracing::error!("no panel: {error:#}");
                    cx.quit();
                }
            }
        }
    }

    fn open_bar(&self, display: DisplayId, cx: &mut App) -> anyhow::Result<Entity<Panel>> {
        let bar = panel::open(display, self.shown.clone(), &self.settings, cx)?;
        // The first window opens the connection the model comes by.
        if !self.shown.desktop.read(cx).is_followed() {
            Desktop::follow(&self.shown.desktop, cx)?;
        }
        Ok(bar)
    }
}

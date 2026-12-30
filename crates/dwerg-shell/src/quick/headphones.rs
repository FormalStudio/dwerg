//! Navigation and input shared by the Bluetooth row and the headphones page.

use std::{collections::HashMap, time::Instant};

use dwerg_services::{
    headphones::{Headset, Noise},
    machine::bluetooth::Device,
};
use dwerg_ui::{
    glide::Glide,
    gpui::{Context, Pixels, SharedString, Window, px},
};

use super::{
    Key, Quick,
    menu::{Does, Row},
    tiles::What,
};
use crate::words;

pub(super) fn available(set: &Headset) -> bool {
    !set.control_held && set.mode.is_some() && set.worn != Some(false) && !set.modes.is_empty()
}

pub(super) fn status(set: &Headset) -> Option<&'static str> {
    if set.control_held {
        Some("Another app controls these headphones")
    } else if set.mode.is_none() && !set.modes.is_empty() {
        Some("Connecting…")
    } else if set.worn == Some(false) && !set.modes.is_empty() {
        Some("Put in an earbud to change noise control")
    } else if set.unanswered {
        Some("The headphones did not answer")
    } else {
        None
    }
}

pub(super) fn name(mode: Noise) -> &'static str {
    match mode {
        Noise::Off => "Off",
        Noise::Transparency => "Transparency",
        Noise::Adaptive => "Adaptive",
        Noise::Cancelling => "Noise Cancelling",
    }
}

pub(super) fn summary(set: &Headset, fallback: Option<&SharedString>) -> SharedString {
    let level = [set.left, set.right, set.single].into_iter().flatten().map(|one| one.percent).min();
    let mode = set.pending.or(set.mode).map(name);
    match (mode, level) {
        (Some(mode), Some(level)) => words::with(mode, &words::percent(level)),
        (None, Some(level)) => words::percent(level),
        (Some(mode), None) => mode.into(),
        _ => fallback.cloned().unwrap_or_else(|| status(set).unwrap_or("Connected").into()),
    }
}

pub(super) fn modes(set: &Headset) -> Vec<Row> {
    if !available(set) {
        return Vec::new();
    }
    set.modes.iter().map(|mode| Row::new(Does::Noise(set.path.clone(), *mode), None, name(*mode))).collect()
}

pub(super) fn height(set: &Headset, explanation: bool) -> f32 {
    // Header, product pictures, readings, optional switch, optional explanation, disconnect and margin.
    19. + 38.
        + 12.
        + 124.
        + 12.
        + 36.
        + if set.modes.is_empty() { 0. } else { 18. + 56. + 8. + 15. }
        + if explanation { 29. } else { 0. }
        + 18.
        + 38.
        + 19.
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: Option<String>,
    pub drag: Option<Drag>,
    glide: Glide<String>,
    pub positions: HashMap<String, f32>,
    pub art: HashMap<String, std::sync::Arc<super::draw::Art>>,
}

impl Panel {
    pub fn follow(&mut self, sets: &[Headset], time: Option<f64>, window: &Window) {
        self.positions.clear();
        self.glide.keep(|path| sets.iter().any(|set| set.path == *path && available(set)));
        if self.drag.as_ref().is_some_and(|drag| !sets.iter().any(|set| drag.matches(set))) {
            self.drag = None;
        }
        for set in sets.iter().filter(|set| available(set)) {
            let at = if let Some(drag) = self.drag.as_ref().filter(|drag| drag.matches(set)) {
                self.glide.sample(set.path.clone(), px(drag.at * 100.), None)
            } else if let Some(index) = set.modes.iter().position(|mode| Some(*mode) == set.pending.or(set.mode)) {
                self.glide.sample(set.path.clone(), px(index as f32 * 100.), time)
            } else {
                continue;
            };
            self.positions.insert(set.path.clone(), at.as_f32() / 100.);
        }
        if time.is_some_and(|now| self.glide.moving(now)) {
            window.request_animation_frame();
        }
    }
}

/// Keep the identity and the order for the entire drag. A changing connection cancels it.
pub(super) struct Drag {
    path: String,
    modes: Vec<Noise>,
    start: Pixels,
    step: Pixels,
    initial: f32,
    at: f32,
    time: Instant,
    speed: f32,
}

impl Drag {
    pub fn begin(set: &Headset, index: usize, start: Pixels, step: Pixels) -> Self {
        Self {
            path: set.path.clone(),
            modes: set.modes.clone(),
            start,
            step,
            initial: index as f32,
            at: index as f32,
            time: Instant::now(),
            speed: 0.,
        }
    }

    fn matches(&self, set: &Headset) -> bool {
        self.path == set.path && self.modes == set.modes && available(set)
    }

    pub fn move_to(&mut self, x: Pixels) {
        let delta = x - self.start;
        if delta.abs() < px(4.) && self.at == self.initial {
            return;
        }
        let target = self.initial + delta / self.step;
        let edge = target.clamp(0., self.modes.len() as f32 - 1.);
        let at = edge + (target - edge) * 0.15;
        let now = Instant::now();
        self.speed = (at - self.at) / (now - self.time).as_secs_f32().max(0.01);
        self.at = at;
        self.time = now;
    }

    fn selected(&self) -> Noise {
        let coast = if self.time.elapsed().as_millis() < 80 { self.speed * 0.12 } else { 0. };
        self.modes[((self.at + coast).round() as usize).min(self.modes.len() - 1)]
    }
}

impl Quick {
    pub(super) fn headset_line(&self, device: &Device, set: &Headset) -> Option<&'static str> {
        if !device.connected
            && self.facts.machine.nearby.iter().any(|it| it.set.path == set.path && it.busy == Some(true))
        {
            return Some("Playing on another device");
        }
        status(set)
    }

    pub(super) fn headset_height(&self) -> Option<f32> {
        let (device, set) = self.headset()?;
        Some(height(set, self.headset_line(device, set).is_some()))
    }

    pub(super) fn headset(&self) -> Option<(&Device, &Headset)> {
        let path = self.headphones.open.as_ref()?;
        let known = &self.facts.machine;
        let device = known.bluetooth.devices.iter().find(|it| &it.path == path)?;
        let set = known
            .headphones
            .iter()
            .find(|it| &it.path == path)
            .or_else(|| known.nearby.iter().map(|it| &it.set).find(|it| &it.path == path))
            .or_else(|| self.moments.selected.as_ref().filter(|set| &set.path == path))?;
        Some((device, set))
    }

    pub(super) fn back_to_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.headphones.drag = None;
        self.mark_headphones(false, cx);
        let old = self.headphones.open.take().map(Does::Headphones);
        let tiles = self.tiles(cx);
        if !self.offers(super::Menu::Of(What::Bluetooth), &self.bands(&tiles), &tiles) {
            self.open_menu(None, cx);
            window.focus(&self.all, cx);
            cx.notify();
            return;
        }
        let key = self.rows().iter().find(|row| Some(&row.does) == old.as_ref()).map(|row| Key::Row(row.does.number()));
        let target = key.unwrap_or(Key::Arrow(What::Bluetooth));
        window.focus(&self.hands.focus(target, cx), cx);
        cx.notify();
    }

    pub(super) fn drop_noise(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.headphones.drag.take() else { return };
        if self.facts.machine.headphones.iter().any(|set| drag.matches(set)) {
            let mode = drag.selected();
            self.choose(Row::new(Does::Noise(drag.path, mode), None, name(mode)), cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_services::headphones::Level;

    #[test]
    fn only_a_confirmed_connection_can_offer_modes() {
        let mut set =
            Headset { modes: vec![Noise::Transparency, Noise::Adaptive, Noise::Cancelling], ..Headset::default() };
        assert!(modes(&set).is_empty());
        assert_eq!(status(&set), Some("Connecting…"));
        set.mode = Some(Noise::Adaptive);
        assert_eq!(modes(&set).len(), 3);
        set.control_held = true;
        assert!(modes(&set).is_empty());
        set.control_held = false;
        set.worn = Some(false);
        assert!(modes(&set).is_empty());
    }

    #[test]
    fn bluez_charge_is_used_until_the_buds_reply() {
        let mut set = Headset::default();
        let fallback = SharedString::from("63%");
        assert_eq!(&*summary(&set, Some(&fallback)), "63%");
        set.mode = Some(Noise::Transparency);
        set.left = Some(Level { percent: 84, charging: false });
        set.right = Some(Level { percent: 16, charging: false });
        set.case = Some(Level { percent: 5, charging: true });
        assert_eq!(&*summary(&set, Some(&fallback)), "Transparency, 16%");
    }
}

//! Artwork is a child of the opaque idle cover. The cover and authentication must work even when
//! rendering fails, when the display goes away, or when the worker answers after a wake.
mod art;
mod effects;
pub use effects::effect_process;
use effects::{Banner, Player};

use std::{sync::Arc, time::Duration};

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::OutputId;
use dwerg_scene::{Content, ContentId, Node, NodeId, Rect, Value};
use dwerg_settings::ScreensaverStyle;

use crate::{State, TimerId, desktop::Room};

pub(super) struct Saver {
    cover: NodeId,
    kind: ScreensaverStyle,
    pub(super) art: Option<(NodeId, ContentId)>,
    timer: Option<TimerId>,
    step: u8,
    banner: Option<Arc<Banner>>,
    effect: Option<&'static str>,
    player: Option<Player>,
    /// Whether the time for the effect's next frame has come, and whether a display showed one since the last.
    due: bool,
    seen: bool,
    /// Another session has the displays, and nothing is made until they are back.
    rests: bool,
    region: Option<Rect>,
}

impl Saver {
    pub(super) fn rect(&self, on: Rect, source: Rect) -> Rect {
        if let Some(r) = self.region {
            return Rect::new(r.x * on.width, r.y * on.height, r.width * on.width, r.height * on.height);
        }
        let portion = match self.kind {
            ScreensaverStyle::Clock => 0.34,
            ScreensaverStyle::Ribbons => 0.84,
            _ => 0.65,
        };
        let scale = (on.width * portion / source.width).min(on.height * 0.52 / source.height);
        position(on.width, on.height, source.width * scale, source.height * scale, self.step)
    }
}

fn shuffled(previous: Option<ScreensaverStyle>) -> ScreensaverStyle {
    use ScreensaverStyle::{Ascii, Clock, Ribbons};
    use std::hash::{BuildHasher, RandomState};
    let mut choices = [Ascii, Clock, Ribbons];
    let count = if let Some(index) = choices.iter().position(|&style| Some(style) == previous) {
        choices.swap(index, 2);
        2
    } else {
        3
    };
    choices[RandomState::new().hash_one(()) as usize % count]
}

impl State {
    pub(super) fn start_art(&mut self, output: OutputId, cover: NodeId) {
        let kind = if self.settings.power.screensaver_shuffle {
            self.idle.art.values().next().map_or_else(|| shuffled(self.idle.last_style), |s| s.kind)
        } else {
            self.settings.power.screensaver_style
        };
        if kind == ScreensaverStyle::Blank || self.is_login_screen() {
            return;
        }
        if self.idle.art.is_empty() {
            self.idle.last_style = Some(kind);
            if kind == ScreensaverStyle::Ascii {
                self.idle.face = if self.settings.power.shuffle_font { self.idle.face.wrapping_add(1) } else { 0 };
            }
        }
        let saver = Saver {
            cover,
            kind,
            art: None,
            timer: None,
            step: 0,
            banner: None,
            effect: None,
            player: None,
            due: false,
            seen: false,
            rests: self.backend.is_away(),
            region: None,
        };
        self.idle.art.insert(output, saver);
        self.paint_art(output);
    }

    pub(super) fn stop_art(&mut self, output: OutputId) {
        let Some(saver) = self.idle.art.remove(&output) else { return };
        if let Some(timer) = saver.timer {
            self.cancel(timer);
        }
        if let Some((node, id)) = saver.art {
            self.scene.remove(node);
            self.remove_picture(id);
        }
    }

    /// Ends what makes the artwork when another session gets the displays, and begins again when they are back.
    pub(crate) fn art_follows_seat(&mut self) {
        if self.idle.art.is_empty() {
            return;
        }
        let is_away = self.backend.is_away();
        let mut turned = Vec::new();
        for (output, saver) in self.idle.art.iter_mut().filter(|(_, saver)| saver.rests != is_away) {
            saver.rests = is_away;
            // The effect's process ends with it.
            saver.player = None;
            turned.push((*output, saver.timer.take()));
        }
        for (output, timer) in turned {
            timer.into_iter().for_each(|timer| self.cancel(timer));
            self.paint_art(output);
        }
    }

    fn paint_art(&mut self, output: OutputId) {
        if self.backend.is_away() {
            return;
        }
        let Some(saver) = self.idle.art.get(&output) else { return };
        let Some((device, scale)) = self.outputs.info(output).map(|info| (info.device, info.scale)) else { return };
        let Some(on) = self.outputs.rect(output) else { return };
        let screen = ((on.width * scale).round().max(1.) as u32, (on.height * scale).round().max(1.) as u32);
        let (cover, kind, step) = (saver.cover, saver.kind, saver.step);
        let face = self.idle.face;
        let settings = self.settings.clone();
        let banner = saver.banner.clone();
        if kind == ScreensaverStyle::Ascii
            && !settings.motion.reduced
            && let Some(ref existing) = banner
        {
            self.animate_banner(output, effects::Grid::new(existing, screen, scale));
            return;
        }
        let draw = move || match kind {
            ScreensaverStyle::Ascii => {
                let banner = banner.unwrap_or_else(|| Arc::new(art::banner(&settings.power.screensaver_text, face)));
                let grid = effects::Grid::new(&banner, screen, scale);
                let still = settings.motion.reduced.then(|| grid.still(&banner));
                (still.map(|f| (f.pixels, Some(f.region))), Some((banner, grid)))
            }
            ScreensaverStyle::Clock => (Some((art::clock(settings.clock.format), None)), None),
            ScreensaverStyle::Ribbons => (Some((art::ribbons(step), None)), None),
            ScreensaverStyle::Blank => unreachable!(),
        };
        self.work(draw, move |state, (pixels, banner)| {
            let Some(saver) = state.idle.art.get_mut(&output).filter(|s| s.cover == cover) else { return };
            if let Some((banner, grid)) = banner {
                saver.banner = Some(banner);
                if pixels.is_none() {
                    state.animate_banner(output, grid);
                    return;
                }
            }
            let Some((pixels, region)) = pixels else { return };
            saver.region = region;
            let size = pixels.size;
            state.upload_picture(device, Arc::new(pixels), Room::Loose, move |state, id| {
                state.show_art(output, cover, id, size);
            });
        });
    }

    fn animate_banner(&mut self, output: OutputId, grid: effects::Grid) {
        if self.backend.is_away() {
            return;
        }
        let Some(saver) = self.idle.art.get_mut(&output) else { return };
        let Some(banner) = saver.banner.clone() else { return };
        let cover = saver.cover;
        let name = effects::pick(saver.effect);
        saver.effect = Some(name);
        saver.player = Player::start(self.handle.clone(), banner, name, grid, move |state, pixels| {
            let Some(saver) = state.idle.art.get_mut(&output).filter(|s| s.cover == cover) else { return };
            let Some(pixels) = pixels else {
                saver.player = None;
                state.next_art(output);
                return;
            };
            let effects::Frame { pixels, region } = pixels;
            saver.region = Some(region);
            let Some(device) = state.outputs.info(output).map(|info| info.device) else { return };
            let size = pixels.size;
            state.upload_picture(device, Arc::new(pixels), Room::Loose, move |state, id| {
                state.show_art(output, cover, id, size)
            });
        });
        if let Some(player) = &saver.player {
            player.next();
        } else {
            self.next_art(output);
        }
    }

    fn show_art(&mut self, output: OutputId, cover: NodeId, id: ContentId, size: (u32, u32)) {
        let Some(saver) = self.idle.art.get(&output).filter(|s| s.cover == cover) else {
            return self.remove_picture(id);
        };
        let Some(on) = self.outputs.rect(output) else { return self.remove_picture(id) };
        let source = Rect::new(0., 0., size.0.into(), size.1.into());
        let rect = saver.rect(on, source);
        let mut node = Node::new(rect, Content::Picture { id, source: source.into() });
        if !self.settings.motion.reduced && saver.kind != ScreensaverStyle::Ascii {
            let mut fades = Motion::at(0.);
            fades.to(self.moment(), 1., Style::new(600, Curve::EaseOutQuad));
            node.opacity = Value::Own(fades);
        }
        let Some(node) = self.scene.insert(cover, node) else { return self.remove_picture(id) };
        let Some(saver) = self.idle.art.get_mut(&output) else { return self.remove_picture(id) };
        if let Some((old, previous)) = saver.art.replace((node, id)) {
            self.scene.remove(old);
            self.remove_picture(previous);
        }
        if let Some(saver) = self.idle.art.get_mut(&output) {
            (saver.due, saver.seen) = (false, false);
        }
        self.redraw(output);
        self.next_art(output);
    }

    /// A display has shown a frame. While none does, the effect stands still.
    pub(crate) fn art_seen(&mut self, output: OutputId) {
        if let Some(saver) = self.idle.art.get_mut(&output) {
            saver.seen = true;
            self.play_on(output);
        }
    }

    fn play_on(&mut self, output: OutputId) {
        if let Some(saver) = self.idle.art.get_mut(&output).filter(|saver| saver.due && saver.seen)
            && let Some(player) = &saver.player
        {
            saver.due = false;
            player.next();
        }
    }

    fn next_art(&mut self, output: OutputId) {
        if self.backend.is_away() {
            return;
        }
        let saver = &self.idle.art[&output];
        let delay = match saver.kind {
            ScreensaverStyle::Clock => Duration::from_secs(
                60 - std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
                    % 60,
            ),
            ScreensaverStyle::Ascii if saver.player.is_some() => Duration::from_millis(16),
            ScreensaverStyle::Ascii if !self.settings.motion.reduced => Duration::from_secs(5),
            _ => Duration::from_secs(15),
        };
        let timer = self.after(delay, move |state| {
            let Some(saver) = state.idle.art.get_mut(&output) else { return };
            saver.timer = None;
            if saver.player.is_some() {
                saver.due = true;
                state.play_on(output);
                return;
            }
            saver.step = saver.step.wrapping_add(1);

            if saver.kind == ScreensaverStyle::Ascii && state.settings.motion.reduced {
                // Only relocate the existing texture when animation is disabled.
                let Some((id, _)) = saver.art else { return };
                let Some(on) = state.outputs.rect(output) else { return };
                let Some(node) = state.scene.node_mut(id) else { return };
                let old = node.rect.at_rest();
                node.rect = position(on.width, on.height, old.width, old.height, saver.step).into();
                state.redraw(output);
                state.next_art(output);
                return;
            }
            state.paint_art(output);
        });
        // There is one already when a picture from before the session was away comes after its return.
        let before = self.idle.art.get_mut(&output).and_then(|saver| saver.timer.replace(timer));
        before.into_iter().for_each(|before| self.cancel(before));
    }
}

fn position(width: f64, height: f64, w: f64, h: f64, step: u8) -> Rect {
    let fraction = |jump: u32| 0.1 + ((u32::from(step) * jump + 50) % 101) as f64 * 0.008;
    Rect::new(((width - w) * fraction(39)).round(), ((height - h) * fraction(63)).round(), w, h)
}

#[test]
fn shuffled_styles_never_repeat_or_choose_blank() {
    let mut previous = None;
    for _ in 0..100 {
        let style = shuffled(previous);
        assert_ne!(style, ScreensaverStyle::Blank);
        assert_ne!(Some(style), previous);
        previous = Some(style);
    }
}

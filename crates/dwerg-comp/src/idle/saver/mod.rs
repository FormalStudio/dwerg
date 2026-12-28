//! Artwork is a child of the opaque idle cover. The cover and authentication must work even when
//! rendering fails, when the display goes away, or when the worker answers after a wake.
mod art;
mod effects;
use effects::{Banner, Effect};

use std::{sync::Arc, time::Duration};

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::OutputId;
use dwerg_scene::{Content, ContentId, Node, NodeId, Rect, Value};
use dwerg_settings::ScreensaverStyle;

use crate::{State, TimerId};

pub(super) struct Saver {
    cover: NodeId,
    kind: ScreensaverStyle,
    pub(super) art: Option<(NodeId, ContentId)>,
    timer: Option<TimerId>,
    step: u8,
    banner: Option<Arc<Banner>>,
    effect: Effect,
    began: Time,
    settled: bool,
}

impl Saver {
    pub(super) fn rect(&self, on: Rect, source: Rect) -> Rect {
        let portion = match self.kind {
            ScreensaverStyle::Clock => 0.34,
            ScreensaverStyle::Ribbons => 0.84,
            _ => 0.65,
        };
        let scale = (on.width * portion / source.width).min(on.height * 0.52 / source.height);
        position(on.width, on.height, source.width * scale, source.height * scale, self.step)
    }
}

impl State {
    pub(super) fn start_art(&mut self, output: OutputId, cover: NodeId) {
        let kind = self.settings.power.screensaver_style;
        if kind == ScreensaverStyle::Blank || self.is_login_screen() {
            return;
        }
        if self.idle.art.is_empty() {
            self.idle.face = self.idle.face.wrapping_add(1);
        }
        let saver = Saver {
            cover,
            kind,
            art: None,
            timer: None,
            step: 0,
            banner: None,
            effect: Effect::pick(None),
            began: self.now(),
            settled: false,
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

    fn paint_art(&mut self, output: OutputId) {
        let Some(saver) = self.idle.art.get(&output) else { return };
        let Some(device) = self.outputs.info(output).map(|info| info.device) else { return };
        let (cover, kind, step) = (saver.cover, saver.kind, saver.step);
        let face = self.idle.face;
        let settings = self.settings.clone();
        let (banner, effect) = (saver.banner.clone(), saver.effect);
        let progress = if kind == ScreensaverStyle::Ascii && !settings.motion.reduced {
            ((self.now() - saver.began).as_secs_f32() / 2.4).min(1.)
        } else {
            1.
        };
        let draw = move || match kind {
            ScreensaverStyle::Ascii => {
                let banner = banner.unwrap_or_else(|| Arc::new(art::banner(&settings.power.screensaver_text, face)));
                (banner.paint(effect, progress), Some(banner))
            }
            ScreensaverStyle::Clock => (art::clock(settings.clock.format), None),
            ScreensaverStyle::Ribbons => (art::ribbons(step), None),
            ScreensaverStyle::Blank => unreachable!(),
        };
        self.work(draw, move |state, (pixels, banner)| {
            let Some(saver) = state.idle.art.get_mut(&output).filter(|s| s.cover == cover) else { return };
            saver.banner = banner;
            saver.settled = progress >= 1.;
            let size = pixels.size;
            state.upload_picture(device, Arc::new(pixels), false, move |state, id| {
                state.show_art(output, cover, id, size);
            });
        });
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
        self.redraw(output);
        self.next_art(output);
    }

    fn next_art(&mut self, output: OutputId) {
        let saver = &self.idle.art[&output];
        // A single outstanding frame bounds both the worker queue and texture memory.
        let delay = match saver.kind {
            ScreensaverStyle::Clock => Duration::from_secs(
                60 - std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
                    % 60,
            ),
            ScreensaverStyle::Ascii if !saver.settled => Duration::from_millis(42),
            ScreensaverStyle::Ascii if !self.settings.motion.reduced => Duration::from_secs(5),
            _ => Duration::from_secs(15),
        };
        let timer = self.after(delay, move |state| {
            let now = state.now();
            let Some(saver) = state.idle.art.get_mut(&output) else { return };
            saver.timer = None;
            if saver.settled {
                saver.step = saver.step.wrapping_add(1);
                saver.began = now;
                if saver.kind == ScreensaverStyle::Ascii {
                    if state.settings.motion.reduced {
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
                    saver.effect = Effect::pick(Some(saver.effect));
                }
            }
            state.paint_art(output);
        });
        if let Some(saver) = self.idle.art.get_mut(&output) {
            saver.timer = Some(timer);
        }
    }
}

fn position(width: f64, height: f64, w: f64, h: f64, step: u8) -> Rect {
    let fraction = |jump: u32| 0.1 + ((u32::from(step) * jump + 50) % 101) as f64 * 0.008;
    Rect::new(((width - w) * fraction(39)).round(), ((height - h) * fraction(63)).round(), w, h)
}

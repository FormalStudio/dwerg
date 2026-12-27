//! Artwork is a child of the opaque idle cover. The cover and authentication must work even when
//! rendering fails, when the display goes away, or when the worker answers after a wake.
mod art;

use std::{sync::Arc, time::Duration};

use dwerg_anim::{Curve, Motion, Style};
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
        let saver = Saver { cover, kind, art: None, timer: None, step: 0 };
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
        let draw = move || match kind {
            ScreensaverStyle::Ascii => art::banner(&settings.power.screensaver_text, face),
            ScreensaverStyle::Clock => art::clock(settings.clock.format),
            ScreensaverStyle::Ribbons => art::ribbons(step),
            ScreensaverStyle::Blank => unreachable!(),
        };
        self.work(draw, move |state, pixels| {
            if state.idle.art.get(&output).is_none_or(|s| s.cover != cover) {
                return;
            }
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
        if !self.settings.motion.reduced {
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
        let seconds = match saver.kind {
            ScreensaverStyle::Clock => {
                60 - std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
                    % 60
            }
            _ => 15,
        };
        let timer = self.after(Duration::from_secs(seconds), move |state| {
            let Some(saver) = state.idle.art.get_mut(&output) else { return };
            saver.timer = None;
            saver.step = saver.step.wrapping_add(1);
            if saver.kind != ScreensaverStyle::Ascii {
                state.paint_art(output);
                return;
            }
            // Reuse the banner texture. Between movements there are no frames to draw.
            let Some((id, _)) = saver.art else { return };
            let step = saver.step;
            let Some(on) = state.outputs.rect(output) else { return };
            let now = state.moment();
            let Some(node) = state.scene.node_mut(id) else { return };
            let old = node.rect.at_rest();
            let to = position(on.width, on.height, old.width, old.height, step);
            if state.settings.motion.reduced {
                node.rect = to.into();
            } else {
                let glide = |from, target| {
                    let mut motion = Motion::at(from);
                    motion.to(now, target, Style::new(1200, Curve::EaseOutSine));
                    Value::Own(motion)
                };
                node.rect.x = glide(old.x, to.x);
                node.rect.y = glide(old.y, to.y);
            }
            state.redraw(output);
            state.next_art(output);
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

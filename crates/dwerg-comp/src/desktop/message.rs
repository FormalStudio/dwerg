//! What the compositor has to say itself, when there may be no shell to say it.

use std::{sync::Arc, time::Duration};

use cosmic_text::{
    Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
};
use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::Rect;
use dwerg_scene::{Color, Content, ContentId, Corners, Node, NodeId, Shadow, Value};

use super::{
    Layer,
    upload::{Pixels, Room},
};
use crate::State;

const COMES: Style = Style::new(200, Curve::EaseOutQuad);
const STAYS: Duration = Duration::from_secs(12);
/// The text's size and the height of its lines: GNOME's 11 points.
const TEXT: (f32, f32) = (14.67, 20.);
const WIDEST: f32 = 420.;
const PADDING: (f64, f64) = (18., 14.);

/// Words, all of it in pixels.
pub(crate) struct Text<'a> {
    pub words: &'a str,
    /// Of the letters, and the height of a line.
    pub size: (f32, f32),
    pub bold: bool,
    /// Where a line ends.
    pub widest: f32,
    /// One that is longer ends in an ellipsis, and does not go on in the next line.
    pub one_line: bool,
}

/// Lays out text in white. With it goes how wide it is with all of it.
pub(crate) fn write(fonts: &mut FontSystem, text: &Text<'_>) -> (f32, Pixels) {
    let mut buffer = Buffer::new(fonts, Metrics::new(text.size.0, text.size.1));
    if text.one_line {
        buffer.set_wrap(Wrap::None);
    } else {
        buffer.set_size(Some(text.widest), None);
    }
    let weight = if text.bold { Weight::BOLD } else { Weight::NORMAL };
    let attributes = Attrs::new().family(Family::Name("Adwaita Sans")).weight(weight);
    buffer.set_text(text.words, &attributes, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    let widest = |buffer: &Buffer| buffer.layout_runs().map(|run| run.line_w).fold(0., f32::max);
    let long = widest(&buffer);
    if text.one_line && long > text.widest {
        buffer.set_size(Some(text.widest), None);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        buffer.shape_until_scroll(fonts, false);
    }
    let widest = widest(&buffer);
    let lines = buffer.layout_runs().count().max(1);
    let size = (widest.ceil().max(1.) as u32, (lines as f32 * text.size.1).ceil().max(1.) as u32);
    let mut data = vec![0; size.0 as usize * size.1 as usize * 4];
    let white = cosmic_text::Color::rgb(255, 255, 255);
    buffer.draw(fonts, &mut SwashCache::new(), white, |x, y, width, height, color| {
        for (x, y) in (0..height as i32).flat_map(|down| (0..width as i32).map(move |across| (x + across, y + down))) {
            if (0..size.0 as i32).contains(&x) && (0..size.1 as i32).contains(&y) {
                let at = (y as usize * size.0 as usize + x as usize) * 4;
                let pixel: &mut [u8] = &mut data[at..at + 4];
                // White, multiplied by its alpha.
                let alpha = pixel[3].max(color.a());
                pixel.fill(alpha);
            }
        }
    });
    (long, Pixels { size, data })
}

impl State {
    /// Shows a few words at the top of the output in use for a while, over everything there is, and over the
    /// lock while it is locked.
    pub(crate) fn say(&mut self, text: &'static str) {
        let info = self.output_in_use().and_then(|output| self.outputs.info(output));
        let Some((output, device, scale)) = info.map(|info| (info.id, info.device, info.scale)) else { return };
        self.work(
            move || {
                let scale = scale as f32;
                let size = (TEXT.0 * scale, TEXT.1 * scale);
                let text = Text { words: text, size, bold: false, widest: WIDEST * scale, one_line: false };
                // The fonts of the system are in it, so it is let go of right away.
                write(&mut FontSystem::new(), &text).1
            },
            move |state, pixels| {
                let size = (f64::from(pixels.size.0) / scale, f64::from(pixels.size.1) / scale);
                state.upload_picture(device, Arc::new(pixels), Room::Loose, move |state, id| {
                    state.show_words(output, id, size, scale);
                });
            },
        );
    }

    fn show_words(&mut self, output: dwerg_layout::OutputId, id: ContentId, size: (f64, f64), scale: f64) {
        let layer = if self.is_locked() { Layer::Lock } else { Layer::Dialog };
        let place = self.desktop.layer(output, layer).zip(self.outputs.rect(output));
        let Some((layer, on)) = place else { return self.remove_picture(id) };
        let top = self.desktop.layout.output(output).map_or(0., |output| output.work_area().y - output.rect.y);
        let (width, height) = (size.0 + 2. * PADDING.0, size.1 + 2. * PADDING.1);
        let rect = Rect::new(((on.width - width) / 2.).round(), top + 12., width, height);
        let now = self.moment();
        let mut opacity = Motion::at(0.);
        opacity.to(now, 1., COMES);
        let shadow = Shadow { offset: 2., blur: 8., spread: 0., color: Color { a: 0.3, ..Color::default() } };
        let card = Node {
            radius: Corners::from(16.),
            opacity: Value::Own(opacity),
            shadows: vec![shadow.into()],
            group: true,
            ..Node::new(rect, Content::Color(Color::from_argb(0xff36_363a).into()))
        };
        let Some(card) = self.scene.insert(layer, card) else { return self.remove_picture(id) };
        let source = Rect::new(0., 0., size.0 * scale, size.1 * scale);
        let words = Content::Picture { id, source: source.into() };
        self.scene.insert(card, Node::new(Rect::new(PADDING.0, PADDING.1, size.0, size.1), words));
        self.at(now + STAYS, move |state| state.hide_words(card, id));
        self.redraw(output);
    }

    fn hide_words(&mut self, card: NodeId, id: ContentId) {
        let now = self.moment();
        if let Some(Value::Own(opacity)) = self.scene.node_mut(card).map(|node| &mut node.opacity) {
            opacity.to(now, 0., COMES);
        }
        self.redraw_all();
        self.at(now + COMES.duration, move |state| {
            state.scene.remove(card);
            state.remove_picture(id);
            state.redraw_all();
        });
    }
}

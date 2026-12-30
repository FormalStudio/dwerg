//! Mark up a frozen selection or the last saved screenshot. Geometry stays in source pixels.
use super::{Tool, drawable};
use crate::look::Look;
use dwerg_ui::{
    gpui::{
        Bounds, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
        MouseUpEvent, ParentElement, Pixels, Point, RenderImage, Role, StatefulInteractiveElement, Styled, TouchPhase,
        Window, div, img, point, px, rgb,
    },
    style::Type,
};
use image::RgbaImage;
use resvg::tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Brush {
    Pen,
    Arrow,
    Box,
    Ellipse,
    Highlight,
    Redact,
}
use Brush::*;

const TOOLS: [(Brush, &str, &str); 6] = [
    (Pen, "Draw", "d"),
    (Arrow, "Arrow", "a"),
    (Box, "Box", "r"),
    (Ellipse, "Oval", "e"),
    (Highlight, "Highlight", "h"),
    (Redact, "Redact", "g"),
];
const COLORS: [u32; 5] = [0xff453a, 0xffd60a, 0x30d158, 0x409cff, 0xffffff];

struct Mark {
    brush: Brush,
    color: u32,
    points: Vec<(f32, f32)>,
}

impl Mark {
    fn paint(&self, image: &mut Pixmap, scale: f32, width: f32) {
        let (x, y) = self.points[0];
        let (u, v) = self.points[self.points.len() - 1];
        let mut path = PathBuilder::new();
        let mut paint = Paint::default();
        let [_, r, g, b] = self.color.to_be_bytes();
        paint.set_color_rgba8(r, g, b, 255);
        let mut stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        let transform = Transform::from_scale(scale, scale);
        match self.brush {
            Pen | Highlight => {
                if self.brush == Highlight {
                    paint.set_color_rgba8(r, g, b, 100);
                    stroke.width *= 5.;
                }
                path.move_to(x, y);
                for &(a, b) in &self.points[1..] {
                    path.line_to(a, b);
                }
                if self.points.len() == 1 {
                    path.line_to(x + 0.01, y);
                }
            }
            Arrow => {
                let angle = (v - y).atan2(u - x);
                let length = (width * 4.).min((v - y).hypot(u - x) * 0.45);
                path.move_to(x, y);
                path.line_to(u, v);
                for a in [angle - 0.55, angle + 0.55] {
                    path.move_to(u, v);
                    path.line_to(u - length * a.cos(), v - length * a.sin());
                }
            }
            Box | Ellipse | Redact => {
                let Some(rect) = Rect::from_ltrb(x.min(u), y.min(v), x.max(u), y.max(v)) else { return };
                if self.brush == Redact {
                    paint.set_color_rgba8(0, 0, 0, 255);
                    paint.anti_alias = false;
                    image.fill_rect(rect, &paint, transform, None);
                    return;
                }
                if self.brush == Ellipse { path.push_oval(rect) } else { path.push_rect(rect) }
            }
        }
        if let Some(path) = path.finish() {
            image.stroke_path(&path, &paint, &stroke, transform, None);
        }
    }
}

pub(super) struct Editor {
    pub image: Option<Arc<RenderImage>>,
    dirty: bool,
    room: Bounds<Pixels>,
    brush: Brush,
    color: u32,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
    drawing: bool,
    width: f32,
}

impl Editor {
    pub fn new() -> Self {
        Self {
            image: None,
            dirty: false,
            room: Bounds::default(),
            brush: Arrow,
            color: COLORS[0],
            marks: Vec::new(),
            redo: Vec::new(),
            drawing: false,
            width: 0.,
        }
    }

    fn fit(&mut self, pixels: &RgbaImage, area: Bounds<Pixels>, line: Pixels) {
        // Two single-line rows, vertical padding, row gap and the margin below the toolbar.
        let toolbar = (line + px(12.)).max(px(24.)) * 2. + px(16. + 12.);
        let available = (area.size.height - toolbar).max(px(1.));
        let (w, h) = (pixels.width() as f32, pixels.height() as f32);
        let scale = ((area.size.width.as_f32() - 32.).max(1.) / w).min((available.as_f32() - 32.).max(1.) / h).min(2.);
        let origin = point((area.size.width - px(w * scale)) / 2., (available - px(h * scale)) / 2.);
        self.room = Bounds::from_corners(origin, origin + point(px(w * scale), px(h * scale)));
        if self.marks.is_empty() && self.redo.is_empty() {
            self.width = (3.5 / scale).max(1.);
        }
    }

    fn pos(&self, at: Point<Pixels>, pixels: &RgbaImage) -> (f32, f32) {
        let p = at - self.room.origin;
        (
            (p.x / self.room.size.width).clamp(0., 1.) * pixels.width() as f32,
            (p.y / self.room.size.height).clamp(0., 1.) * pixels.height() as f32,
        )
    }

    pub(super) fn paint(&self, pixels: &mut RgbaImage, scale: f32) {
        let Some(mut layer) = Pixmap::new(pixels.width(), pixels.height()) else { return };
        for mark in &self.marks {
            mark.paint(&mut layer, scale, self.width);
        }
        for (dst, src) in pixels.pixels_mut().zip(layer.pixels()) {
            if src.alpha() != 0 {
                use image::Pixel;
                let c = src.demultiply();
                dst.blend(&image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]));
            }
        }
    }

    fn history(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.marks) } else { (&mut self.marks, &mut self.redo) };
        if let Some(mark) = from.pop() {
            to.push(mark);
        }
        self.drawing = false;
    }

    // Keep the frozen image on the GPU. Only the marks change during the drag.
    pub fn refresh(&mut self, pixels: &RgbaImage, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Tool>) {
        self.fit(pixels, area, Look::of(cx).desktop.on(window).em(19.));
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        if let Some(old) = self.image.take() {
            cx.drop_image(old, Some(window));
        }
        if self.marks.is_empty() {
            return;
        }
        let (w, h) = (pixels.width() as f32, pixels.height() as f32);
        let scale = (self.room.size.width.as_f32() * window.scale_factor() / w).min(1.).min(1500. / w.max(h));
        let mut overlay = RgbaImage::new((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        self.paint(&mut overlay, scale);
        self.image = Some(drawable(overlay));
    }
}

impl Tool {
    fn edit_drag(&mut self, at: Point<Pixels>, start: bool, end: bool, cx: &mut Context<Self>) {
        let Some(shot) = self.shots.first_mut() else { return };
        let Some(ed) = self.editor.as_mut() else { return };
        let p = ed.pos(at, &shot.pixels);
        if start {
            if !ed.room.contains(&at) {
                return;
            }
            ed.redo.clear();
            ed.marks.push(Mark { brush: ed.brush, color: ed.color, points: vec![p] });
            ed.drawing = true;
        } else if ed.drawing
            && let Some(mark) = ed.marks.last_mut()
        {
            if !matches!(mark.brush, Pen | Highlight) {
                mark.points.truncate(1);
            }
            if mark.points.last() != Some(&p) {
                mark.points.push(p);
            }
            ed.drawing = !end;
        } else {
            return;
        }
        ed.dirty = true;
        cx.notify();
    }

    fn edit_action(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else { return };
        match key {
            "escape" => self.finish(false, cx),
            "enter" | "return" => self.finish(true, cx),
            "undo" | "redo" => {
                ed.history(key == "redo");
                ed.dirty = true;
            }
            _ => {
                if let Some((brush, _, _)) = TOOLS.iter().find(|t| t.2 == key) {
                    ed.brush = *brush;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn editing(
        focus: &dwerg_ui::gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
        ed: &Editor,
        base: Arc<RenderImage>,
    ) -> impl IntoElement + use<> {
        let style = Look::of(cx).desktop.on(window);
        let ink = style.shell.on_osd;
        let row = |id| style.row().id(id).max_w_full().overflow_x_scroll().gap(px(3.));
        let button = |key: &'static str, label: &'static str, active: bool| {
            let item = style
                .text(div(), Type::Title)
                .id(label)
                .flex_none()
                .whitespace_nowrap()
                .role(Role::Button)
                .aria_label(label)
                .px(px(9.))
                .py(px(6.))
                .rounded(px(18.))
                .child(label)
                .on_click(cx.listener(move |tool, _, _, cx| tool.edit_action(key, cx)));
            if active {
                item.bg(style.shell.accent[0]).text_color(style.shell.on_accent)
            } else {
                item.hover(|s| s.bg(ink.opacity(0.15)))
            }
        };
        let mut tools = row("edit-tools");
        for (brush, label, key) in TOOLS {
            tools = tools.child(button(key, label, brush == ed.brush));
        }
        let mut actions = row("edit-actions").child(button("undo", "Undo", false)).child(button("redo", "Redo", false));
        for (i, color) in COLORS.into_iter().enumerate() {
            actions = actions.child(
                div()
                    .id(("ink", i))
                    .flex_none()
                    .role(Role::Button)
                    .aria_label(["Red", "Yellow", "Green", "Blue", "White"][i])
                    .size(px(24.))
                    .rounded_full()
                    .border_2()
                    .border_color(if ed.color == color { ink } else { ink.opacity(0.) })
                    .p(px(2.))
                    .child(div().rounded_full().size_full().bg(rgb(color)))
                    .on_click(cx.listener(move |tool, _, _, cx| {
                        if let Some(ed) = tool.editor.as_mut() {
                            ed.color = color;
                            cx.notify();
                        }
                    })),
            );
        }
        actions = actions.child(button("escape", "Cancel", false)).child(button("enter", "Save & Copy", true));
        let bar = div()
            .occlude()
            .max_w_full()
            .flex()
            .flex_col()
            .items_center()
            .p(px(6.))
            .gap(px(4.))
            .rounded(px(22.))
            .bg(style.shell.osd)
            .text_color(ink)
            .shadow_lg()
            .child(tools)
            .child(actions);
        let finish = |tool: &mut Self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
            tool.edit_drag(e.position, false, true, cx);
        };
        let canvas = div()
            .id("edit-canvas")
            .relative()
            .size_full()
            .cursor_crosshair()
            .children(std::iter::once(base).chain(ed.image.clone()).map(|image| {
                img(image)
                    .absolute()
                    .left(ed.room.left())
                    .top(ed.room.top())
                    .w(ed.room.size.width)
                    .h(ed.room.size.height)
            }))
            .child(super::touches(cx, |tool, e, cx| {
                let (begins, ends) = (e.phase == TouchPhase::Started, e.phase != TouchPhase::Moved);
                tool.edit_drag(e.position, begins, ends && !begins, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|tool, e: &MouseDownEvent, _, cx| tool.edit_drag(e.position, true, false, cx)),
            )
            .on_mouse_move(cx.listener(|tool, e: &MouseMoveEvent, _, cx| tool.edit_drag(e.position, false, false, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(finish))
            .on_mouse_up_out(MouseButton::Left, cx.listener(finish));
        div()
            .id("edit-screenshot")
            .role(Role::Dialog)
            .aria_label("Edit Screenshot")
            .size_full()
            .relative()
            .bg(rgb(0x171719))
            .track_focus(focus)
            .on_key_down(cx.listener(|tool, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                let key = if k.key == "z" && (k.modifiers.control || k.modifiers.platform) {
                    if k.modifiers.shift { "redo" } else { "undo" }
                } else {
                    k.key.as_str()
                };
                tool.edit_action(key, cx);
                cx.stop_propagation();
            }))
            .child(canvas)
            .child(div().absolute().bottom(px(12.)).left_0().right_0().flex().justify_center().child(bar))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_ui::gpui::size;

    #[test]
    fn large_text_leaves_the_bottom_of_the_image_clear() {
        let mut ed = Editor::new();
        let pixels = RgbaImage::new(1200, 800);
        ed.fit(&pixels, Bounds { origin: Point::default(), size: size(px(1200.), px(800.)) }, px(57.));
        assert!(ed.room.bottom() < px(634.));
        assert_eq!(ed.pos(ed.room.bottom_right(), &pixels), (1200., 800.));
    }

    #[test]
    fn history_replays_each_tool_on_the_original_pixels() {
        let base = RgbaImage::from_pixel(100, 100, image::Rgba([30, 40, 50, 255]));
        let area = Bounds { origin: Point::default(), size: size(px(640.), px(480.)) };
        for (brush, _, _) in TOOLS {
            let mut ed = Editor::new();
            ed.fit(&base, area, px(19.));
            ed.marks.push(Mark { brush, color: COLORS[0], points: vec![(10., 10.), (85., 85.)] });
            let draw = |ed: &Editor| {
                let mut image = base.clone();
                ed.paint(&mut image, 1.);
                image
            };
            let first = draw(&ed);
            assert!(first != base);
            ed.history(false);
            assert!(draw(&ed) == base);
            ed.history(true);
            assert!(draw(&ed) == first);
        }
    }
}

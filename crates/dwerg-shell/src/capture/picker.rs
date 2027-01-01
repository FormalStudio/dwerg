//! Only Window mode may reveal a frozen window above the rest of the desktop.
use super::{Frozen, Mode, Tool, crop};
use crate::look::Look;
use dwerg_ui::gpui::prelude::FluentBuilder as _;
use dwerg_ui::{
    gpui::{
        Bounds, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
        MouseUpEvent, ParentElement, Pixels, Point, Render, Role, StatefulInteractiveElement, Styled, TouchDragEvent,
        TouchPhase, Window, div, img, px, rgba,
    },
    style::Type,
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

impl Frozen {
    fn choose(&mut self, mode: Mode) {
        self.request.mode = mode;
        self.start = None;
        self.pointer = None;
        self.selected = None;
    }

    fn drag(&self) -> Option<Bounds<Pixels>> {
        let (start, at) = (self.start?, self.pointer?);
        let rect = Bounds::from_corners(start.min(&at), start.max(&at));
        (self.request.mode == Mode::Select
            && rect.size.width.max(rect.size.height) > px(4.)
            && rect.size.width > px(0.)
            && rect.size.height > px(0.))
        .then(|| rect.intersect(&self.request.room))
    }

    pub(super) fn window(&self) -> Option<(u32, Bounds<Pixels>)> {
        if self.request.mode != Mode::Window {
            return None;
        }
        if let Some(index) = self.selected {
            return self.request.targets.get(index).copied();
        }
        match self.pointer {
            Some(at) => self.request.targets.iter().find(|(_, rect)| rect.contains(&at)).copied(),
            None => self.request.targets.iter().find(|(id, _)| self.windows.contains_key(id)).copied(),
        }
    }

    pub(super) fn selection(&self) -> Option<Bounds<Pixels>> {
        let room = self.request.room;
        if let Some((id, rect)) = self.window() {
            return self.windows.contains_key(&id).then(|| rect.intersect(&room));
        }
        match self.request.mode {
            Mode::Screen => Some(room),
            Mode::Select | Mode::Record => self.drag(),
            Mode::Window => None,
        }
    }
}

impl Tool {
    fn activate(&mut self, output: u32, cx: &mut Context<Self>) -> Option<&mut Frozen> {
        if self.closing || self.editor.is_some() {
            return None;
        }
        let active = self.shots.first()?;
        if active.request.output != output {
            if active.start.is_some() {
                return None;
            }
            let mode = active.request.mode;
            let index = self.shots.iter().position(|shot| shot.request.output == output)?;
            self.shots.swap(0, index);
            self.shots[0].choose(mode);
            cx.notify();
        }
        self.shots.first_mut()
    }

    fn press(&mut self, output: u32, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(shot) = self.activate(output, cx) {
            shot.start = Some(at);
            shot.pointer = shot.start;
            shot.selected = None;
            cx.notify();
        }
    }

    fn moved(&mut self, output: u32, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(shot) = self.activate(output, cx) else { return };
        // Moving a crosshair over a frozen desktop needs no redraw.
        if shot.request.mode != Mode::Window && shot.start.is_none() {
            return;
        }
        let before = shot.window();
        shot.pointer = Some(at);
        shot.selected = None;
        if shot.start.is_some() || before != shot.window() {
            cx.notify();
        }
    }

    fn release(&mut self, output: u32, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(shot) = self.shots.first_mut()
            && shot.request.output == output
            && shot.start.is_some()
        {
            shot.pointer = Some(at);
            if shot.selection().is_some() {
                self.finish(true, cx);
            } else {
                shot.start = None;
                cx.notify();
            }
        }
    }

    fn touch(&mut self, output: u32, event: &TouchDragEvent, cx: &mut Context<Self>) {
        let at = event.position;
        match event.phase {
            TouchPhase::Started => self.press(output, at, cx),
            TouchPhase::Moved => self.moved(output, at, cx),
            TouchPhase::Ended => self.release(output, at, cx),
            TouchPhase::Cancelled => {
                if let Some(shot) = self.shots.first_mut() {
                    shot.start = None;
                    cx.notify();
                }
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "3" && self.shots.iter().all(|shot| shot.windows.is_empty()) {
            return;
        }
        let Some(shot) = self.shots.first_mut() else { return };
        match key {
            key @ ("1" | "2" | "3") => {
                shot.choose(match key {
                    "1" => Mode::Screen,
                    "2" => Mode::Select,
                    _ => Mode::Window,
                });
                cx.notify();
            }
            "s" | "m" if self.video && shot.start.is_none() => {
                self.audio.toggle(event.keystroke.key == "m");
                cx.notify();
            }
            "r" => {
                self.video = !self.video;
                self.annotate = false;
                cx.notify();
            }
            "e" => {
                self.video = false;
                self.annotate = !self.annotate;
                cx.notify();
            }
            "escape" => self.finish(false, cx),
            "enter" | "return" => {
                // Enter without a drag is the keyboard shortcut for the whole display.
                if shot.request.mode == Mode::Select && shot.start.is_none() {
                    shot.choose(Mode::Screen);
                }
                self.finish(true, cx);
            }
            "tab" | "right" | "down" | "left" | "up" => {
                let back = event.keystroke.modifiers.shift || matches!(event.keystroke.key.as_str(), "left" | "up");
                let count = shot.request.targets.len();
                if !shot.windows.is_empty() {
                    shot.start = None;
                    shot.request.mode = Mode::Window;
                    let first = shot.selected.map_or(if back { count - 1 } else { 0 }, |i| {
                        if back { (i + count - 1) % count } else { (i + 1) % count }
                    });
                    shot.selected = (0..count)
                        .map(|k| if back { (first + count - k) % count } else { (first + k) % count })
                        .find(|i| shot.windows.contains_key(&shot.request.targets[*i].0));
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Tool {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.closing {
            return div().into_any_element();
        }
        // The first render of each window precedes open_surface returning its handle.
        let Some(index) = self
            .shots
            .iter()
            .position(|shot| shot.surface.as_ref().is_none_or(|surface| surface.window() == window.window_handle()))
        else {
            return div().into_any_element();
        };
        let shot = &self.shots[index];
        let output = shot.request.output;
        if let Some(ed) = &mut self.editor {
            ed.refresh(&shot.pixels, shot.request.room, window, cx);
            return Self::editing(&self.focus, window, cx, ed, shot.preview.clone()).into_any_element();
        }
        let style = Look::of(cx).desktop.on(window);
        let ink = style.shell.on_osd;
        let panel = style.shell.osd;
        let release = move |tool: &mut Self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
            tool.release(output, event.position, cx);
        };
        let mut canvas = div()
            .id("capture-canvas")
            .size_full()
            .relative()
            .child(img(shot.preview.clone()).size_full())
            .child(super::touches(cx, move |tool, event, cx| tool.touch(output, event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |tool, event: &MouseDownEvent, _, cx| tool.press(output, event.position, cx)),
            )
            .on_mouse_move(
                cx.listener(move |tool, event: &MouseMoveEvent, _, cx| tool.moved(output, event.position, cx)),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release));
        let dialog = div()
            .id("screenshot")
            .role(Role::Dialog)
            .aria_label("Take Screenshot")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|tool, event, _, cx| tool.key(event, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|tool, _, _, cx| tool.finish(false, cx)));
        canvas = if self.shots[0].request.mode == Mode::Select {
            canvas.cursor_crosshair()
        } else {
            canvas.cursor_default()
        };
        if index != 0 {
            return dialog.child(canvas).into_any_element();
        }
        let room = shot.request.room;
        if let Some((id, rect)) = shot.window()
            && let Some(image) = shot.windows.get(&id)
        {
            canvas = canvas.child(
                img(image.clone()).absolute().left(rect.left()).top(rect.top()).w(rect.size.width).h(rect.size.height),
            );
        }
        if shot.window().is_some() && shot.selection().is_none() {
            let hint = "Window unavailable";
            let chip = style
                .text(div(), Type::Title)
                .rounded(px(12.))
                .px(px(14.))
                .py(px(8.))
                .bg(panel)
                .text_color(ink)
                .child(hint);
            canvas =
                canvas.child(div().absolute().bottom(px(94.)).left_0().right_0().flex().justify_center().child(chip));
        }
        if let Some(rect) = shot.selection()
            && rect != room
        {
            let [_, _, w, h] = crop(rect, room, shot.pixels.dimensions());
            // GPUI rounds absolute offsets and lengths separately. Share snapped edges so the
            // four pieces of shade never overlap or leave a bright row beside the crosshair.
            let scale = window.scale_factor();
            let snap = |p: Pixels| px((p.as_f32() * scale).round() / scale);
            let rect = Bounds::from_corners(rect.origin.map(snap), rect.bottom_right().map(snap));
            let room = room.map(snap);
            let black = rgba(0x00000066);
            for (x, y, w, h) in [
                (px(0.), px(0.), room.size.width, rect.top()),
                (px(0.), rect.bottom(), room.size.width, room.size.height - rect.bottom()),
                (px(0.), rect.top(), rect.left(), rect.size.height),
                (rect.right(), rect.top(), room.size.width - rect.right(), rect.size.height),
            ] {
                canvas = canvas.child(div().absolute().left(x).top(y).w(w).h(h).bg(black));
            }
            let (w, h) = shot.window().and_then(|(id, _)| shot.windows.get(&id)).map_or((w, h), |image| {
                let size = image.size(0);
                (size.width.into(), size.height.into())
            });
            let dimensions = format!("{w} × {h}").into();
            let width = style.text_width(&dimensions, Type::Number, window) + px(22.);
            let height = style.em(15.) + px(12.);
            let gap = px(8.);
            let left = (rect.center().x - width / 2.).clamp(gap, (room.size.width - width - gap).max(gap));
            let top = if rect.top() >= height + gap * 2. {
                rect.top() - height - gap
            } else if room.size.height - rect.bottom() >= height + gap * 2. {
                rect.bottom() + gap
            } else {
                rect.top() + gap
            };
            let chip = style
                .text(div(), Type::Number)
                .absolute()
                .left(left)
                .top(top)
                .rounded(height / 2.)
                .px(px(11.))
                .py(px(6.))
                .shadow_sm()
                .bg(panel)
                .text_color(ink)
                .child(dimensions);
            canvas = canvas
                .child(
                    div()
                        .absolute()
                        .left(rect.left())
                        .top(rect.top())
                        .w(rect.size.width)
                        .h(rect.size.height)
                        .border_1()
                        .border_color(ink),
                )
                .child(chip);
        }
        let modes = [
            (Some(Mode::Screen), "Screen", Glyph::symbolic(Icon::Image, "video-display-symbolic")),
            (Some(Mode::Select), "Selection", Glyph::symbolic(Icon::Square, "edit-select-all-symbolic")),
            (Some(Mode::Window), "Window", Glyph::of(Icon::AppWindow)),
            (None, "Record", Glyph::of(Icon::Video)),
            (None, "Annotate", Glyph::of(Icon::SquarePen)),
            (None, "Cancel", Glyph::symbolic(Icon::X, "window-close-symbolic")),
        ];
        let labels = room.size.width >= style.em(460.) + px(250.);
        let height = if labels { style.em(19.) + px(19.) } else { px(38.) };
        let mut bar = style
            .row()
            .occlude()
            .gap(px(4.))
            .p(px(6.))
            .bg(panel)
            .text_color(ink)
            .border_1()
            .border_color(ink.opacity(0.14))
            .rounded(height / 2. + px(7.))
            .shadow_lg();
        for (mode, label, icon) in modes {
            if mode == Some(Mode::Window) && self.shots.iter().all(|shot| shot.windows.is_empty()) {
                continue;
            }
            let record = label == "Record";
            let annotate = label == "Annotate";
            if record {
                bar = bar.child(div().mx(px(3.)).w(px(1.)).h(px(20.)).bg(ink.opacity(0.2)));
            }
            let active = mode == Some(shot.request.mode) || (annotate && self.annotate) || (record && self.video);
            let fg = if active { style.shell.on_accent } else { ink };
            let mut button = style
                .row()
                .id(label)
                .role(if mode.is_some() { Role::RadioButton } else { Role::Button })
                .aria_label(label)
                .text_color(fg)
                .cursor_default()
                .justify_center()
                .h(height)
                .gap(px(7.))
                .rounded(height / 2.)
                .child(glyph(icon, px(18.), fg, STROKE))
                .on_click(cx.listener(move |tool, _, _, cx| {
                    if record {
                        tool.video = !tool.video;
                        tool.annotate = false;
                        cx.notify();
                    } else if annotate {
                        tool.video = false;
                        tool.annotate = !tool.annotate;
                        cx.notify();
                    } else if let Some(mode) = mode {
                        if let Some(shot) = tool.shots.first_mut() {
                            shot.choose(mode);
                            cx.notify();
                        }
                    } else {
                        tool.finish(false, cx);
                    }
                }));
            if mode.is_some() || annotate || record {
                button = button.aria_toggled(active.into());
            }
            button = if active {
                button.bg(style.shell.accent[0])
            } else {
                button.hover(|s| s.bg(ink.opacity(0.12))).active(|s| s.bg(ink.opacity(0.2)))
            };
            button = if (mode.is_some() || annotate || record) && labels {
                button.px(px(12.)).child(style.text(div(), Type::Title).child(label))
            } else {
                button.w(height)
            };
            bar = bar.child(button);
        }
        let mut toolbar =
            div().absolute().bottom(px(32.)).left_0().right_0().flex().flex_col().items_center().gap(px(8.));
        if self.video {
            let mut audio =
                style.row().occlude().gap(px(4.)).p(px(6.)).bg(panel).rounded(height / 2. + px(7.)).shadow_lg();
            for (mic, label, icon, active) in [
                (false, "System Audio", Icon::Volume2, self.audio.system),
                (true, "Microphone", Icon::MicVocal, self.audio.mic),
            ] {
                let fg = if active { style.shell.on_accent } else { ink };
                let button = style
                    .row()
                    .id(label)
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_toggled(active.into())
                    .h(height)
                    .px(px(12.))
                    .rounded(height / 2.)
                    .gap(px(7.))
                    .text_color(fg)
                    .child(glyph(Glyph::of(icon), px(18.), fg, STROKE))
                    .when(room.size.width >= style.em(230.) + px(120.), |b| {
                        b.child(style.text(div(), Type::Title).child(label))
                    })
                    .on_click(cx.listener(move |tool, _, _, cx| {
                        tool.audio.toggle(mic);
                        cx.notify();
                    }));
                audio = audio.child(if active {
                    button.bg(style.shell.accent[0])
                } else {
                    button.hover(|b| b.bg(ink.opacity(0.12)))
                });
            }
            toolbar = toolbar.child(audio);
        }
        let toolbar = toolbar.child(bar);
        dialog.child(canvas).children(shot.start.is_none().then_some(toolbar)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_ui::gpui::{DisplayId, point, size};

    #[test]
    fn a_missing_window_blocks_the_window_below_and_the_desktop() {
        let room = Bounds { origin: point(px(0.), px(0.)), size: size(px(100.), px(100.)) };
        let pixels = image::RgbaImage::new(100, 100);
        let preview = super::super::drawable(pixels.clone());
        let mut shot = Frozen {
            surface: None,
            request: super::super::Request {
                serial: None,
                display: DisplayId::from(1),
                output: 1,
                name: "test".into(),
                room,
                mode: Mode::Window,
                targets: vec![(1, room), (2, room)],
            },
            pixels,
            windows: [(2, preview.clone())].into_iter().collect(),
            preview,
            start: None,
            pointer: Some(point(px(30.), px(30.))),
            selected: None,
        };
        assert_eq!(shot.selection(), None);
        shot.choose(Mode::Select);
        shot.pointer = Some(point(px(30.), px(30.)));
        assert_eq!(shot.window(), None);
        assert_eq!(shot.selection(), None);
        shot.start = shot.pointer;
        assert_eq!(shot.selection(), None);
        shot.start = Some(point(px(10.), px(10.)));
        assert_eq!(shot.selection().map(|rect| rect.size), Some(size(px(20.), px(20.))));
        shot.choose(Mode::Screen);
        assert_eq!(shot.selection(), Some(room));
    }
}

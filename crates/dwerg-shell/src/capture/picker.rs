//! Click a window or the desktop, or drag an area, without choosing a tool first.
use super::{Frozen, Mode, Tool, crop};
use crate::look::Look;
use dwerg_ui::{
    gpui::{
        Bounds, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
        MouseUpEvent, ParentElement, Pixels, Render, Role, StatefulInteractiveElement, Styled, Window, div, img, px,
        rgba,
    },
    style::Type,
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

impl Frozen {
    fn choose(&mut self, mode: Mode) {
        if mode == Mode::Window && self.windows.is_empty() {
            return;
        }
        self.request.mode = mode;
        self.start = None;
        self.pointer = None;
        self.selected = None;
    }

    fn drag(&self) -> Option<Bounds<Pixels>> {
        let (start, at) = (self.start?, self.pointer?);
        let rect = Bounds::from_corners(start.min(&at), start.max(&at));
        (self.request.mode == Mode::Select && rect.size.width.max(rect.size.height) > px(4.))
            .then(|| rect.intersect(&self.request.room))
    }

    pub(super) fn window(&self) -> Option<(u32, Bounds<Pixels>)> {
        if self.request.mode == Mode::Screen || self.drag().is_some() {
            return None;
        }
        if let Some(index) = self.selected {
            return self.request.targets.get(index).copied();
        }
        match self.pointer {
            Some(at) => self.request.targets.iter().find(|(_, rect)| rect.contains(&at)).copied(),
            None if self.request.mode == Mode::Window => {
                self.request.targets.iter().find(|(id, _)| self.windows.contains_key(id)).copied()
            }
            _ => None,
        }
    }

    pub(super) fn selection(&self) -> Option<Bounds<Pixels>> {
        let room = self.request.room;
        if let Some((id, rect)) = self.window() {
            return self.windows.contains_key(&id).then(|| rect.intersect(&room));
        }
        self.drag().or_else(|| (self.request.mode != Mode::Window).then_some(room))
    }
}

impl Tool {
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(shot) = self.shot.as_mut() else { return };
        match event.keystroke.key.as_str() {
            key @ ("1" | "2" | "3") => {
                shot.choose(match key {
                    "1" => Mode::Screen,
                    "2" => Mode::Select,
                    _ => Mode::Window,
                });
                cx.notify();
            }
            "escape" => self.finish(false, cx),
            "enter" | "return" => self.finish(true, cx),
            "tab" | "right" | "down" | "left" | "up" => {
                let back = event.keystroke.modifiers.shift || matches!(event.keystroke.key.as_str(), "left" | "up");
                let count = shot.request.targets.len();
                if !shot.windows.is_empty() {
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
        let Some(shot) = &self.shot else { return div().into_any_element() };
        let style = Look::of(cx).desktop.on(window);
        let ink = style.shell.on_osd;
        let panel = style.shell.osd;
        let mut canvas = div()
            .id("capture-canvas")
            .size_full()
            .relative()
            .cursor_crosshair()
            .child(img(shot.preview.clone()).size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|tool, event: &MouseDownEvent, _, cx| {
                    if let Some(shot) = &mut tool.shot {
                        shot.start = Some(event.position);
                        shot.pointer = shot.start;
                        shot.selected = None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|tool, event: &MouseMoveEvent, _, cx| {
                if let Some(shot) = &mut tool.shot {
                    shot.pointer = Some(event.position);
                    shot.selected = None;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|tool, event: &MouseUpEvent, _, cx| {
                    if let Some(shot) = &mut tool.shot
                        && shot.start.is_some()
                    {
                        shot.pointer = Some(event.position);
                        if shot.selection().is_some() {
                            tool.finish(true, cx);
                        } else {
                            shot.start = None;
                            cx.notify();
                        }
                    }
                }),
            );
        let room = shot.request.room;
        if let Some((id, rect)) = shot.window()
            && let Some(image) = shot.windows.get(&id)
        {
            canvas = canvas.child(
                img(image.clone()).absolute().left(rect.left()).top(rect.top()).w(rect.size.width).h(rect.size.height),
            );
        }
        if shot.window().is_some() && shot.selection().is_none() {
            let hint = if shot.request.mode == Mode::Window {
                "Window unavailable"
            } else {
                "Window unavailable. Drag to select an area."
            };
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
            let black = rgba(0x00000066);
            for (x, y, w, h) in [
                (px(0.), px(0.), room.size.width, rect.top()),
                (px(0.), rect.bottom(), room.size.width, room.size.height - rect.bottom()),
                (px(0.), rect.top(), rect.left(), rect.size.height),
                (rect.right(), rect.top(), room.size.width - rect.right(), rect.size.height),
            ] {
                canvas = canvas.child(div().absolute().left(x).top(y).w(w).h(h).bg(black));
            }
            let [_, _, w, h] = crop(rect, room, shot.pixels.dimensions());
            let (w, h) = shot.window().and_then(|(id, _)| shot.windows.get(&id)).map_or((w, h), |image| {
                let size = image.size(0);
                (size.width.into(), size.height.into())
            });
            let chip = style
                .text(div(), Type::Title)
                .absolute()
                .left(rect.left().min((room.size.width - px(128.)).max(px(0.))))
                .top((rect.top() - px(34.)).max(px(6.)))
                .rounded(px(9.))
                .px(px(10.))
                .py(px(5.))
                .bg(panel)
                .text_color(ink)
                .child(format!("{w} × {h}"));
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
            (Some(Mode::Screen), "Screen", Icon::Image, "video-display-symbolic"),
            (Some(Mode::Select), "Selection", Icon::LocateFixed, "selection-mode-symbolic"),
            (Some(Mode::Window), "Window", Icon::AppWindow, "window-new-symbolic"),
            (None, "Cancel", Icon::X, "window-close-symbolic"),
        ];
        let mut bar =
            div().occlude().flex().gap(px(4.)).p(px(6.)).bg(panel).text_color(ink).rounded(px(24.)).shadow_lg();
        for (mode, label, icon, symbol) in modes {
            if mode == Some(Mode::Window) && shot.windows.is_empty() {
                continue;
            }
            let active = mode == Some(shot.request.mode);
            let mut button = div()
                .id(label)
                .role(Role::Button)
                .aria_label(label)
                .cursor_default()
                .flex()
                .items_center()
                .justify_center()
                .h(px(38.))
                .px(px(12.))
                .gap(px(7.))
                .rounded(px(19.))
                .hover(|s| s.bg(ink.opacity(0.14)))
                .child(glyph(Glyph::symbolic(icon, symbol), px(18.), ink, STROKE))
                .on_click(cx.listener(move |tool, _, _, cx| {
                    if let Some(mode) = mode {
                        if let Some(shot) = &mut tool.shot {
                            shot.choose(mode);
                            cx.notify();
                        }
                    } else {
                        tool.finish(false, cx);
                    }
                }));
            if active {
                button = button.bg(ink.opacity(0.22));
            }
            if mode.is_some() && room.size.width >= px(460.) {
                button = button.child(style.text(div(), Type::Title).child(label));
            }
            bar = bar.child(button);
        }
        let toolbar = div().absolute().bottom(px(32.)).left_0().right_0().flex().justify_center().child(bar);
        div()
            .id("screenshot")
            .role(Role::Dialog)
            .aria_label("Take Screenshot")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|tool, event, _, cx| tool.key(event, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|tool, _, _, cx| tool.finish(false, cx)))
            .child(canvas)
            .children(shot.start.is_none().then_some(toolbar))
            .into_any_element()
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
            request: super::super::Request {
                display: DisplayId::from(1),
                output: 1,
                name: "test".into(),
                room,
                mode: Mode::Select,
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
        shot.start = Some(point(px(10.), px(10.)));
        assert_eq!(shot.selection().map(|rect| rect.size), Some(size(px(20.), px(20.))));
        shot.choose(Mode::Screen);
        assert_eq!(shot.selection(), Some(room));
    }
}

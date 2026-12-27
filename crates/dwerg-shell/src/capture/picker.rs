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
    pub(super) fn selection(&self) -> Option<Bounds<Pixels>> {
        let room = self.request.room;
        if self.request.mode == Mode::Screen {
            return Some(room);
        }
        if let Some(target) = self.selected {
            return self.request.targets.get(target).copied();
        }
        let Some(at) = self.pointer else {
            return if self.request.mode == Mode::Window { self.request.targets.first().copied() } else { Some(room) };
        };
        if let Some(start) = self.start
            && self.request.mode == Mode::Select
        {
            let rect = Bounds::from_corners(start.min(&at), start.max(&at));
            if rect.size.width.max(rect.size.height) > px(4.) {
                return Some(rect.intersect(&room));
            }
        }
        let window = self.request.targets.iter().find(|r| r.contains(&at)).copied();
        window.or_else(|| (self.request.mode == Mode::Select).then_some(room))
    }
}

impl Tool {
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(shot) = self.shot.as_mut() else { return };
        match event.keystroke.key.as_str() {
            "escape" => self.finish(false, cx),
            "enter" | "return" => self.finish(true, cx),
            "tab" | "right" | "down" | "left" | "up" => {
                let back = event.keystroke.modifiers.shift || matches!(event.keystroke.key.as_str(), "left" | "up");
                let count = shot.request.targets.len();
                if count > 0 {
                    shot.request.mode = Mode::Window;
                    shot.selected = Some(match shot.selected {
                        None if back => count - 1,
                        None => 0,
                        Some(i) if back => (i + count - 1) % count,
                        Some(i) => (i + 1) % count,
                    });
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
        let mut bar = div().flex().gap(px(4.)).p(px(6.)).bg(panel).text_color(ink).rounded(px(24.)).shadow_lg();
        for (mode, label, icon, symbol) in modes {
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
                            shot.request.mode = mode;
                            shot.start = None;
                            shot.pointer = None;
                            shot.selected = None;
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

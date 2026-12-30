use std::time::Duration;

use dwerg_settings::Keyboard;
use dwerg_ui::gpui::{
    ClickEvent, Context, DispatchPhase, Div, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Role, SharedString, StatefulInteractiveElement,
    Styled, Task, TouchDragEvent, TouchPhase, Window, canvas, div, prelude::FluentBuilder, px,
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

use super::keys::{Device, Key, Layout, Shift};
use crate::{look::Look, model::Desktop, surface};

const HOLD: Duration = Duration::from_millis(410);
const INSET: f32 = 8.;

#[derive(Clone, Copy)]
struct Cap {
    key: Key,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Cap {
    fn contains(self, at: Point<Pixels>) -> bool {
        (px(self.x)..px(self.x + self.w)).contains(&at.x) && (px(self.y)..px(self.y + self.h)).contains(&at.y)
    }

    fn place(self) -> Div {
        div()
            .absolute()
            .left(px(self.x + 3.))
            .top(px(self.y + 3.))
            .w(px(self.w - 6.))
            .h(px(self.h - 6.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.))
    }
}

struct Press {
    cap: Cap,
    more: Vec<Cap>,
    chosen: Option<Key>,
    repeated: bool,
    _timer: Task<()>,
}

impl dwerg_ui::gpui::EventEmitter<Key> for Board {}

pub(crate) struct Board {
    pub surface: Option<surface::Surface>,
    session: Option<(Entity<Desktop>, Device)>,
    offset: Point<Pixels>,
    page: usize,
    layout: Layout,
    shift: Shift,
    symbols: bool,
    caps: Vec<Cap>,
    width: f32,
    press: Option<Press>,
    private: bool,
    many: bool,
}

impl Board {
    pub(super) fn new(
        desktop: Entity<Desktop>,
        device: Device,
        settings: &Keyboard,
        at: usize,
        private: bool,
        many: bool,
    ) -> Self {
        let mut board = Self::local(settings, at, many);
        board.session = Some((desktop, device));
        board.private = private;
        board
    }

    pub(crate) fn local(settings: &Keyboard, at: usize, many: bool) -> Self {
        Self {
            surface: None,
            session: None,
            offset: Point::default(),
            page: 0,
            layout: Layout::new(settings, at),
            shift: Shift::Off,
            symbols: false,
            caps: Vec::new(),
            width: 0.,
            press: None,
            private: true,
            many,
        }
    }

    fn arrange(&mut self, width: f32, height: f32) {
        self.width = width;
        self.caps.clear();
        let rows = if self.symbols { self.layout.symbols(self.page) } else { self.layout.rows(self.shift, false) };
        let width = width - 2. * INSET;
        let h = (height - 2. * INSET) / 4.;
        let unit = width / (rows[0].len().max(rows[1].len()).max(10) as f32);
        for (i, row) in rows.into_iter().enumerate() {
            let count = row.len() as f32;
            let controls = 2.;
            let mut x = INSET + if i < 2 { (width - count * unit) / 2. } else { 0. };
            for key in row {
                let w = match (i, key) {
                    (3, Key::Letter(' ')) => width * 0.32,
                    (3, Key::Symbols | Key::Return) => width * 0.115,
                    (3, _) => width * 0.09,
                    (2, Key::Shift | Key::More | Key::Erase) => {
                        (width - (count - controls) * unit).max(unit * controls) / controls
                    }
                    (2, _) => unit.min((width - controls * unit) / (count - controls)),
                    _ => unit,
                };
                self.caps.push(Cap { key, x, y: INSET + i as f32 * h, w, h });
                x += w;
            }
        }
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let at = at - self.offset;
        let Some(cap) = self.caps.iter().copied().find(|c| c.contains(at)) else { return };
        let timer = cx.spawn(async move |board, cx| {
            cx.background_executor().timer(HOLD).await;
            if cap.key == Key::Erase {
                loop {
                    let repeat = board.update(cx, |board, cx| {
                        let Some(press) = &mut board.press else { return false };
                        if press.chosen != Some(Key::Erase) {
                            return false;
                        }
                        press.repeated = true;
                        board.tap(Key::Erase, cx);
                        true
                    });
                    if !repeat.unwrap_or(false) {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(55)).await;
                }
                return;
            }
            board
                .update(cx, |board, cx| {
                    let Some(press) = &mut board.press else { return };
                    let more = cap.key.alternatives();
                    if more.is_empty() || board.private {
                        return;
                    }
                    let w = 58_f32.min((board.width - 2. * INSET) / more.len() as f32);
                    let wide = w * more.len() as f32;
                    let start = (cap.x + (cap.w - wide) / 2.).clamp(8., (board.width - wide - 8.).max(8.));
                    press.more = more
                        .into_iter()
                        .enumerate()
                        .map(|(i, key)| Cap { key, x: start + i as f32 * w, y: cap.popup_y(), w, h: cap.h })
                        .collect();
                    cx.notify();
                })
                .ok();
        });
        self.press = Some(Press { cap, more: Vec::new(), chosen: Some(cap.key), repeated: false, _timer: timer });
        cx.notify();
    }

    fn moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(press) = &mut self.press else { return };
        let at = at - self.offset;
        let key = press.more.iter().chain([&press.cap]).find(|c| c.contains(at)).map(|c| c.key);
        if key != press.chosen {
            press.chosen = key;
            cx.notify();
        }
    }

    fn release(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.moved(at, cx);
        if let Some(press) = self.press.take() {
            if let Some(key) = press.chosen.filter(|_| !press.repeated) {
                self.tap(key, cx);
            }
            cx.notify();
        }
    }

    fn tap(&mut self, key: Key, cx: &mut Context<Self>) {
        match key {
            Key::Shift => self.shift = self.shift.next(),
            Key::More => self.page = (self.page + 1) % self.layout.pages(),
            Key::Symbols => {
                self.page = 0;
                self.symbols = !self.symbols;
                self.shift = Shift::Off;
            }
            Key::Emoji if self.private => return,
            Key::Next if !self.many => return,
            _ => {
                if let Some((desktop, device)) = &mut self.session {
                    match key {
                        Key::Hide => self.surface.iter().for_each(surface::Surface::close),
                        Key::Emoji => desktop.read(cx).toggle("emoji"),
                        Key::Next => super::cycle(desktop, 1, cx),
                        _ => {
                            if let Err(error) = device.tap(&self.layout, key) {
                                tracing::warn!("cannot type: {error}");
                            }
                        }
                    }
                } else {
                    cx.emit(key);
                }
                if self.shift == Shift::Once {
                    self.shift = Shift::Off;
                }
            }
        }
        cx.notify();
    }

    fn label(&self, key: Key) -> (String, Option<Glyph>) {
        let icon = |name: &str, fallback, symbolic| (name.to_owned(), Some(Glyph::symbolic(fallback, symbolic)));
        match key {
            Key::Letter(' ') => ("Space".into(), None),
            Key::Letter(c @ ('\u{300}'..='\u{36f}' | '\u{94d}' | '\u{e47}'..='\u{e4e}')) => (format!("◌{c}"), None),
            Key::Letter(c) => (c.to_string(), None),
            Key::Shift if self.shift == Shift::Locked => icon("Caps Lock", Icon::Lock, "caps-lock-symbolic"),
            Key::Shift => ("Shift".into(), Some(Glyph::of(Icon::ArrowUp))),
            Key::Return => ("Enter".into(), None),
            Key::Erase => icon("Backspace", Icon::ArrowLeft, "edit-clear-symbolic"),
            Key::Next => ("Next Input Source".into(), Some(Glyph::of(Icon::Globe))),
            Key::More => (format!("{}/{}", self.page + 1, self.layout.pages()), None),
            Key::Hide => icon("Hide Keyboard", Icon::ChevronDown, "pan-down-symbolic"),
            Key::Emoji => icon("Emoji", Icon::Smile, "face-smile-symbolic"),
            Key::Symbols => (if self.symbols { "ABC" } else { "?123" }.into(), None),
        }
    }
}

impl Cap {
    fn popup_y(self) -> f32 {
        if self.y < self.h { self.y + self.h } else { self.y - self.h }
    }
}

pub(crate) fn board_height(height: Pixels) -> Pixels {
    (height * 0.4).clamp(px(196.), px(276.))
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let mut room = size;
        if self.session.is_none() {
            room.width = size.width.min(px(1000.));
            room.height = board_height(size.height);
            self.offset = dwerg_ui::gpui::point((size.width - room.width) / 2., size.height - room.height);
        }
        self.arrange(room.width.as_f32(), room.height.as_f32());
        let style = Look::of(cx).desktop.on(window);
        let s = &style.shell;
        let mut root = div()
            .id("keyboard")
            .role(Role::Toolbar)
            .aria_label("On-Screen Keyboard")
            .absolute()
            .left(self.offset.x)
            .top(self.offset.y)
            .w(room.width)
            .h(room.height)
            .bg(s.surface)
            .font_family(style.font())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|board, event: &MouseDownEvent, _, cx| board.press(event.position, cx)),
            )
            .on_mouse_move(cx.listener(|board, event: &MouseMoveEvent, _, cx| board.moved(event.position, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|board, event: &MouseUpEvent, _, cx| board.release(event.position, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|board, _, _, cx| {
                    board.press = None;
                    cx.notify();
                }),
            );
        let board = cx.weak_entity();
        root = root.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        board
                            .update(cx, |board, cx| match e.phase {
                                TouchPhase::Started => {
                                    board.press(e.position, cx);
                                    if board.press.is_some() {
                                        window.prevent_default();
                                    }
                                }
                                TouchPhase::Moved => board.moved(e.position, cx),
                                TouchPhase::Ended => board.release(e.position, cx),
                                TouchPhase::Cancelled => {
                                    board.press = None;
                                    cx.notify();
                                }
                            })
                            .ok();
                    });
                },
            )
            .absolute()
            .size_full(),
        );
        let text = style.em(21.).clamp(px(17.), px(30.));
        for (index, cap) in self.caps.iter().enumerate() {
            let key = cap.key;
            let (label, icon) = self.label(key);
            let held = self.press.as_ref().is_some_and(|p| p.chosen == Some(key));
            let on = key == Key::Shift && self.shift != Shift::Off;
            let special = !matches!(key, Key::Letter(_));
            let enabled = !(self.private && key == Key::Emoji || !self.many && key == Key::Next);
            let selected = on || key == Key::Return || held && !self.private;
            let color = if selected { s.on_accent } else { s.text };
            let bg = if selected {
                s.accent[0]
            } else if special {
                s.control[0]
            } else {
                s.card
            };
            let small = key == Key::Letter(' ') || special;
            let mut button = cap
                .place()
                .id(("key", index))
                .role(Role::Button)
                .aria_label(label.clone())
                .when(key == Key::Shift, |button| button.aria_selected(on))
                .when(!enabled, |button| button.aria_description("Unavailable").opacity(0.45))
                .border_1()
                .border_color(s.border)
                .bg(bg)
                .text_color(color)
                .text_size(if small { style.em(14.).min(px(18.)) } else { text })
                .on_click(cx.listener(move |board, event: &ClickEvent, _, cx| {
                    if enabled && matches!(event, ClickEvent::Keyboard(_)) {
                        board.tap(key, cx);
                    }
                }));
            button = if let Some(icon) = icon {
                button.child(glyph(icon, px(if key == Key::Shift { 26. } else { 21. }), color, STROKE))
            } else {
                button.child(SharedString::from(if key == Key::Letter(' ') { self.layout.name.clone() } else { label }))
            };
            root = root.child(button);
        }
        if let Some(press) = &self.press
            && !self.private
            && matches!(press.cap.key, Key::Letter(c) if c != ' ')
        {
            let cap = press.cap;
            let w = cap.w.min(62.);
            let first = Cap { x: cap.x + (cap.w - w) / 2., y: cap.popup_y(), w, ..cap };
            let list = if press.more.is_empty() { std::slice::from_ref(&first) } else { &press.more };
            let first = list[0];
            let tray =
                Cap { x: first.x - 4., y: first.y - 4., w: first.w * list.len() as f32 + 8., h: first.h + 8., ..first };
            root = root.child(tray.place().shadow_lg().bg(s.surface).border_1().border_color(s.border));
            for cap in list {
                let chosen = press.chosen == Some(cap.key);
                let pop = cap
                    .place()
                    .text_size(text)
                    .when(chosen, |pop| pop.bg(s.accent[0]))
                    .text_color(if chosen { s.on_accent } else { s.text })
                    .child(SharedString::from(self.label(cap.key).0));
                root = root.child(pop);
            }
        }
        root
    }
}

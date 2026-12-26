//! The card of a notification, which a banner and the list draw alike.

use std::{cell::RefCell, collections::HashMap, hash::Hash};

use dwerg_services::{calendar::Ago, clock::Moment, notices::Picture};
use dwerg_ui::{
    gpui::{
        AnyElement, App, Bounds, Context, Div, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
        ObjectFit, ParentElement, Pixels, Role as Name, SharedString, Stateful, StatefulInteractiveElement, Styled,
        StyledImage, Window, div, img, point, size,
    },
    message::MessagePaint,
    style::{Style, Type, all_of},
};
use nd_adwaita::{Fades, Glyph, button::STROKE, ease::OUT_QUAD, glyph};
use nd_icons::Icon;

use super::{Kept, Sender, icon};
use crate::{
    apps::one_line,
    held::{follow, held},
    icon::AppIcon,
    words,
};

// Lengths of GNOME's at a font of 11 pt, from the card's corner.
/// The card's corners.
pub const RADIUS: f32 = 16.;
/// The app's icon and the name beside it.
const APP: (f32, f32, f32) = (13., 16., 16.);
const APP_NAME: (f32, f32) = (35., 14.);
/// Between the name and the time, and the time's first line.
const TIME: (f32, f32) = (6., 17.);
/// A round button, from the other side, and how far the next one is from it.
const ROUND: (f32, f32, f32) = (10., 10., 28.);
const ROUND_STEP: f32 = 37.;
/// The title, and the text under it.
const TITLE: (f32, f32) = (13., 47.);
const TEXT: f32 = 70.;
const LINE: f32 = 19.;
/// The picture, and what is beside it then.
const PICTURE: f32 = 48.;
const BESIDE_PICTURE: f32 = 73.;
/// Under the text, and round the buttons of a notification.
const UNDER: f32 = 13.;
const BUTTON: f32 = 31.;
const ROUND_BUTTONS: f32 = 11.;
const ABOVE_BUTTONS: f32 = 10.;
const BETWEEN_BUTTONS: f32 = 8.;
const BUTTON_RADIUS: f32 = 9.;
/// How much there is of one that is expanded.
const LINES: usize = 6;
/// How long a button takes to its new colour.
const FADE: f64 = 0.15;

/// A part of a card that the pointer or the keyboard can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
    /// The card itself.
    Card,
    /// The button that puts it away.
    Close,
    /// The button that shows more of it, or less.
    Expand,
    /// A button of its app's.
    Button(usize),
}

/// A part of the card with this number, and which picture of that card it is in.
pub type Key = (u64, On, usize);

/// What the pointer and the keyboard do with some buttons.
pub struct Hands<K> {
    pub fades: Fades<K>,
    focus: RefCell<HashMap<K, FocusHandle>>,
}

impl<K> Default for Hands<K> {
    fn default() -> Self {
        Self { fades: Fades::default(), focus: RefCell::default() }
    }
}

impl<K: Copy + Eq + Hash> Hands<K> {
    /// The handle that one is focused by.
    pub fn focus(&self, key: K, cx: &App) -> FocusHandle {
        self.focus.borrow_mut().entry(key).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }

    /// The one that has the keyboard.
    pub fn focused(&self, window: &Window) -> Option<K> {
        self.focus.borrow().iter().find(|(_, handle)| handle.is_focused(window)).map(|(key, _)| *key)
    }

    /// Forgets those that are not there any more.
    pub fn keep(&self, there: impl Fn(&K) -> bool) {
        self.focus.borrow_mut().retain(|key, _| {
            let is_there = there(key);
            if !is_there {
                self.fades.forget(*key);
            }
            is_there
        });
    }

    /// The colour of a button that is on its way to `to`.
    pub fn fill(&self, key: K, to: Hsla, style: &Style, window: &Window) -> Hsla {
        let time = style.time();
        let (fill, moves) = self.fades.sample(key, to, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
        if moves {
            window.request_animation_frame();
        }
        fill
    }
}

/// A view with cards.
pub trait Cards: Sized + 'static {
    /// What the pointer does with them.
    fn fades(&mut self) -> &mut Fades<Key>;
    /// A part of one was pressed.
    fn press(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>);
}

/// A card, and how it is drawn now.
pub struct Card<'a> {
    pub kept: &'a Kept,
    pub sender: Sender,
    pub hands: &'a Hands<Key>,
    /// The time that it is.
    pub now: Moment,
    /// Whether all of it is shown.
    pub expanded: bool,
    /// Whether it has the button for that.
    pub expands: bool,
    /// How many are over it.
    pub depth: f32,
    /// How much it is dimmed, from 0 to 1.
    pub dim: f32,
    /// Which picture of the same card this is. The first one can have the keyboard.
    pub copy: usize,
    /// How much of what is on it can be seen, from 0 to 1.
    pub content: f32,
    /// Where the keyboard comes to it, among the cards.
    pub order: isize,
}

/// Where the text of a card begins and how wide it can be.
fn text(kept: &Kept, wide: Pixels, style: &Style) -> (Pixels, Pixels) {
    let left = style.em(if has_picture(kept) { BESIDE_PICTURE } else { TITLE.0 });
    (left, wide - left - style.em(TITLE.0))
}

fn has_picture(kept: &Kept) -> bool {
    kept.picture.is_some() || icon(own_picture(kept)).is_some()
}

/// A picture that is not only the icon of the app.
fn own_picture(kept: &Kept) -> Option<&Picture> {
    let named = |picture: &&Picture| matches!(picture, Picture::Icon(_));
    kept.notice.picture.as_ref().filter(named).or(kept.notice.app_icon.as_ref())
}

fn lines(kept: &Kept, wide: Pixels, expanded: bool, style: &Style, window: &Window) -> usize {
    let body = &kept.notice.body;
    if body.is_empty() {
        0
    } else if expanded {
        let high = style.text_height(&body.clone().into(), Type::Body, text(kept, wide, style).1, window);
        ((high / style.em(LINE)).round() as usize).clamp(1, LINES)
    } else {
        1
    }
}

/// How high a card of this width is.
pub fn height(kept: &Kept, wide: Pixels, expanded: bool, style: &Style, window: &Window) -> Pixels {
    let high = match lines(kept, wide, expanded, style, window) {
        0 => LINE,
        lines => TEXT - TITLE.1 + LINE * lines as f32,
    };
    let end = TITLE.1 + if has_picture(kept) { high.max(PICTURE) } else { high };
    let has_buttons = expanded && !kept.notice.buttons.is_empty();
    style.em(end + if has_buttons { ABOVE_BUTTONS + BUTTON + ROUND_BUTTONS } else { UNDER })
}

/// Whether there is more of it to show than one line.
pub fn has_more(kept: &Kept, wide: Pixels, style: &Style, window: &Window) -> bool {
    let line = one_line(&kept.notice.body);
    !kept.notice.buttons.is_empty() || style.text_width(&line, Type::Body, window) > text(kept, wide, style).1
}

impl Card<'_> {
    /// Draws it in this room.
    pub fn draw<V: Cards>(
        &self,
        room: Bounds<Pixels>,
        style: &Style,
        window: &Window,
        cx: &Context<V>,
    ) -> Stateful<Div> {
        let paint = style.message();
        let number = self.kept.number;
        let notice = &self.kept.notice;
        let wide = room.size.width;
        let at = |left: Pixels, top: f32, wide_: Pixels, high: Pixels| {
            let left = if style.is_rtl() { wide - left - wide_ } else { left };
            div().absolute().left(left).top(style.em(top)).w(wide_).h(high)
        };
        let to_line = |element: Div| if style.is_rtl() { element.text_right() } else { element };
        let line = style.em(LINE);

        let (left, top, side) = APP;
        let icon = AppIcon::new(&self.sender.icon, style.em(side), window, cx).ink(paint.text);
        let icon = if self.sender.is_installed { icon } else { icon.by_anyone() };
        let icon = icon.draw().grayscale(true);
        let icon = at(style.em(left), top, style.em(side), style.em(side)).child(icon.opacity(0.7));
        let rounds = 1. + f32::from(u8::from(self.expands));
        let free = wide - style.em(APP_NAME.0) - style.em(ROUND.0 + ROUND_STEP * rounds);
        let said = words::ago(Ago::of(notice.at, self.now));
        let time = style.text(div(), Type::Caption).flex_none().pt(style.em(TIME.1 - APP_NAME.1)).child(said.clone());
        let head = style.at_start(style.row()).gap(style.em(TIME.0)).text_color(paint.dim).items_start();
        let head = head
            .child(style.text(div(), Type::Title).min_w_0().truncate().child(all_of(&self.sender.name)))
            .child(time);
        let head = at(style.em(APP_NAME.0), APP_NAME.1, free, line).child(head);

        let (from, room_for_text) = text(self.kept, wide, style);
        let title = to_line(style.text(at(from, TITLE.1, room_for_text, line), Type::Title))
            .child(div().truncate().child(all_of(&notice.title)));
        let count = lines(self.kept, wide, self.expanded, style, window);
        let body = (count > 0).then(|| {
            let all = style.text(at(from, TEXT, room_for_text, line * count as f32), Type::Body);
            let inner = match self.expanded {
                true => div().line_clamp(count).text_ellipsis().child(all_of(&notice.body)),
                false => div().truncate().child(all_of(&one_line(&notice.body))),
            };
            to_line(all).child(inner)
        });
        let picture = has_picture(self.kept).then(|| {
            let side = style.em(PICTURE);
            at(style.em(TITLE.0), TITLE.1, side, side).child(self.picture(side, paint.text, window, cx))
        });

        let close = |element: Stateful<Div>| element.aria_label(words::close(&self.sender.name));
        let glyph_of = |icon, name| Glyph::symbolic(icon, name);
        let mut rounds =
            vec![close(self.round(On::Close, 0., glyph_of(Icon::X, "window-close-symbolic"), wide, style, window, cx))];
        if self.expands {
            let icon = match self.expanded {
                true => glyph_of(Icon::ChevronUp, "pan-up-symbolic"),
                false => glyph_of(Icon::ChevronDown, "pan-down-symbolic"),
            };
            let label = if self.expanded { words::COLLAPSE } else { words::EXPAND };
            rounds.push(self.round(On::Expand, ROUND_STEP, icon, wide, style, window, cx).aria_label(label));
        }

        let key = self.key(On::Card);
        let pointer = held(&self.hands.fades, key, window);
        let fill = self.hands.fill(key, paint.card(pointer), style, window);
        let fill = paint.at(fill, self.depth, self.dim);
        let radius = style.em(RADIUS);
        let edge = paint.line.map(|line| {
            div().absolute().inset_0().rounded(radius).border(style.shell.look.grid.hair()).border_color(line)
        });
        let whole = SharedString::from(format!("{}, {said}: {}. {}", self.sender.name, notice.title, notice.body));
        let card = div()
            .id(SharedString::from(format!("card {number} {}", self.copy)))
            .role(Name::Article)
            .aria_label(whole)
            .absolute()
            .left(room.left())
            .top(room.top())
            .w(wide)
            .h(room.size.height)
            .rounded(radius)
            .overflow_hidden()
            .bg(fill)
            .cursor_default();
        let content = div().absolute().inset_0().text_color(paint.text).opacity(paint.opacity(self.dim) * self.content);
        let content =
            content.child(icon).child(head).children(picture).child(title).children(body).children(rounds).children(
                (self.expanded && !notice.buttons.is_empty()).then(|| self.buttons(&paint, style, window, cx)),
            );
        self.live(card, On::Card, cx).child(content).children(edge).children(self.ring(
            On::Card,
            radius,
            style,
            window,
            cx,
        ))
    }

    fn key(&self, on: On) -> Key {
        (self.kept.number, on, self.copy)
    }

    /// Has a part follow the pointer and the keyboard.
    fn live<V: Cards>(&self, element: Stateful<Div>, on: On, cx: &Context<V>) -> Stateful<Div> {
        let key = self.key(on);
        let element = match self.copy {
            0 => element.track_focus(&self.hands.focus(key, cx).tab_index(self.order)),
            _ => element,
        };
        let element = element.on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            view.press(key, window, cx);
        }));
        let element = follow(element, key, V::fades, cx);
        if on != On::Card {
            return element;
        }
        element.on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            if matches!(&*event.keystroke.key, "delete" | "backspace") {
                cx.stop_propagation();
                view.press((key.0, On::Close, key.2), window, cx);
            }
        }))
    }

    fn ring(&self, on: On, radius: Pixels, style: &Style, window: &Window, cx: &App) -> Option<Div> {
        let is_on = window.last_input_was_keyboard() && self.hands.focus(self.key(on), cx).is_focused(window);
        is_on.then(|| style.shell.focus_ring(false, radius))
    }

    #[allow(clippy::too_many_arguments, reason = "all of it is needed to draw one button")]
    fn round<V: Cards>(
        &self,
        on: On,
        before: f32,
        icon: Glyph,
        wide: Pixels,
        style: &Style,
        window: &Window,
        cx: &Context<V>,
    ) -> Stateful<Div> {
        let paint = style.message();
        let (beside, top, side) = ROUND;
        let (side, beside) = (style.em(side), style.em(beside + before));
        let left = if style.is_rtl() { beside } else { wide - beside - side };
        let key = self.key(on);
        let fill = self.hands.fill(key, paint.button(held(&self.hands.fades, key, window)), style, window);
        let button = div()
            .id(SharedString::from(format!("{on:?}")))
            .role(Name::Button)
            .absolute()
            .left(left)
            .top(style.em(top))
            .size(side)
            .rounded_full()
            .bg(fill)
            .flex()
            .items_center()
            .justify_center()
            .child(glyph(icon, style.em(16.), paint.text, STROKE));
        self.live(button, on, cx).children(self.ring(on, side / 2., style, window, cx))
    }

    fn picture(&self, side: Pixels, ink: Hsla, window: &Window, cx: &App) -> AnyElement {
        match (&self.kept.picture, icon(own_picture(self.kept))) {
            (Some(picture), _) => {
                img(picture.clone()).size(side).object_fit(ObjectFit::Cover).rounded(side / 8.).into_any_element()
            }
            (None, Some(name)) => AppIcon::new(&name, side, window, cx).ink(ink).by_anyone().draw().into_any_element(),
            (None, None) => div().into_any_element(),
        }
    }

    fn buttons<V: Cards>(
        &self,
        paint: &MessagePaint,
        style: &Style,
        window: &Window,
        cx: &Context<V>,
    ) -> impl IntoElement + use<V> {
        let around = style.em(ROUND_BUTTONS);
        let button = |(i, button): (usize, &dwerg_services::notices::Button)| {
            let on = On::Button(i);
            let key = self.key(on);
            let fill = self.hands.fill(key, paint.button(held(&self.hands.fades, key, window)), style, window);
            let radius = style.em(BUTTON_RADIUS);
            let label = SharedString::from(button.label.clone());
            let element = style
                .text(div(), Type::Title)
                .id(("button", i))
                .role(Name::Button)
                .aria_label(label.clone())
                .relative()
                .flex()
                .flex_grow(1.)
                .items_center()
                .justify_center()
                .min_w_0()
                .h_full()
                .px(style.em(12.))
                .rounded(radius)
                .bg(fill)
                .child(div().truncate().child(all_of(&button.label)));
            self.live(element, on, cx).children(self.ring(on, radius, style, window, cx))
        };
        style
            .row()
            .absolute()
            .left(around)
            .right(around)
            .bottom(around)
            .h(style.em(BUTTON))
            .gap(style.em(BETWEEN_BUTTONS))
            .children(self.kept.notice.buttons.iter().enumerate().map(button))
    }
}

/// A card's room.
pub fn room(left: Pixels, top: Pixels, wide: Pixels, high: Pixels) -> Bounds<Pixels> {
    Bounds { origin: point(left, top), size: size(wide, high) }
}

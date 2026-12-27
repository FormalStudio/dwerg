//! The corner of the display with the prompt: what somebody may need before they log in, and the machine's end.

use std::rc::Rc;

use dwerg_services::machine::off::Off;
use dwerg_ui::{
    caret_popup::scaled,
    gpui::{
        App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, MouseButton,
        ParentElement, Pixels, Role as Name, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
        deferred, div, point, px, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, glyph};
use nd_icons::Icon;

use super::{
    Asks, Greeter, motion,
    tip::{self, Of},
    view::{Paper, Screen, opening},
};
use crate::{
    dialog,
    menu::{Close, Menu, Row, Sheet},
    picture::{Picture, Source},
    words,
};

/// From the display's top and side to the controls, and between two of them.
const TOP: Pixels = px(4.);
const SIDE: Pixels = px(10.);
const GAP: Pixels = px(4.);
const LEAST: Pixels = px(40.);
/// Between a control and its menu, and the least from a menu to the display's edge.
const BELOW: Pixels = px(6.);
const FREE: Pixels = px(12.);
/// The middle of the question is as far down as that of the list.
const MIDDLE: f32 = 0.56;

/// What a menu is open for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Desktop,
    Layout,
    Access,
    Power,
}

fn high(style: &Style) -> Pixels {
    style.em(34.).max(LEAST)
}

fn control(
    id: &'static str,
    label: &'static str,
    sign: Glyph,
    focus: &FocusHandle,
    is_open: bool,
    paper: &Paper,
) -> Stateful<Div> {
    let button = div().id(id).size(high(paper.style)).flex().items_center().justify_center();
    let sign = glyph(sign, paper.style.em(16.), white(), nd_adwaita::button::STROKE);
    pressed(button.child(sign), label.into(), focus, is_open, paper)
}

/// Has something in the corner look like it can be pressed.
fn pressed(
    button: Stateful<Div>,
    label: SharedString,
    focus: &FocusHandle,
    is_open: bool,
    paper: &Paper,
) -> Stateful<Div> {
    let fills = if is_open { [0.28, 0.32, 0.36] } else { [0., 0.17, 0.24] };
    let [rest, hover, press] = fills.map(|share| paper.behind(white().opacity(share)));
    let radius = high(paper.style) / 2.;
    let button = button.role(Name::Button).aria_label(label).aria_expanded(is_open).track_focus(focus);
    Pointer::Own
        .style(button.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
        .relative()
        .flex_none()
        .rounded(radius)
        .cursor_default()
        .children(paper.ring(focus, radius))
}

impl Screen {
    /// The menu of this one, if that is the one which is open.
    pub(super) fn menu_of(&self, open: Open) -> Option<&Entity<Menu>> {
        self.menu.as_ref().filter(|(of, _)| *of == open).map(|(_, menu)| menu)
    }

    /// Shows a menu in place of the one there is.
    pub(super) fn show_menu(
        &mut self,
        open: Open,
        name: &'static str,
        sheet: Sheet,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let screen = cx.weak_entity();
        let close: Close = Rc::new(move |window, cx| {
            let closed = |screen: &mut Self, cx: &mut Context<Self>| {
                screen.menu = None;
                cx.notify();
                match open {
                    Open::Desktop => screen.desktop.clone(),
                    Open::Layout => screen.layout.clone(),
                    Open::Access => screen.access.clone(),
                    Open::Power => screen.power.clone(),
                }
            };
            if let Ok(button) = screen.update(cx, closed) {
                window.focus(&button, cx);
            }
        });
        self.menu = Some((open, cx.new(|cx| Menu::new(sheet, name.into(), None, close, true, window, cx))));
        cx.notify();
    }

    /// How high a menu of the corner can be.
    fn sheet(rows: Vec<Row>, window: &Window, cx: &App) -> Sheet {
        let all = window.viewport_size().height;
        let room = Box::new(move |style: &Style| all - TOP - high(style) - BELOW - FREE);
        Sheet::new(vec![rows], |look| &look.overview, room, window, cx)
    }

    /// What the menu for whoever needs something else has now.
    pub(super) fn access_sheet(&self, window: &Window, cx: &App) -> Sheet {
        let now = self.greeter.read(cx).access;
        let row = |label: &'static str, on: bool, other| {
            let greeter = self.greeter.clone();
            Row::switch(label, on, move |cx| greeter.update(cx, |greeter, cx| greeter.looks(other, cx)))
        };
        let mut others = [now; 3];
        others[0].large_text ^= true;
        others[1].high_contrast ^= true;
        others[2].reduced_motion ^= true;
        let rows = vec![
            row(words::LARGE_TEXT, now.large_text, others[0]),
            row(words::HIGH_CONTRAST, now.high_contrast, others[1]),
            row(words::REDUCE_MOTION, now.reduced_motion, others[2]),
        ];
        Self::sheet(rows, window, cx)
    }

    /// Opens a menu of the corner, or closes it.
    pub(super) fn open_corner(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        self.no_tip();
        if self.menu.take().is_some_and(|(of, _)| of == open) {
            return cx.notify();
        }
        if open == Open::Access {
            let sheet = self.access_sheet(window, cx);
            return self.show_menu(open, words::ACCESSIBILITY, sheet, window, cx);
        }
        if open == Open::Layout {
            let greeter = self.greeter.read(cx);
            let rows = greeter.layouts.iter().enumerate().map(|(at, [_, name])| {
                let greeter = self.greeter.clone();
                Row::one_of(name.clone(), at == greeter.read(cx).layout, move |cx| greeter.read(cx).types_with(at))
            });
            let rows = rows.collect();
            let sheet = Self::sheet(rows, window, cx);
            return self.show_menu(open, words::KEYBOARD_LAYOUT, sheet, window, cx);
        }
        let ends = self.greeter.read(cx).ends.clone();
        let rows = ends.into_iter().map(|end| {
            let (label, name) = match end {
                Off::Restart => (words::RESTART_ASKS, "system-reboot-symbolic"),
                Off::PowerOff => (words::POWER_OFF_ASKS, "system-shutdown-symbolic"),
            };
            let picture = Source::Named { name: name.to_owned(), folder: String::new() };
            let greeter = self.greeter.clone();
            let row = Row::new(label, move |cx| greeter.update(cx, |greeter, cx| greeter.asks_for(end, cx)));
            Row { picture: Some(cx.new(|cx| Picture::new(vec![picture], cx))), ..row }
        });
        let rows = rows.collect();
        let sheet = Self::sheet(rows, window, cx);
        self.show_menu(open, words::POWER, sheet, window, cx);
    }

    /// The keyboard's layout and the controls, with the menu of one of them.
    pub(super) fn corner(&self, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = paper.style;
        let greeter = self.greeter.read(cx);
        let has_power = !greeter.ends.is_empty();
        let opens = |open| cx.listener(move |screen: &mut Self, _, window, cx| screen.open_corner(open, window, cx));
        let access = control(
            "access",
            words::ACCESSIBILITY,
            Glyph::symbolic(Icon::User, "preferences-desktop-accessibility-symbolic"),
            paper.focus(&self.access),
            self.menu_of(Open::Access).is_some(),
            paper,
        );
        let hovers = |of| cx.listener(move |screen: &mut Self, on: &bool, _, cx| screen.hovers(of, *on, cx));
        let access = access.on_click(opens(Open::Access)).on_hover(hovers(Of::Access));
        let power = has_power.then(|| {
            let sign = Glyph::symbolic(Icon::Settings, "system-shutdown-symbolic");
            let is_open = self.menu_of(Open::Power).is_some();
            control("power", words::POWER, sign, paper.focus(&self.power), is_open, paper)
                .on_click(opens(Open::Power))
                .on_hover(hovers(Of::Power))
        });
        let high = high(style);
        let greeter = self.greeter.read(cx);
        let layout = greeter.layouts.get(greeter.layout).map(|[short, name]| {
            let tag = style.text(div(), Type::Title).px(px(8.)).min_w(LEAST).text_center().child(short.clone());
            if greeter.layouts.len() < 2 {
                return tag.into_any_element();
            }
            let is_open = self.menu_of(Open::Layout).is_some();
            let says = words::keyboard_layout(name);
            let tag = tag.h(high).flex().items_center().justify_center();
            let opens = opens(Open::Layout);
            pressed(tag.id("layout"), says, paper.focus(&self.layout), is_open, paper)
                .on_click(opens)
                .on_hover(hovers(Of::Layout))
                .into_any_element()
        });
        // Its end is where that of its control is.
        let now = motion::now();
        // From the middle of a control to the end of what belongs to it, as a share of how wide that is.
        let about = |to_end: Pixels, wide: Pixels| {
            let share = (to_end / wide).clamp(0., 1.);
            point(if style.is_rtl() { share } else { 1. - share }, 0.)
        };
        let menus = self.menus.seen(now).filter(|(open, ..)| **open != Open::Desktop);
        let menu = menus.map(|(open, menu, share, is_there)| {
            let after = match open {
                Open::Layout => 1 + usize::from(has_power),
                Open::Access => usize::from(has_power),
                Open::Power | Open::Desktop => 0,
            };
            let beside = (SIDE + (high + GAP) * after as f32).max(FREE);
            let place = div().absolute().top(TOP + high + BELOW).occlude();
            let place = if style.is_rtl() { place.left(beside) } else { place.right(beside) };
            let place = place.on_key_down(|_, _, cx| cx.stop_propagation());
            let about = about(high / 2., menu.read(cx).size().width);
            let id = match open {
                Open::Layout => "layouts",
                Open::Access => "choices",
                Open::Power | Open::Desktop => "ends",
            };
            deferred(opening(id, place, menu.clone(), about, share, is_there, style))
        });
        let menu: Vec<_> = menu.collect();
        let name = self.tips.seen(now).filter_map(|(of, (), share, is_there)| {
            let power = usize::from(has_power);
            let (name, after, wide): (SharedString, _, _) = match of {
                Of::Submit => return None,
                Of::Layout => {
                    let [short, name] = greeter.layouts.get(greeter.layout)?;
                    let wide = style.text_width(short, Type::Title, paper.window) + px(16.);
                    (words::keyboard_layout(name), 1 + power, wide.max(LEAST))
                }
                Of::Access => (words::ACCESSIBILITY.into(), power, high),
                Of::Power => (words::POWER.into(), 0, high),
            };
            let (name, long) = tip::tip(&name, style, paper.window);
            let beside = (SIDE + (high + GAP) * after as f32 + (wide - long) / 2.).max(FREE);
            let place = div().absolute().top(TOP + high + tip::AWAY);
            let place = if style.is_rtl() { place.left(beside) } else { place.right(beside) };
            let id = match of {
                Of::Submit | Of::Layout => "layout-name",
                Of::Access => "access-name",
                Of::Power => "power-name",
            };
            Some(deferred(opening(id, place, name, point(0.5, 0.), share, is_there, style)))
        });
        let name: Vec<_> = name.collect();
        let row = div().absolute().top(TOP).flex().items_center().gap(GAP).h(high);
        let row = if style.is_rtl() { row.left(SIDE).flex_row_reverse() } else { row.right(SIDE) };
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            // A press here is for no prompt.
            .child(
                row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(layout)
                    .child(access)
                    .children(power),
            )
            .children(name)
            .children(
                menu.into_iter()
                    .map(|menu| div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
            )
    }

    /// Whether the machine is to end, in place of the prompt.
    pub(super) fn question(&self, asks: Asks, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, window) = (paper.style, paper.window);
        let (title, does, refused) = match asks.end {
            Off::Restart => (words::RESTART_TITLE, words::RESTART, words::RESTART_REFUSED),
            Off::PowerOff => (words::POWER_OFF_TITLE, words::POWER_OFF, words::POWER_OFF_REFUSED),
        };
        let cancel = cx.listener(|screen, _, _, cx| screen.greeter.update(cx, Greeter::asks_no_more));
        let begin = cx.listener(|screen, _, _, cx| screen.greeter.update(cx, Greeter::end));
        let cancel = dialog::button(words::CANCEL, paper.focus(&self.cancel), style, window, cancel);
        let begin = dialog::danger(does, paper.focus(&self.confirm), style, window, begin);
        let size = window.viewport_size();
        let text = |kind, text: SharedString| style.text(div(), kind).text_center().child(text);
        let refused = asks.is_refused.then(|| text(Type::Body, refused.into()).id("refused").role(Name::Alert));
        let card = style.shell.menu().w(style.em(370.).min(size.width - px(32.))).p(dialog::PADDING);
        let card = card
            .id("question")
            .role(Name::AlertDialog)
            .aria_label(title)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(text(Type::Title, title.into()))
            .children(refused.map(|refused| refused.mt(px(12.))))
            .child(style.row().mt(px(20.)).gap(dialog::BUTTON_GAP).child(cancel).child(begin));
        // The middle of what is from here to the bottom.
        let top = size.height * (MIDDLE * 2. - 1.);
        let place = div().absolute().top(top).bottom_0().left_0().w_full().flex().items_center().justify_center();
        // Nothing behind it can be pressed.
        div().absolute().inset_0().occlude().child(place.child(scaled(paper.scale, point(0.5, 0.5), card)))
    }
}

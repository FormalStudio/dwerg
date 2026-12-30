//! What the dialog looks like: the one that asks about shortcuts, with a list in it whose rows show windows as the switcher
//! does.

use std::{cell::RefCell, rc::Rc};

use dwerg_ui::{
    gpui::{
        AnyElement, App, Bounds, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
        Role as Name, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, Toggled, Window,
        canvas, div, px, transparent_black,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, button::STROKE, check, glyph};
use nd_icons::Icon;

use super::{Choice, Item};
use crate::{
    dialog::{self, BUTTON_GAP, PADDING, SPACING, Texts, WIDTH},
    icon::AppIcon,
    words,
};

const ROW: Pixels = px(64.);
const GAP: Pixels = px(4.);
const RADIUS: Pixels = px(12.);
/// The picture of a window, and the icon on it or of a display.
const FACE: (Pixels, Pixels) = (px(80.), px(50.));
const ICON: Pixels = px(24.);
const LARGE: Pixels = px(40.);
const MARK: Pixels = px(18.);
/// The row of the switch under the list.
const SWITCH: Pixels = px(42.);
/// So many rows are seen at once where the display has room for them.
const MOST: usize = 5;

/// Where the picture of a window goes, by its number.
type Face = (u32, Bounds<Pixels>);

/// Where all of them go, as the rows are laid.
#[derive(Clone, Default)]
pub struct Faces(Rc<RefCell<Vec<Face>>>);

impl Faces {
    /// Those that are whole in the view. The compositor cuts none off.
    pub fn seen(&self, view: Bounds<Pixels>) -> Vec<Face> {
        let is_seen = |place: &Bounds<Pixels>| place.top() >= view.top() && place.bottom() <= view.bottom();
        self.0.borrow().iter().filter(|(_, place)| is_seen(place)).copied().collect()
    }
}

/// As high as all of it is, with as many whole rows as the display has room for. `rows` is nothing where there is no list.
pub fn height(
    texts: &Texts,
    rows: Option<usize>,
    has_switch: bool,
    display: Pixels,
    style: &Style,
    window: &Window,
) -> Pixels {
    let switch = if has_switch { SWITCH + SPACING } else { px(0.) };
    let texts = dialog::height(texts, style, window) + switch;
    let Some(rows) = rows else { return texts };
    let texts = texts + SPACING;
    let room = ((display - PADDING * 2. - texts + GAP) / (ROW + GAP)).floor();
    let rows = (rows.min(MOST) as f32).min(room).max(1.);
    texts + ROW * rows + GAP * (rows - 1.)
}

pub fn card(
    [title, name, text]: Texts,
    list: Option<Stateful<Div>>,
    remember: Option<Stateful<Div>>,
    buttons: [Stateful<Div>; 2],
    style: &Style,
) -> Stateful<Div> {
    div()
        .id("dialog")
        .role(Name::Dialog)
        .aria_label(title.clone())
        .aria_description(format!("{name}. {text}"))
        .size_full()
        .bg(style.shell.surface)
        .p(PADDING)
        .flex()
        .flex_col()
        .gap(SPACING)
        .text_color(style.shell.text)
        .text_center()
        .child(style.text(div(), Type::Title).flex_none().child(title))
        .child(style.text(div(), Type::Title).flex_none().truncate().child(name))
        .child(style.text(div(), Type::Body).flex_none().child(text))
        .children(list)
        .children(remember)
        .child(style.row().flex_none().gap(BUTTON_GAP).children(buttons))
}

pub fn list(rows: Vec<Stateful<Div>>, scroll: &ScrollHandle) -> Stateful<Div> {
    let rows = div().flex().flex_col().gap(GAP).children(rows);
    div().id("choices").role(Name::ListBox).flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll).child(rows)
}

/// The switch that has the app remembered, with its knob `at` of the way across.
pub fn remember(at: f32, is_on: bool, focus: &FocusHandle, style: &Style, window: &Window) -> Stateful<Div> {
    let at = if style.is_rtl() { 1. - at } else { at };
    let label = style.text(div(), Type::Body).flex_1().min_w_0().truncate().child(words::REMEMBER);
    let label = if style.is_rtl() { label.text_right() } else { label.text_left() };
    let ring = focus.is_focused(window).then(|| style.shell.focus_ring(false, RADIUS));
    style
        .row()
        .id("remember")
        .group("remember")
        .role(Name::Switch)
        .aria_label(words::REMEMBER)
        .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
        .track_focus(focus)
        .relative()
        .flex_none()
        .h(SWITCH)
        .px(px(8.))
        .gap(px(12.))
        .rounded(RADIUS)
        .child(label)
        .child(check::switch(&style.shell.look, at, is_on, &Pointer::over("remember")))
        .children(ring)
}

/// A button that can not be pressed yet.
pub fn off(button: Stateful<Div>) -> Stateful<Div> {
    button.opacity(0.5)
}

#[allow(clippy::too_many_arguments, reason = "each is another thing that a row shows")]
pub fn row(
    i: usize,
    item: &Item,
    (is_chosen, several): (bool, bool),
    focus: &FocusHandle,
    faces: &Faces,
    style: &Style,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let ink = style.shell.text;
    let [rest, hover, press] = if is_chosen { [0.16, 0.19, 0.22] } else { [0., 0.07, 0.1] }.map(|share| match share {
        0. => transparent_black(),
        share => ink.opacity(share),
    });
    let icon = |side| AppIcon::new(&item.icon, side, window, cx).draw();
    let (width, height) = FACE;
    let (face, small): (AnyElement, _) = match item.choice {
        Choice::Display(_) => {
            (div().size_full().flex().items_center().justify_center().child(icon(LARGE)).into_any_element(), None)
        }
        Choice::Window(id) => {
            let faces = faces.0.clone();
            let place = canvas(move |place, _, _| faces.borrow_mut().push((id, place)), |_, (), _, _| {});
            (place.size_full().into_any_element(), Some(icon(ICON).flex_none()))
        }
    };
    let title = style.text(div(), Type::Body).truncate().child(item.title.clone());
    let about = style.text(div(), Type::Caption).truncate().opacity(0.7).child(item.about.clone());
    let check = is_chosen.then(|| glyph(Glyph::of(Icon::Check), MARK, ink, STROKE));
    let ring = focus.is_focused(window).then(|| style.shell.focus_ring(false, RADIUS));
    let row = style
        .row()
        .id(("choice", i))
        .role(if several { Name::CheckBox } else { Name::RadioButton })
        .aria_label(label(&item.title, &item.about))
        .aria_selected(is_chosen)
        .track_focus(focus)
        .relative()
        .flex_none()
        .h(ROW)
        .w(WIDTH - PADDING * 2.)
        .px(px(8.))
        .gap(px(12.))
        .items_center()
        .rounded(RADIUS)
        .text_left()
        .child(div().flex_none().w(width).h(height).child(face))
        .children(small)
        .child(div().flex_1().min_w_0().child(title).child(about))
        .child(div().flex_none().size(MARK).children(check))
        .children(ring);
    Pointer::Own.style(row.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
}

fn label(title: &SharedString, about: &SharedString) -> SharedString {
    if title == about { title.clone() } else { format!("{title}, {about}").into() }
}

/// The whole display, with what is marked of it, and below that which app asks and what to do.
pub fn marking(app: SharedString, text: &'static str, mark: Option<Bounds<Pixels>>, style: &Style) -> Stateful<Div> {
    let ink = style.shell.on_osd;
    let mark = mark.map(|at| {
        let mark = div().absolute().left(at.left()).top(at.top()).w(at.size.width).h(at.size.height);
        mark.border_1().border_color(ink).bg(ink.opacity(0.15))
    });
    let said = [style.text(div(), Type::Title).child(app.clone()), style.text(div(), Type::Body).child(text)];
    let line = div().text_center().px(px(16.)).py(px(8.)).rounded(RADIUS).bg(style.shell.osd).text_color(ink);
    div()
        .id("marking")
        .role(Name::Dialog)
        .aria_label(app)
        .aria_description(text)
        .relative()
        .size_full()
        .cursor_crosshair()
        .children(mark)
        .child(div().absolute().left_0().right_0().bottom(px(48.)).flex().justify_center().child(line.children(said)))
}

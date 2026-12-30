//! What the dialog that asks has for an app beside texts and fields: lists of which the user takes one, and keys to press.

use dwerg_services::agents::{List, Row};
use dwerg_settings::keys::{Modifiers, Shortcut};
use dwerg_ui::{
    gpui::{
        App, Div, FocusHandle, InteractiveElement, Keystroke, ParentElement, Pixels, Role as Name, SharedString,
        Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, transparent_black,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, button::STROKE, glyph};
use nd_icons::Icon;

use crate::{
    dialog::{self, clean},
    icon::AppIcon,
    words,
};

const ICON: Pixels = px(32.);
const MARK: Pixels = px(18.);
const RADIUS: Pixels = px(12.);
/// How many letters of a label are looked at. More do not fit in the line.
const LONGEST: usize = 200;
/// Between two rows, and between a list and the next.
pub const GAP: Pixels = px(4.);
/// So much of the lists is seen at once where the display has room for it.
pub const MOST: Pixels = px(320.);

pub fn row_height(style: &Style) -> Pixels {
    style.em(19.) + px(29.)
}

fn label_height(style: &Style) -> Pixels {
    style.em(19.) + px(9.)
}

/// As high as all lists are.
pub fn height(lists: &[List], style: &Style) -> Pixels {
    let labels = lists.iter().filter(|list| !list.label.is_empty()).count();
    let rows: usize = lists.iter().map(|list| list.rows.len()).sum();
    let all = label_height(style) * labels as f32 + row_height(style) * rows as f32;
    all + GAP * (labels + rows).saturating_sub(1) as f32
}

/// How far down a row is, by its number among those of all lists.
pub fn top(lists: &[List], row: usize, style: &Style) -> Pixels {
    let (mut top, mut left) = (px(0.), row);
    for list in lists {
        if !list.label.is_empty() {
            top += label_height(style) + GAP;
        }
        let above = left.min(list.rows.len());
        top += (row_height(style) + GAP) * above as f32;
        if left < list.rows.len() {
            break;
        }
        left -= above;
    }
    top
}

pub fn label(text: &str, style: &Style) -> Div {
    let line = style.text(div(), Type::Body).truncate().child(clean(text, LONGEST));
    let line = if style.is_rtl() { line.text_right() } else { line.text_left() };
    div().flex_none().h(label_height(style)).px(px(8.)).flex().flex_col().justify_center().child(line)
}

/// One of a list. `number` counts through all of them.
pub fn row(
    number: usize,
    row: &Row,
    is_taken: bool,
    focus: &FocusHandle,
    style: &Style,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let ink = style.shell.text;
    let [rest, hover, press] = if is_taken { [0.16, 0.19, 0.22] } else { [0., 0.07, 0.1] }.map(|share| match share {
        0. => transparent_black(),
        share => ink.opacity(share),
    });
    let label = SharedString::from(clean(&row.label, LONGEST));
    let name = SharedString::from(row.icon.clone());
    let icon = (!name.is_empty()).then(|| AppIcon::new(&name, ICON, window, cx).ink(ink).draw());
    let text = style.text(div(), Type::Body).flex_1().min_w_0().truncate().child(label.clone());
    let text = if style.is_rtl() { text.text_right() } else { text.text_left() };
    let check = is_taken.then(|| glyph(Glyph::of(Icon::Check), MARK, ink, STROKE));
    // The scroller clips any ring outside a row.
    let ring = focus.is_focused(window).then(|| style.shell.focus_ring(false, RADIUS));
    let row = style.row().id(("row", number)).role(Name::RadioButton).aria_label(label).aria_toggled(is_taken.into());
    let row = row
        .track_focus(focus)
        .relative()
        .w_full()
        .flex_none()
        .h(row_height(style))
        .px(px(8.))
        .gap(px(12.))
        .items_center()
        .rounded(RADIUS)
        .children(icon.map(|icon| div().flex_none().size(ICON).child(icon)))
        .child(text)
        .child(div().flex_none().size(MARK).children(check))
        .when(is_taken, |row| row.children(dialog::outline(style, RADIUS, false)))
        .children(ring);
    Pointer::Own.style(row.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
}

/// What keys are for, and those. With the focus it shows that it waits for others.
pub fn keys(
    number: usize,
    label: &str,
    value: &str,
    focus: &FocusHandle,
    style: &Style,
    window: &Window,
) -> Stateful<Div> {
    let ink = style.shell.text;
    let label = SharedString::from(clean(label, LONGEST));
    let said = value.parse::<Shortcut>().ok().map(|keys| SharedString::from(keys.said()));
    let is_focused = focus.is_focused(window);
    let shown = said.clone().unwrap_or_else(|| if is_focused { words::PRESS_KEYS } else { words::NO_KEYS }.into());
    let text = style.text(div(), Type::Body).flex_1().min_w_0().truncate().child(label.clone());
    let text = if style.is_rtl() { text.text_right() } else { text.text_left() };
    let keys = style.text(div(), Type::Body).flex_none().px(px(10.)).py(px(4.)).rounded(px(8.)).bg(ink.opacity(0.1));
    let keys = keys.when(said.is_none(), |keys| keys.text_color(style.shell.text_second)).child(shown.clone());
    let ring = is_focused.then(|| style.shell.focus_ring(false, RADIUS));
    let row = style.row().id(("keys", number)).role(Name::Button).aria_label(format!("{label}, {shown}"));
    let row = row.track_focus(focus).relative().w_full().flex_none().h(row_height(style)).px(px(8.)).gap(px(12.));
    row.items_center().rounded(RADIUS).child(text).child(keys).children(ring)
}

/// The keys of a press as the settings write them. Nothing for one that writes, which no app hears of, and for a key without
/// a name.
pub fn pressed(keystroke: &Keystroke) -> Option<Shortcut> {
    let held = keystroke.modifiers;
    let modifiers = Modifiers { super_: held.platform, ctrl: held.control, alt: held.alt, shift: held.shift };
    let key = keystroke.key.as_str();
    let is_function = key.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok());
    let name = match key {
        _ if is_function => key.to_uppercase(),
        "space" | "period" | "comma" | "minus" | "equal" => key.to_owned(),
        "enter" => "Return".into(),
        "backspace" => "BackSpace".into(),
        "pageup" => "Prior".into(),
        "pagedown" => "Next".into(),
        "left" | "right" | "up" | "down" | "home" | "end" | "insert" | "delete" | "tab" => {
            key[..1].to_uppercase() + &key[1..]
        }
        key if key.chars().count() == 1 => key.to_lowercase(),
        _ => return None,
    };
    (is_function || modifiers != Modifiers::default()).then_some(Shortcut { modifiers, key: name })
}

#[cfg(test)]
mod tests {
    use dwerg_ui::gpui::Modifiers as Pressed;

    use super::*;

    #[test]
    fn a_press_is_a_shortcut_when_it_writes_nothing() {
        let of = |key: &str, modifiers| {
            let keystroke = Keystroke { key: key.into(), modifiers, key_char: None };
            pressed(&keystroke).map(|keys| keys.to_string())
        };
        let ctrl_shift = Pressed { control: true, shift: true, ..Pressed::default() };
        assert_eq!(of("space", ctrl_shift).as_deref(), Some("Ctrl+Shift+space"));
        assert_eq!(of("left", ctrl_shift).as_deref(), Some("Ctrl+Shift+Left"));
        assert_eq!(of("f9", Pressed::default()).as_deref(), Some("F9"));
        assert_eq!(of("f", Pressed::default()), None);
        assert_eq!(of("f", Pressed { platform: true, ..Pressed::default() }).as_deref(), Some("Super+f"));
        assert_eq!(of("unknown", ctrl_shift), None);
    }
}

//! The month beside the notifications.

use dwerg_services::calendar::{Day, in_full};
use dwerg_ui::{
    gpui::{
        AnyElement, Bounds, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
        Role as Name, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, point,
        prelude::FluentBuilder, px, size,
    },
    style::{Style, Type, all_of},
};
use nd_adwaita::{Glyph, button::STROKE, fade::Held, glyph};
use nd_icons::Icon;

use super::{Calendar, Do};
use crate::words;

// Lengths of GNOME's at a font of 11 pt, from the popup's top and from where the column begins.
/// How wide the column is, up to the popup's edge, and what a column of week numbers adds.
pub const WIDE: f32 = 312.;
pub const CELL: f32 = 40.;
/// How high the popup is for it.
pub const HIGH: f32 = 411.;
const TODAY: (f32, f32, f32, f32) = (15., 15., 282., 64.);
const DAY: (f32, f32) = (25., 25.);
const DATE: f32 = 44.;
const TURN: (f32, f32) = (90., 38.);
const TURN_AT: [f32; 2] = [16., 258.];
const HEADINGS: (f32, f32) = (132., 21.);
/// The first day, and how large the circle of one is.
const DAYS: (f32, f32, f32) = (18., 159., 36.);

/// A box of the popup, which is mirrored for a language that is written from right to left.
pub fn at(room: Bounds<Pixels>, whole: Pixels, style: &Style) -> Div {
    let left = if style.is_rtl() { whole - room.right() } else { room.left() };
    div().absolute().left(left).top(room.top()).w(room.size.width).h(room.size.height)
}

impl Calendar {
    /// Draws it from `left` on in a popup that is `whole` wide.
    pub(super) fn month(
        &self,
        left: Pixels,
        whole: Pixels,
        style: &Style,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let (paint, text) = (style.calendar(), style.shell.text);
        let em = |length| style.em(length);
        let place = |(x, y, wide, high): (f32, f32, f32, f32)| {
            at(Bounds { origin: point(left + em(x), em(y)), size: size(em(wide), em(high)) }, whole, style)
        };
        let to_line = |element: Div| if style.is_rtl() { element.text_right() } else { element };
        // A column of numbers before the days moves these on.
        let more = if self.week_numbers { CELL } else { 0. };
        let mut all = Vec::new();

        let [weekday, date] = in_full(self.today, self.locale).map(|text| all_of(&text));
        let (x, y, wide, high) = TODAY;
        let today = self
            .button(Do::Today, place((x, y, wide + more, high)), true, em(12.), style, window, cx)
            .aria_label(SharedString::from(format!("{weekday}, {date}")));
        all.push(today.into_any_element());
        let line = |top, high, step| {
            let line = style.text(place((DAY.0, top, TODAY.2 - (DAY.0 - x) * 2. + more, high)), step);
            to_line(line).text_color(paint.heading)
        };
        all.push(line(DAY.1, 19., Type::Title).child(weekday).into_any_element());
        let date =
            line(DATE, 25., Type::Heading).font_weight(FontWeight::EXTRA_BOLD).child(div().truncate().child(date));
        all.push(date.into_any_element());

        let (top, side) = TURN;
        let turns = [(Do::Before, TURN_AT[0], words::MONTH_BEFORE), (Do::After, TURN_AT[1] + more, words::MONTH_AFTER)];
        for (what, x, label) in turns {
            // They point away from the name between them.
            let (icon, name) = match (what == Do::Before) != style.is_rtl() {
                true => (Icon::ChevronLeft, "pan-start-symbolic"),
                false => (Icon::ChevronRight, "pan-end-symbolic"),
            };
            let turn = self.button(what, place((x, top, side, side)), true, em(side / 2.), style, window, cx);
            let icon = glyph(Glyph::symbolic(icon, name), em(16.), text, STROKE);
            all.push(turn.flex().items_center().justify_center().aria_label(label).child(icon).into_any_element());
        }
        let between = TURN_AT[1] + more - TURN_AT[0] - side;
        let title = style.text(place((TURN_AT[0] + side, top, between, side)), Type::Title);
        let title = title.flex().items_center().justify_center().text_color(text);
        let name = self.month.title(self.today, self.locale);
        all.push(title.child(div().truncate().child(SharedString::from(name))).into_any_element());

        let (x, y, round) = DAYS;
        let cell = |row: usize, column: f32| place((x + CELL * column, y + CELL * row as f32, round, round));
        let first = more / CELL;
        for (column, (letter, _)) in self.month.headings_from(self.locale, self.first_day).into_iter().enumerate() {
            let place = place((x + CELL * (first + column as f32), HEADINGS.0, round, HEADINGS.1));
            let heading = style.text(place, Type::Number).flex().items_center().justify_center();
            all.push(heading.text_color(paint.heading).child(SharedString::from(letter)).into_any_element());
        }
        for (row, week) in self.month.weeks_from(self.locale, self.first_day).into_iter().enumerate() {
            if self.week_numbers {
                let number = style.text(cell(row, 0.), Type::Caption).flex().items_center().justify_center();
                let number = number.id(("week", row)).role(Name::RowHeader).aria_label(words::week(week.number));
                let shown = SharedString::from(week.number.to_string());
                all.push(number.text_color(paint.other).child(shown).into_any_element());
            }
            for (column, day) in week.days.iter().enumerate() {
                let cell = cell(row, first + column as f32);
                all.push(self.day(day, cell, row * 7 + column, style, window, cx).into_any_element());
            }
        }
        all
    }

    fn day(
        &self,
        day: &Day,
        cell: Div,
        at: usize,
        style: &Style,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let paint = style.calendar();
        let is_today = day.date == self.today;
        let (step, ink) = match day {
            _ if is_today => (Type::Number, style.shell.on_accent),
            Day { is_of_month: false, .. } => (Type::Caption, paint.other),
            Day { is_free: true, .. } => (Type::Number, paint.free),
            _ => (Type::Number, style.shell.text),
        };
        let cell = style
            .text(cell, step)
            .id(("day", at))
            .role(Name::Cell)
            .aria_label(SharedString::from(day.spoken(self.locale)))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .when(is_today, |cell| cell.bg(style.shell.accent[0]).aria_selected(true))
            .text_color(ink)
            .child(SharedString::from(day.number()));
        let Some(agenda) = &self.agenda else { return cell };
        let (date, has_events) = (day.date, agenda.days.contains(&day.date));
        let is_selected = date == self.selected;
        let dot = has_events.then(|| {
            let side = style.em(4.);
            let dot = div().size(side).rounded_full().bg(ink);
            div().absolute().left_0().right_0().bottom(style.em(4.)).flex().justify_center().child(dot)
        });
        let spoken = day.spoken(self.locale);
        let spoken = if has_events { words::with_events(&spoken) } else { spoken.into() };
        let cell = cell
            .aria_label(spoken)
            .cursor_default()
            .children(dot)
            .on_click(cx.listener(move |calendar, _, window, cx| calendar.select(date, window, cx)));
        if !is_selected {
            return cell;
        }
        let handle = self.own.focus(Do::Day, cx).tab_index(Do::Day.order());
        let ring = window.last_input_was_keyboard() && handle.is_focused(window);
        cell.aria_selected(true)
            .track_focus(&handle)
            .when(!is_today, |cell| cell.bg(paint.button(false, Held::default())))
            .children(ring.then(|| style.shell.focus_ring(false, style.em(DAYS.2 / 2.))))
    }

    /// A button of the popup's own in this place, `flat` for one without a colour of its own.
    #[allow(clippy::too_many_arguments, reason = "all of it is needed to draw one button")]
    pub(super) fn button(
        &self,
        what: Do,
        place: Div,
        flat: bool,
        radius: Pixels,
        style: &Style,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let held = crate::held::held(&self.own.fades, what, window);
        let fill = self.own.fill(what, style.calendar().button(flat, held), style, window);
        let handle = self.own.focus(what, cx).tab_index(what.order());
        let ring = window.last_input_was_keyboard() && handle.is_focused(window);
        let button = place
            .id(what.id())
            .role(Name::Button)
            .track_focus(&handle)
            .rounded(radius)
            .bg(fill)
            .cursor_default()
            .on_click(cx.listener(move |calendar, _, window, cx| calendar.press_own(what, window, cx)))
            .children(ring.then(|| style.shell.focus_ring(false, radius)));
        crate::held::follow(button, what, |calendar: &mut Self| &mut calendar.own.fades, cx)
    }
}

/// How wide the column is with these numbers.
pub fn wide(week_numbers: bool, style: &Style) -> Pixels {
    style.em(WIDE) + if week_numbers { style.em(CELL) } else { px(0.) }
}

//! What is under the month: the events of a day, the world's clocks and the sections of plugins, all in one list that scrolls
//! where the display has no room for it.

use dwerg_plugin_api::Row;
use dwerg_services::{
    calendar::in_full,
    calendars::Event,
    clock::{ClockFormat, Moment, NaiveDate},
};
use dwerg_ui::{
    gpui::{
        AnyElement, Bounds, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Role, SharedString,
        StatefulInteractiveElement, Styled, div, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type, all_of},
};
use nd_adwaita::{button::STROKE, glyph, scroll::page_fade};

use super::{Calendar, LINE, at, month};
use crate::{
    panel::plugins::{Agenda, symbol},
    words,
};

pub(super) const ROW: f32 = 34.;
/// A row that belongs to the one above it.
const MINOR: f32 = 28.;
const HEADING: f32 = 30.;
const FOOT: f32 = 16.;
const ICON: f32 = 16.;

/// What a list under the month has: its name, and how high its rows are together.
type Block = (SharedString, f32, Vec<AnyElement>);

/// The events of the day that is looked at.
fn events(agenda: &Agenda, day: NaiveDate, today: NaiveDate, clock: &ClockFormat, style: &Style) -> Block {
    let name = match (day - today).num_days() {
        0 => words::TODAY.into(),
        1 => words::TOMORROW.into(),
        _ => {
            let [weekday, _] = in_full(day, clock.locale);
            let date = clock.date(day);
            all_of(&format!("{weekday}, {date}"))
        }
    };
    let rows = agenda.of(day);
    if rows.is_empty() {
        let none = style.text(line(ROW, style).id("no-events").role(Role::ListItem), Type::Body);
        return (name, ROW, vec![none.text_color(style.calendar().heading).child(words::NO_EVENTS).into_any_element()]);
    }
    let high = ROW * rows.len() as f32;
    let row = |(index, event): (usize, &Event)| {
        let when = when(event, day, clock);
        let place = Some(&*event.place).filter(|place| !place.is_empty());
        let said = [Some(&*event.title), Some(&*when), place].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let title = style.text(div().flex_1().min_w_0().truncate(), Type::Body).child(all_of(&event.title));
        let time = style.text(div().flex_none(), Type::Number).child(when);
        let row = line(ROW, style).id(("event", index)).role(Role::ListItem).aria_label(SharedString::from(said));
        row.text_color(style.shell.text).child(title).child(time).into_any_element()
    };
    (name, high, rows.into_iter().enumerate().map(row).collect())
}

/// The time that an event has on a day.
fn when(event: &Event, day: NaiveDate, clock: &ClockFormat) -> SharedString {
    let zone = dwerg_services::clock::now().timezone();
    let time = |at: i64| {
        let at = Moment::from(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at.max(0).unsigned_abs()));
        ClockFormat { date: false, weekday: false, seconds: false, ..clock.clone() }.text(&at)
    };
    match event.span(&zone) {
        _ if event.days.is_some() => words::ALL_DAY.into(),
        Some((first, _)) if first == day => time(event.starts).into(),
        Some((_, last)) if last == day => words::until(&time(event.ends)),
        _ => words::ALL_DAY.into(),
    }
}

fn section(rows: &[Row], style: &Style) -> (f32, Vec<AnyElement>) {
    let high = rows.iter().map(|row| if row.minor { MINOR } else { ROW }).sum();
    let ink = style.calendar().heading;
    let row = |(index, row): (usize, &Row)| {
        let said = [&row.title, &row.detail, &row.value].into_iter().filter(|part| !part.is_empty());
        let said = said.map(String::as_str).collect::<Vec<_>>().join(", ");
        let (high, step) = if row.minor { (MINOR, Type::Caption) } else { (ROW, Type::Body) };
        let icon = row.icon.as_deref().and_then(symbol);
        let icon = icon.map(|icon| glyph(icon, style.em(ICON), if row.minor { ink } else { style.shell.text }, STROKE));
        let title = style.text(div().flex_1().min_w_0().truncate(), step).child(all_of(&row.title));
        let detail = style.text(div().flex_none(), Type::Caption).text_color(ink).child(all_of(&row.detail));
        let value = style.text(div().flex_none(), if row.minor { step } else { Type::Number });
        line(high, style)
            .id(("row", index))
            .role(Role::ListItem)
            .aria_label(SharedString::from(said))
            .text_color(if row.minor { ink } else { style.shell.text })
            .children(icon)
            .child(title)
            .child(detail)
            .child(value.child(all_of(&row.value)))
            .into_any_element()
    };
    (high, rows.iter().enumerate().map(row).collect())
}

fn line(high: f32, style: &Style) -> Div {
    style.row().gap(style.em(8.)).h(style.em(high))
}

impl Calendar {
    /// The blocks in their order. Whoever only wants to know how high they are pays for no picture of them.
    fn blocks(&self, style: &Style) -> Vec<Block> {
        let mut blocks = Vec::new();
        if let Some(agenda) = &self.agenda {
            blocks.push(events(agenda, self.selected, self.today, &self.format, style));
        }
        if self.world.height() > 0. {
            blocks.push((words::WORLD_CLOCKS.into(), self.world.height(), self.world.rows(style)));
        }
        for (title, rows) in &self.sections {
            let (high, rows) = section(rows, style);
            blocks.push((title.clone(), high, rows));
        }
        blocks
    }

    /// How high all of it is, in lengths of the style.
    pub(super) fn below(&self) -> f32 {
        let agenda = self.agenda.as_ref().map(|agenda| ROW * agenda.of(self.selected).len().max(1) as f32);
        let world = Some(self.world.height()).filter(|high| *high > 0.);
        let sections = self
            .sections
            .iter()
            .map(|(_, rows)| rows.iter().map(|row| if row.minor { MINOR } else { ROW }).sum::<f32>());
        agenda.into_iter().chain(world).chain(sections).map(|rows| HEADING + rows + FOOT).sum()
    }

    pub(super) fn draw_below(
        &self,
        whole: Pixels,
        wide: Pixels,
        high: Pixels,
        style: &Style,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let top = style.em(month::HIGH);
        let view = high - top - style.em(FOOT);
        let blocks = self.blocks(style);
        if blocks.is_empty() || view <= px(0.) {
            return None;
        }
        let last = blocks.len() - 1;
        let mut height = px(0.);
        let blocks = blocks.into_iter().enumerate().map(|(index, (name, rows_high, rows))| {
            let heading = style
                .text(style.at_start(div().h(style.em(HEADING)).flex().items_center()), Type::Title)
                .text_color(style.calendar().heading)
                .child(div().truncate().child(name.clone()));
            let list = div().id(("list-below", index)).role(Role::List).aria_label(name).children(rows);
            let list = list.h(style.em(rows_high));
            height += style.em(HEADING) + style.em(rows_high) + if index < last { style.em(FOOT) } else { px(0.) };
            div().child(heading).child(list).when(index < last, |block| block.pb(style.em(FOOT)))
        });
        let blocks: Vec<_> = blocks.collect();
        let list = div()
            .id("below-month")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.below)
            .on_scroll(cx.listener(|_, _, _, cx| {
                // The wheel would go through the months as well.
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().h(height).children(blocks));
        let past = -self.below.offset().y;
        let fade = |hidden: Pixels, top| page_fade(style.shell.surface, px(0.), view, hidden.max(px(0.)), top);
        let below = div().relative().h(view).child(list).children(fade(past, true));
        let below = below.children(fade(height - view - past, false));
        let room = Bounds::new(point(style.em(LINE), top), size(wide, high - top));
        Some(at(room, whole, style).px(style.em(25.)).child(below).into_any_element())
    }
}

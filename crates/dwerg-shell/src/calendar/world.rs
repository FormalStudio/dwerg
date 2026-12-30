//! The clocks under the calendar, in the order chosen in Settings.

use std::{sync::LazyLock, time::SystemTime};

use dwerg_services::{
    calendar::Weekday,
    clock::{ClockFormat, Moment, locale},
};
use dwerg_settings::{Clock, FirstDay, Hours};
use dwerg_setup::Zones;
use dwerg_ui::{
    gpui::{
        AnyElement, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role, ScrollHandle,
        SharedString, StatefulInteractiveElement, Styled, div, point, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::scroll::page_fade;

use super::{Calendar, LINE, at, month};

pub(super) fn first(day: FirstDay) -> Option<Weekday> {
    Some(match day {
        FirstDay::Region => return None,
        FirstDay::Monday => Weekday::Mon,
        FirstDay::Tuesday => Weekday::Tue,
        FirstDay::Wednesday => Weekday::Wed,
        FirstDay::Thursday => Weekday::Thu,
        FirstDay::Friday => Weekday::Fri,
        FirstDay::Saturday => Weekday::Sat,
        FirstDay::Sunday => Weekday::Sun,
    })
}

const ROW: f32 = 34.;
const HEADING: f32 = 30.;
const FOOT: f32 = 16.;

pub(super) struct Clocks {
    zones: Vec<String>,
    hours_24: bool,
    rows: Vec<[SharedString; 3]>,
    last: Option<(i64, i32)>,
    scroll: ScrollHandle,
}

impl Clocks {
    pub fn new(wanted: &Clock, now: Moment) -> Self {
        let hours_24 = wanted.format.map_or_else(
            || ClockFormat::of_region(locale(|name| std::env::var(name).ok())).hours_24,
            |hours| hours == Hours::Day,
        );
        let mut clocks = Self {
            zones: wanted.world_clocks.clone(),
            hours_24,
            rows: Vec::new(),
            last: None,
            scroll: ScrollHandle::new(),
        };
        clocks.update(now);
        clocks
    }

    pub fn update(&mut self, now: Moment) -> bool {
        static ZONES: LazyLock<Option<Zones>> = LazyLock::new(|| Zones::read().ok());
        let here = now.offset().local_minus_utc();
        let minute = (now.timestamp().div_euclid(60), here);
        if self.zones.is_empty() || self.last == Some(minute) {
            return false;
        }
        let Some(zones) = ZONES.as_ref() else { return false };
        self.last = Some(minute);
        let at = SystemTime::from(now);
        self.rows = self
            .zones
            .iter()
            .filter_map(|name| {
                let city = &zones.named(name)?.city;
                let offset = zones.offset(name, at).ok()?;
                let relative = if offset.seconds == here { "Same time".to_owned() } else { offset.difference(here) };
                Some([city.clone().into(), relative.into(), offset.time(at, self.hours_24).into()])
            })
            .collect();
        true
    }

    pub fn height(&self) -> f32 {
        if self.rows.is_empty() { 0. } else { HEADING + ROW * self.rows.len() as f32 + FOOT }
    }

    pub fn draw(
        &self,
        whole: Pixels,
        wide: Pixels,
        high: Pixels,
        style: &Style,
        cx: &Context<Calendar>,
    ) -> Option<AnyElement> {
        let top = style.em(month::HIGH);
        let view = high - top - style.em(HEADING + FOOT);
        if self.rows.is_empty() || view <= px(0.) {
            return None;
        }
        let rows = self.rows.iter().enumerate().map(|(index, [city, offset, time])| {
            let city_text = style.text(div().flex_1().min_w_0().truncate(), Type::Body).child(city.clone());
            let difference =
                style.text(div().flex_none(), Type::Caption).text_color(style.calendar().heading).child(offset.clone());
            let clock = style
                .text(div().w(style.em(if self.hours_24 { 54. } else { 80. })).flex_none().text_right(), Type::Number)
                .child(time.clone());
            style
                .row()
                .id(("world", index))
                .role(Role::ListItem)
                .aria_label(SharedString::from(format!("{city}, {offset}, {time}")))
                .gap(style.em(8.))
                .h(style.em(ROW))
                .text_color(style.shell.text)
                .child(city_text)
                .child(difference)
                .child(clock)
        });
        let heading = style
            .text(style.at_start(div().h(style.em(HEADING)).flex().items_center()), Type::Title)
            .text_color(style.calendar().heading)
            .child("World Clocks");
        let height = style.em(self.rows.len() as f32 * ROW);
        let list = div()
            .id("world-clocks")
            .role(Role::List)
            .aria_label("World Clocks")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(div().h(height).children(rows));
        let past = -self.scroll.offset().y;
        let fade = |hidden: Pixels, top| page_fade(style.shell.surface, px(0.), view, hidden.max(px(0.)), top);
        let clocks =
            div().relative().h(view).child(list).children(fade(past, true)).children(fade(height - view - past, false));
        let room = Bounds::new(point(style.em(LINE), top), size(wide, high - top));
        Some(at(room, whole, style).px(style.em(25.)).child(heading).child(clocks).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_dates_and_fractional_offsets() {
        let wanted = Clock {
            world_clocks: vec!["Asia/Kathmandu".into(), "Pacific/Honolulu".into()],
            format: Some(Hours::Day),
            ..Clock::default()
        };
        let now = Moment::from(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600));
        let clocks = Clocks::new(&wanted, now);
        assert_eq!(&*clocks.rows[0][2], "05:45");
        assert_eq!(&*clocks.rows[1][2], "14:00");
        assert_eq!(first(FirstDay::Sunday), Some(Weekday::Sun));
    }
}

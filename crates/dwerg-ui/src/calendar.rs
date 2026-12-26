//! The colours of the calendar and of what is beside it.

use nd_adwaita::{fade::Held, pointer::State};
use nd_gpui::gpui::Hsla;
use nd_theme::color::{over, with_alpha};

use crate::style::Style;

/// What the calendar is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalendarPaint {
    /// Today over the months, and the letters over the days.
    pub heading: Hsla,
    /// Days that most people are free on.
    pub free: Hsla,
    /// Days of the months before and after.
    pub other: Hsla,
    /// Between the notifications and the calendar.
    pub line: Hsla,
    /// The bell where there is no notification, and what is under it.
    pub empty: [Hsla; 2],
    /// A button that has a colour of its own, under the pointer and pressed too.
    button: [Hsla; 3],
    /// One that has none.
    flat: [Hsla; 3],
}

impl Style {
    /// The colours of the calendar.
    pub fn calendar(&self) -> CalendarPaint {
        let (surface, text) = (self.shell.surface, self.shell.text);
        let on = |share: f32| over(with_alpha(text, text.a * share), surface);
        let [heading, free, other, line, bell, none, button] = match self.is_dark() {
            true => [0.488, 0.488, 0.488, 0.1, 0.363, 0.443, 0.09],
            false => [0.396, 0.605, 0.505, 0.148, 0.361, 0.449, 0.111],
        }
        .map(on);
        CalendarPaint {
            heading,
            free,
            other,
            line,
            empty: [bell, none],
            button: [button, on(0.15), on(0.2)],
            flat: [with_alpha(text, 0.), on(0.1), on(0.15)],
        }
    }
}

impl CalendarPaint {
    /// A button with what the pointer does, `flat` for one that shows nothing at rest.
    pub fn button(&self, flat: bool, held: Held) -> Hsla {
        let fills = if flat { &self.flat } else { &self.button };
        fills[match held.state() {
            State::Pressed => 2,
            State::Hovered => 1,
            _ => 0,
        }]
    }
}

#[cfg(test)]
mod tests {
    use nd_theme::color::{parse_hex, to_hex};

    use super::*;
    use crate::style::StyleOptions;

    /// `docs/research/gnome/shots/calendar-empty-*` and `calendar-groups-*`.
    #[test]
    fn it_has_gnomes_colours() {
        for (dark, all) in [
            (true, ["#98989a", "#98989a", "#98989a", "#4a4a4d", "#7f7f81", "#8f8f91", "#48484c"]),
            (false, ["#a4a4a7", "#77777a", "#8d8d90", "#dadadc", "#acacae", "#99999c", "#e2e2e3"]),
        ] {
            let paint = Style::new(&StyleOptions { dark, ..StyleOptions::default() }).calendar();
            let [bell, none] = paint.empty;
            let button = paint.button(false, Held::default());
            for (shown, measured) in
                [paint.heading, paint.free, paint.other, paint.line, bell, none, button].into_iter().zip(all)
            {
                let [ours, theirs] = [shown, parse_hex(measured).unwrap()].map(|colour| {
                    let colour = colour.to_rgb();
                    [colour.r, colour.g, colour.b].map(|part| part * 255.)
                });
                let off = ours.iter().zip(theirs).map(|(ours, theirs)| (ours - theirs).abs()).fold(0., f32::max);
                assert!(off <= 3., "{} for {measured}", to_hex(shown));
            }
        }
    }
}

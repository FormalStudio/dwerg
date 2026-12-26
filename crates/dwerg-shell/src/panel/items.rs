//! What can be in the bar.

use dwerg_settings::Bar;

/// An item of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// The workspaces, which open the overview.
    Workspaces,
    /// The date and the time, which open the calendar.
    Clock,
    /// The date alone, before a notch that the clock is divided by.
    Date,
    /// The time alone, after it.
    Time,
    /// What plays, while something does. It opens the panel of Now Playing.
    NowPlaying,
    /// The icons that apps have there. The bar has an [`Item::App`] for each in its place.
    Tray,
    /// The icon of an app, by its number.
    App(u32),
    /// What opens the menu of the icons that are not in the bar.
    Others,
    /// The keyboard layout, when there are several.
    Input,
    /// The state of the system, which opens the quick settings.
    Status,
}

/// The items of the bar's three lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Items {
    /// Where a line begins.
    pub start: Vec<Item>,
    /// In the middle, or before the notch.
    pub middle: Vec<Item>,
    /// After the notch.
    pub after: Vec<Item>,
    /// Where a line ends.
    pub end: Vec<Item>,
}

impl Items {
    /// Those of the settings. An item is in the bar once, so the first of its places counts. Around a notch the ones in the
    /// middle are divided: at the clock, whose date is before it, and else into halves.
    pub fn new(bar: &Bar, has_notch: bool) -> Self {
        let mut seen = Vec::new();
        let mut list = |names: &[String]| {
            let mut items = Vec::new();
            for name in names {
                let item = match name.as_str() {
                    "workspaces" => Item::Workspaces,
                    "clock" => Item::Clock,
                    "now-playing" => Item::NowPlaying,
                    "input" => Item::Input,
                    "status" => Item::Status,
                    "tray" => Item::Tray,
                    // Parts of the shell that put their own items there.
                    "plugins" | "indicators" => continue,
                    other => {
                        tracing::warn!("the bar has no item {other:?}");
                        continue;
                    }
                };
                if !seen.contains(&item) {
                    seen.push(item);
                    items.push(item);
                }
            }
            items
        };
        let mut items =
            Self { start: list(&bar.left), middle: list(&bar.center), after: Vec::new(), end: list(&bar.right) };
        if has_notch {
            let clock = items.middle.iter().position(|item| *item == Item::Clock);
            items.after = items.middle.split_off(clock.unwrap_or(items.middle.len().div_ceil(2)));
            if clock.is_some() {
                items.middle.push(Item::Date);
                items.after[0] = Item::Time;
            }
        }
        items
    }

    /// All of them in reading order.
    pub fn all(&self) -> impl Iterator<Item = Item> {
        self.start.iter().chain(&self.middle).chain(&self.after).chain(&self.end).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_where_it_is_named_first_and_unknown_ones_are_left_out() {
        let list = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let (left, center, right) = (list(&["clock", "weather"]), list(&["clock"]), list(&["status", "tray"]));
        let bar = Bar { left, center, right, ..Bar::default() };
        let items = Items::new(&bar, false);
        assert_eq!(items, Items { start: vec![Item::Clock], end: vec![Item::Status, Item::Tray], ..Items::default() });
        assert_eq!(items.all().collect::<Vec<_>>(), [Item::Clock, Item::Status, Item::Tray]);
    }

    #[test]
    fn a_notch_divides_the_middle_at_the_clock_or_in_halves() {
        let around = |names: &[&str]| {
            let center = names.iter().map(|name| (*name).to_owned()).collect();
            let items = Items::new(&Bar { center, left: vec![], right: vec![], ..Bar::default() }, true);
            assert_eq!(items.all().count(), items.middle.len() + items.after.len());
            (items.middle, items.after)
        };
        use Item::{Date, Input, Status, Time, Workspaces};
        assert_eq!(around(&["clock"]), (vec![Date], vec![Time]));
        assert_eq!(around(&["input", "clock", "status"]), (vec![Input, Date], vec![Time, Status]));
        assert_eq!(around(&["input", "status", "workspaces"]), (vec![Input, Status], vec![Workspaces]));
        assert_eq!(around(&[]), (vec![], vec![]));
    }
}

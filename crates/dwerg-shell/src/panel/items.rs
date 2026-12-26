//! What can be in the bar.

use dwerg_settings::Bar;

/// An item of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// The workspaces, which open the overview.
    Workspaces,
    /// The date and the time, which open the calendar.
    Clock,
    /// What plays, while something does. It opens the panel of Now Playing.
    NowPlaying,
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
    /// In the middle.
    pub middle: Vec<Item>,
    /// Where a line ends.
    pub end: Vec<Item>,
}

impl Items {
    /// Those of the settings. An item is in the bar once, so the first of its places counts.
    pub fn new(bar: &Bar) -> Self {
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
                    // Parts of the shell that put their own items there.
                    "plugins" | "tray" | "indicators" => continue,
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
        Self { start: list(&bar.left), middle: list(&bar.center), end: list(&bar.right) }
    }

    /// All of them in reading order.
    pub fn all(&self) -> impl Iterator<Item = Item> {
        self.start.iter().chain(&self.middle).chain(&self.end).copied()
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
        let items = Items::new(&bar);
        assert_eq!(items, Items { start: vec![Item::Clock], middle: vec![], end: vec![Item::Status] });
        assert_eq!(items.all().collect::<Vec<_>>(), [Item::Clock, Item::Status]);
    }
}

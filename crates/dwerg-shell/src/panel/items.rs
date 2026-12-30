//! What can be in the bar.

use dwerg_settings::{Bar, BarLockKeys};

/// An item of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// The workspaces, which open the overview.
    Workspaces,
    /// Ongoing work in the space left by the other items.
    Live,
    /// The date and the time, which open the calendar.
    Clock,
    /// The date alone, before a notch that the clock is divided by.
    Date,
    /// The time alone, after it.
    Time,
    /// What plays, while something does. It opens the panel of Now Playing.
    NowPlaying,
    /// Short labels from enabled panel plugins.
    Plugins,
    /// The icons that apps have there. The bar has an [`Item::App`] for each in its place.
    Tray,
    /// The icon of an app, by its number.
    App(u32),
    /// What opens the menu of the icons that are not in the bar.
    Others,
    /// The drives that can be taken out, while there is one. It opens their menu.
    Drives,
    /// Caps Lock and Num Lock, while they are on. It is no button.
    LockKeys,
    /// The keyboard layout, when there are several.
    Input,
    /// That the screen is shared, while it is. A press ends that.
    Sharing,
    /// A press stops the local recording.
    Recording,
    /// The camera, the microphone and the location, while an app uses them. It is no button.
    Privacy,
    /// The state of the system, which opens the quick settings.
    Status,
    /// The connected headset, beside Quick Settings.
    Headphones,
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
                    "live" => Item::Live,
                    "clock" => Item::Clock,
                    "now-playing" => Item::NowPlaying,
                    "input" => Item::Input,
                    "status" => Item::Status,
                    "tray" => Item::Tray,
                    "drives" => Item::Drives,
                    "indicators" => Item::Privacy,
                    "plugins" => Item::Plugins,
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
        // That somebody can see or hear the user is said whatever the lists have.
        if !seen.contains(&Item::Privacy) {
            let status = |items: &Vec<Item>| items.iter().position(|item| *item == Item::Status);
            let others = [&mut items.start, &mut items.middle, &mut items.after];
            match others.into_iter().find_map(|items| status(items).map(|at| (items, at))) {
                Some((items, at)) => items.insert(at, Item::Privacy),
                None => items.end.insert(status(&items.end).unwrap_or(items.end.len()), Item::Privacy),
            }
        }
        for items in [&mut items.start, &mut items.middle, &mut items.after, &mut items.end] {
            if let Some(privacy) = items.iter().position(|item| *item == Item::Privacy) {
                items.insert(privacy, Item::Sharing);
                items.insert(privacy + 1, Item::Recording);
            }
            if let Some(input) = items.iter().position(|item| *item == Item::Input && bar.lock_keys != BarLockKeys::Off)
            {
                items.insert(input, Item::LockKeys);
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
        let end = vec![Item::Sharing, Item::Recording, Item::Privacy, Item::Status, Item::Tray];
        assert_eq!(items, Items { start: vec![Item::Clock], end, ..Items::default() });
        let all = [Item::Clock, Item::Sharing, Item::Recording, Item::Privacy, Item::Status, Item::Tray];
        assert_eq!(items.all().collect::<Vec<_>>(), all);
        let bar = Bar { left: list(&["indicators", "clock"]), ..bar };
        assert_eq!(Items::new(&bar, false).start, [Item::Sharing, Item::Recording, Item::Privacy, Item::Clock]);
    }

    #[test]
    fn plugins_go_before_the_tray_by_default_and_can_move_or_be_hidden() {
        let mut bar = Bar::default();
        let items = Items::new(&bar, false);
        assert!(items.end.windows(2).any(|pair| pair == [Item::Plugins, Item::Tray]));
        bar.left.insert(0, "plugins".into());
        let items = Items::new(&bar, true);
        assert_eq!(items.start.first(), Some(&Item::Plugins));
        assert!(!items.end.contains(&Item::Plugins));
        bar.left.remove(0);
        bar.right.retain(|name| name != "plugins");
        assert!(!Items::new(&bar, false).all().any(|item| item == Item::Plugins));
    }

    #[test]
    fn a_notch_divides_the_middle_at_the_clock_or_in_halves() {
        use Item::{Date, Input, LockKeys, Privacy, Recording, Sharing, Status, Time, Workspaces};
        let around = |names: &[&str]| {
            let center = names.iter().map(|name| (*name).to_owned()).collect();
            let items = Items::new(&Bar { center, left: vec![], right: vec![], ..Bar::default() }, true);
            assert!(
                items.start.is_empty() && items.end.iter().all(|item| [Sharing, Recording, Privacy].contains(item))
            );
            (items.middle, items.after)
        };
        assert_eq!(around(&["clock"]), (vec![Date], vec![Time]));
        assert_eq!(
            around(&["input", "clock", "status"]),
            (vec![LockKeys, Input, Date], vec![Time, Sharing, Recording, Privacy, Status])
        );
        assert_eq!(
            around(&["input", "status", "workspaces"]),
            (vec![LockKeys, Input, Sharing, Recording, Privacy, Status], vec![Workspaces])
        );
        assert_eq!(around(&[]), (vec![], vec![]));
    }
}
